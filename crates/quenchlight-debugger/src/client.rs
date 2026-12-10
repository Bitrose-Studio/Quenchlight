//! Debug Adapter Protocol connection: requests, responses, events and the
//! adapter's own requests.
//!
//! Two threads per connection, as in the LSP client: one writes queued
//! messages to the adapter, one reads and routes what comes back. Nothing here
//! blocks the caller except [`PendingRequest::wait`].
//!
//! DAP is not JSON-RPC. Every message carries a `seq` and a `type` of
//! `request`, `response` or `event`; a response names the `request_seq` it
//! answers and reports `success` instead of a separate error object.

use std::collections::HashMap;
use std::fmt;
use std::io::{BufReader, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use quenchlight_process::framing::{read_message, write_message};
use serde_json::{Value, json};

/// Why a request produced no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The adapter answered with `success: false`.
    Adapter { command: String, message: String },
    /// The caller cancelled the request.
    Cancelled,
    /// The adapter exited or its pipe closed before it answered.
    Disconnected,
    /// No answer within the time the caller allowed.
    Timeout,
    /// The answer did not have the expected shape.
    Decode(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Adapter { command, message } => write!(f, "{command} failed: {message}"),
            RequestError::Cancelled => f.write_str("cancelled"),
            RequestError::Disconnected => f.write_str("adapter disconnected"),
            RequestError::Timeout => f.write_str("timed out"),
            RequestError::Decode(message) => write!(f, "unexpected response: {message}"),
        }
    }
}

impl std::error::Error for RequestError {}

type RawResponse = Result<Value, RequestError>;

/// A message from the adapter other than a response.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// An event such as `stopped`, `output` or `exited`.
    Event { event: String, body: Value },
    /// An adapter-to-client request (`runInTerminal`, `startDebugging`). The
    /// connection has already answered it; this is for callers that react.
    Request { command: String, arguments: Value },
    /// The adapter's output closed: it exited or crashed.
    Closed,
}

/// Answers adapter-to-client requests. Runs on the reader thread, so it must
/// not block: hand slow work (starting a terminal) to another thread. `Err`
/// holds the message of a `success: false` response.
pub type RequestHandler = Box<dyn Fn(&str, &Value) -> Result<Value, String> + Send>;

/// A handler that refuses every adapter request, for clients that support
/// none of them.
pub fn refuse_all() -> RequestHandler {
    Box::new(|command, _| Err(format!("{command} is not supported")))
}

struct Shared {
    name: String,
    outgoing: Mutex<Option<Sender<Vec<u8>>>>,
    pending: Mutex<HashMap<i64, (String, Sender<RawResponse>)>>,
    next_seq: AtomicI64,
    closed: AtomicBool,
    /// Whether the adapter supports the `cancel` request.
    cancel_supported: AtomicBool,
}

impl Shared {
    fn next_seq(&self) -> i64 {
        self.next_seq.fetch_add(1, Ordering::Relaxed)
    }

    fn send(&self, message: &Value) -> bool {
        let Ok(body) = serde_json::to_vec(message) else {
            return false;
        };
        tracing::trace!(target: "quenchlight::dap", "{} <- {}", self.name, String::from_utf8_lossy(&body));
        let outgoing = self.outgoing.lock().unwrap_or_else(|e| e.into_inner());
        outgoing
            .as_ref()
            .is_some_and(|sender| sender.send(body).is_ok())
    }

    fn take_pending(&self, seq: i64) -> Option<(String, Sender<RawResponse>)> {
        self.pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&seq)
    }

    fn fail_all_pending(&self) {
        let pending: Vec<_> = {
            let mut map = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            map.drain().collect()
        };
        for (_, (_, sender)) in pending {
            let _ = sender.send(Err(RequestError::Disconnected));
        }
    }
}

/// One connection to a debug adapter.
pub struct Connection {
    shared: Arc<Shared>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("name", &self.shared.name)
            .field("closed", &self.is_closed())
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// Start the reader and writer threads over an adapter's streams.
    /// Messages other than responses go to the returned receiver.
    pub fn start(
        name: impl Into<String>,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        handler: RequestHandler,
    ) -> (Self, Receiver<Incoming>) {
        let name = name.into();
        let (out_tx, out_rx) = mpsc::channel::<Vec<u8>>();
        let (in_tx, in_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            name: name.clone(),
            outgoing: Mutex::new(Some(out_tx)),
            pending: Mutex::new(HashMap::new()),
            next_seq: AtomicI64::new(1),
            closed: AtomicBool::new(false),
            cancel_supported: AtomicBool::new(false),
        });

        let writer_name = name.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{name}-dap-write"))
            .spawn(move || {
                let mut writer = BufWriter::new(writer);
                for body in out_rx {
                    if let Err(error) = write_message(&mut writer, &body) {
                        tracing::debug!(target: "quenchlight::dap", "{writer_name}: write failed: {error}");
                        break;
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::error!(target: "quenchlight::dap", "{name}: no writer thread: {error}");
        }

        let reader_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{name}-dap-read"))
            .spawn(move || read_loop(reader_shared, reader, handler, in_tx));
        if let Err(error) = spawned {
            tracing::error!(target: "quenchlight::dap", "{name}: no reader thread: {error}");
        }

        (Self { shared }, in_rx)
    }

    pub fn name(&self) -> &str {
        &self.shared.name
    }

    /// Whether the adapter's output has closed.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    /// Record whether the adapter supports `cancel` (`supportsCancelRequest`
    /// in its capabilities). Until then, [`PendingRequest::cancel`] only stops
    /// waiting.
    pub fn set_cancel_supported(&self, supported: bool) {
        self.shared
            .cancel_supported
            .store(supported, Ordering::Relaxed);
    }

    /// The number of requests still waiting for an answer.
    pub fn pending_count(&self) -> usize {
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Send a request. `arguments` is left out of the message when it is
    /// `Value::Null`, as DAP requests without arguments expect.
    pub fn request(&self, command: &str, arguments: Value) -> PendingRequest {
        let seq = self.shared.next_seq();
        let (tx, rx) = mpsc::channel();
        if self.is_closed() {
            let _ = tx.send(Err(RequestError::Disconnected));
        } else {
            self.shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(seq, (command.to_owned(), tx.clone()));
            let mut message = json!({ "seq": seq, "type": "request", "command": command });
            if !arguments.is_null() {
                message["arguments"] = arguments;
            }
            if !self.shared.send(&message) && self.shared.take_pending(seq).is_some() {
                let _ = tx.send(Err(RequestError::Disconnected));
            }
        }
        PendingRequest {
            seq,
            command: command.to_owned(),
            started: Instant::now(),
            receiver: rx,
            shared: Arc::downgrade(&self.shared),
        }
    }

    /// Stop sending. Pending requests fail with `Disconnected`.
    pub fn close(&self) {
        self.shared
            .outgoing
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.shared.fail_all_pending();
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

/// A request waiting for its response.
#[derive(Debug)]
pub struct PendingRequest {
    seq: i64,
    command: String,
    started: Instant,
    receiver: Receiver<RawResponse>,
    shared: Weak<Shared>,
}

impl PendingRequest {
    pub fn seq(&self) -> i64 {
        self.seq
    }

    pub fn command(&self) -> &str {
        &self.command
    }

    /// Wait up to `timeout` for the response body. A response without a body
    /// gives `Value::Null`.
    pub fn wait(self, timeout: Duration) -> Result<Value, RequestError> {
        let result = match self.receiver.recv_timeout(timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => {
                if let Some(shared) = self.shared.upgrade() {
                    shared.take_pending(self.seq);
                }
                Err(RequestError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(RequestError::Disconnected),
        };
        tracing::debug!(
            target: "quenchlight::dap",
            "{} took {:?}: {}",
            self.command,
            self.started.elapsed(),
            match &result {
                Ok(_) => "ok".to_owned(),
                Err(error) => error.to_string(),
            }
        );
        result
    }

    /// Stop waiting and, when the adapter supports it, ask it to cancel. A
    /// later answer to the original request is dropped.
    pub fn cancel(&self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        if let Some((_, sender)) = shared.take_pending(self.seq) {
            let _ = sender.send(Err(RequestError::Cancelled));
            if !shared.cancel_supported.load(Ordering::Relaxed) {
                return;
            }
            let seq = shared.next_seq();
            shared.send(&json!({
                "seq": seq,
                "type": "request",
                "command": "cancel",
                "arguments": { "requestId": self.seq },
            }));
        }
    }
}

fn read_loop(
    shared: Arc<Shared>,
    reader: impl Read,
    handler: RequestHandler,
    incoming: Sender<Incoming>,
) {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    loop {
        let body = match read_message(&mut reader) {
            Ok(Some(body)) => body,
            Ok(None) => break,
            Err(error) => {
                tracing::warn!(target: "quenchlight::dap", "{}: read failed: {error}", shared.name);
                break;
            }
        };
        tracing::trace!(target: "quenchlight::dap", "{} -> {}", shared.name, String::from_utf8_lossy(&body));
        let message: Value = match serde_json::from_slice(&body) {
            Ok(message) => message,
            Err(error) => {
                tracing::warn!(target: "quenchlight::dap", "{}: invalid JSON: {error}", shared.name);
                continue;
            }
        };
        let text = |key: &str| message.get(key).and_then(Value::as_str).unwrap_or_default();
        match text("type") {
            "response" => {
                let Some(request_seq) = message.get("request_seq").and_then(Value::as_i64) else {
                    tracing::warn!(target: "quenchlight::dap", "{}: response without request_seq", shared.name);
                    continue;
                };
                let Some((command, sender)) = shared.take_pending(request_seq) else {
                    // Timed out or cancelled already.
                    continue;
                };
                let success = message
                    .get("success")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let result = if success {
                    Ok(message.get("body").cloned().unwrap_or(Value::Null))
                } else {
                    Err(RequestError::Adapter {
                        command,
                        message: error_message(&message),
                    })
                };
                let _ = sender.send(result);
            }
            "event" => {
                let _ = incoming.send(Incoming::Event {
                    event: text("event").to_owned(),
                    body: message.get("body").cloned().unwrap_or(Value::Null),
                });
            }
            "request" => {
                let command = text("command").to_owned();
                let arguments = message.get("arguments").cloned().unwrap_or(Value::Null);
                let seq = shared.next_seq();
                let reply = match handler(&command, &arguments) {
                    Ok(body) => json!({
                        "seq": seq, "type": "response", "request_seq": message.get("seq"),
                        "command": command, "success": true, "body": body,
                    }),
                    Err(error) => json!({
                        "seq": seq, "type": "response", "request_seq": message.get("seq"),
                        "command": command, "success": false, "message": error,
                    }),
                };
                shared.send(&reply);
                let _ = incoming.send(Incoming::Request { command, arguments });
            }
            other => {
                tracing::warn!(target: "quenchlight::dap", "{}: unknown message type {other:?}", shared.name);
            }
        }
    }
    shared.closed.store(true, Ordering::Release);
    shared.fail_all_pending();
    let _ = incoming.send(Incoming::Closed);
}

/// The readable reason in a failed response: the formatted `body.error` when
/// present, else `message`.
fn error_message(response: &Value) -> String {
    let detail = response
        .pointer("/body/error/format")
        .and_then(Value::as_str);
    let short = response.get("message").and_then(Value::as_str);
    detail.or(short).unwrap_or("no reason given").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{PipeReader, PipeWriter};

    /// A scripted adapter on the other end of two pipes.
    struct FakeAdapter {
        reader: BufReader<PipeReader>,
        writer: PipeWriter,
        seq: i64,
    }

    impl FakeAdapter {
        fn read(&mut self) -> Value {
            let body = read_message(&mut self.reader)
                .expect("read")
                .expect("a message");
            serde_json::from_slice(&body).expect("json")
        }

        fn write(&mut self, mut message: Value) {
            self.seq += 1;
            message["seq"] = json!(self.seq);
            let body = serde_json::to_vec(&message).expect("encode");
            write_message(&mut self.writer, &body).expect("write");
        }

        fn respond(&mut self, request: &Value, success: bool, body: Value) {
            self.write(json!({
                "type": "response", "request_seq": request["seq"],
                "command": request["command"], "success": success, "body": body,
            }));
        }
    }

    fn connect() -> (Connection, Receiver<Incoming>, FakeAdapter) {
        let (client_read, adapter_write) = std::io::pipe().expect("pipe");
        let (adapter_read, client_write) = std::io::pipe().expect("pipe");
        let (connection, incoming) =
            Connection::start("fake", client_read, client_write, refuse_all());
        let adapter = FakeAdapter {
            reader: BufReader::new(adapter_read),
            writer: adapter_write,
            seq: 0,
        };
        (connection, incoming, adapter)
    }

    const WAIT: Duration = Duration::from_secs(5);

    #[test]
    fn responses_match_their_requests_out_of_order() {
        let (connection, _incoming, mut adapter) = connect();
        let first = connection.request("threads", Value::Null);
        let second = connection.request("scopes", json!({ "frameId": 7 }));
        let threads = adapter.read();
        let scopes = adapter.read();
        assert_eq!(threads["command"], "threads");
        assert!(threads.get("arguments").is_none());
        assert_eq!(scopes["arguments"]["frameId"], 7);

        adapter.respond(&scopes, true, json!({ "scopes": [] }));
        adapter.respond(
            &threads,
            true,
            json!({ "threads": [{ "id": 1, "name": "main" }] }),
        );
        assert_eq!(second.wait(WAIT).expect("scopes")["scopes"], json!([]));
        assert_eq!(
            first.wait(WAIT).expect("threads")["threads"][0]["name"],
            "main"
        );
        assert_eq!(connection.pending_count(), 0);
    }

    #[test]
    fn a_failed_response_carries_the_adapter_message() {
        let (connection, _incoming, mut adapter) = connect();
        let pending = connection.request("launch", json!({ "program": "missing.exe" }));
        let request = adapter.read();
        adapter.write(json!({
            "type": "response", "request_seq": request["seq"], "command": "launch",
            "success": false, "message": "launch failed",
            "body": { "error": { "id": 1, "format": "program does not exist" } },
        }));
        assert_eq!(
            pending.wait(WAIT),
            Err(RequestError::Adapter {
                command: "launch".to_owned(),
                message: "program does not exist".to_owned(),
            })
        );
    }

    #[test]
    fn events_arrive_on_the_channel() {
        let (_connection, incoming, mut adapter) = connect();
        adapter.write(json!({
            "type": "event", "event": "stopped",
            "body": { "reason": "breakpoint", "threadId": 3 },
        }));
        assert_eq!(
            incoming.recv_timeout(WAIT).expect("event"),
            Incoming::Event {
                event: "stopped".to_owned(),
                body: json!({ "reason": "breakpoint", "threadId": 3 }),
            }
        );
    }

    #[test]
    fn adapter_requests_are_answered() {
        let (_connection, incoming, mut adapter) = connect();
        adapter.write(json!({
            "type": "request", "command": "runInTerminal",
            "arguments": { "args": ["app.exe"] },
        }));
        let reply = adapter.read();
        assert_eq!(reply["type"], "response");
        assert_eq!(reply["request_seq"], 1);
        assert_eq!(reply["success"], false);
        assert!(matches!(
            incoming.recv_timeout(WAIT).expect("request"),
            Incoming::Request { command, .. } if command == "runInTerminal"
        ));
    }

    #[test]
    fn a_closed_adapter_fails_pending_requests() {
        let (connection, incoming, mut adapter) = connect();
        let pending = connection.request("continue", json!({ "threadId": 1 }));
        adapter.read();
        drop(adapter);
        assert_eq!(pending.wait(WAIT), Err(RequestError::Disconnected));
        assert_eq!(
            incoming.recv_timeout(WAIT).expect("closed"),
            Incoming::Closed
        );
        assert!(connection.is_closed());
        assert_eq!(
            connection.request("threads", Value::Null).wait(WAIT),
            Err(RequestError::Disconnected)
        );
    }

    #[test]
    fn a_timed_out_request_is_forgotten() {
        let (connection, _incoming, mut adapter) = connect();
        let pending = connection.request("evaluate", json!({ "expression": "x" }));
        let request = adapter.read();
        assert_eq!(
            pending.wait(Duration::from_millis(50)),
            Err(RequestError::Timeout)
        );
        assert_eq!(connection.pending_count(), 0);
        // A late answer is dropped without disturbing the next request.
        adapter.respond(&request, true, json!({ "result": "1" }));
        let next = connection.request("threads", Value::Null);
        let threads = adapter.read();
        adapter.respond(&threads, true, json!({ "threads": [] }));
        assert_eq!(next.wait(WAIT).expect("threads")["threads"], json!([]));
    }

    #[test]
    fn cancel_sends_a_cancel_request_when_supported() {
        let (connection, _incoming, mut adapter) = connect();
        connection.set_cancel_supported(true);
        let pending = connection.request("stackTrace", json!({ "threadId": 1 }));
        let request = adapter.read();
        pending.cancel();
        let cancel = adapter.read();
        assert_eq!(cancel["command"], "cancel");
        assert_eq!(cancel["arguments"]["requestId"], request["seq"]);
        assert_eq!(pending.wait(WAIT), Err(RequestError::Cancelled));
    }

    #[test]
    fn cancel_only_stops_waiting_when_unsupported() {
        let (connection, _incoming, mut adapter) = connect();
        let pending = connection.request("stackTrace", json!({ "threadId": 1 }));
        adapter.read();
        pending.cancel();
        assert_eq!(pending.wait(WAIT), Err(RequestError::Cancelled));
        // The next message the adapter sees is the next request, not a cancel.
        let _next = connection.request("threads", Value::Null);
        assert_eq!(adapter.read()["command"], "threads");
    }
}
