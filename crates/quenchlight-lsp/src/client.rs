//! JSON-RPC connection to one language server: requests with cancellation,
//! notifications, and answers to the server's own requests.
//!
//! Two threads per connection: one writes queued messages to the server's
//! stdin, one reads its stdout and routes each message. Nothing here blocks the
//! caller except [`PendingRequest::wait`].

use std::collections::HashMap;
use std::fmt;
use std::io::{BufReader, BufWriter, Read, Write};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::transport::{read_message, write_message};

/// JSON-RPC error codes the client produces or checks for.
pub mod codes {
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const REQUEST_CANCELLED: i64 = -32800;
    pub const CONTENT_MODIFIED: i64 = -32801;
    pub const SERVER_CANCELLED: i64 = -32802;
}

/// Why a request produced no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RequestError {
    /// The server answered with an error.
    Server { code: i64, message: String },
    /// The request was cancelled, by the client or by the server.
    Cancelled,
    /// The server exited or its pipe closed before it answered.
    Disconnected,
    /// No answer within the time the caller allowed.
    Timeout,
    /// The answer did not have the expected shape.
    Decode(String),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RequestError::Server { code, message } => write!(f, "server error {code}: {message}"),
            RequestError::Cancelled => f.write_str("cancelled"),
            RequestError::Disconnected => f.write_str("server disconnected"),
            RequestError::Timeout => f.write_str("timed out"),
            RequestError::Decode(message) => write!(f, "unexpected response: {message}"),
        }
    }
}

impl std::error::Error for RequestError {}

type RawResponse = Result<Value, RequestError>;

/// A message from the server other than a response.
#[derive(Debug, Clone)]
pub enum Incoming {
    Notification {
        method: String,
        params: Value,
    },
    /// A server-to-client request. The connection has already answered it;
    /// this is for callers that react to it (for example a diagnostics
    /// refresh).
    Request {
        method: String,
        params: Value,
    },
    /// The server's stdout closed: it exited or crashed.
    Closed,
}

/// Answers server-to-client requests. Runs on the reader thread.
pub type RequestHandler = Box<dyn Fn(&str, &Value) -> Result<Value, (i64, String)> + Send>;

/// Message counters, for logs and the status view.
#[derive(Debug, Default)]
pub struct Stats {
    pub sent: AtomicI64,
    pub received: AtomicI64,
}

struct Shared {
    name: String,
    outgoing: Mutex<Option<Sender<Vec<u8>>>>,
    pending: Mutex<HashMap<i64, (String, Sender<RawResponse>)>>,
    next_id: AtomicI64,
    closed: AtomicBool,
    stats: Stats,
}

impl Shared {
    fn send(&self, message: &Value) -> bool {
        let Ok(body) = serde_json::to_vec(message) else {
            return false;
        };
        tracing::trace!(target: "quenchlight::lsp", "{} <- {}", self.name, String::from_utf8_lossy(&body));
        let outgoing = self.outgoing.lock().unwrap_or_else(|e| e.into_inner());
        match outgoing.as_ref() {
            Some(sender) => {
                self.stats.sent.fetch_add(1, Ordering::Relaxed);
                sender.send(body).is_ok()
            }
            None => false,
        }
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

/// One JSON-RPC connection.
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
    /// Start the reader and writer threads over a server's pipes. Messages
    /// other than responses go to the returned receiver.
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
            next_id: AtomicI64::new(1),
            closed: AtomicBool::new(false),
            stats: Stats::default(),
        });

        let writer_name = name.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{name}-lsp-write"))
            .spawn(move || {
                let mut writer = BufWriter::new(writer);
                for body in out_rx {
                    if let Err(error) = write_message(&mut writer, &body) {
                        tracing::debug!(target: "quenchlight::lsp", "{writer_name}: write failed: {error}");
                        break;
                    }
                }
            });
        if let Err(error) = spawned {
            tracing::error!(target: "quenchlight::lsp", "{name}: no writer thread: {error}");
        }

        let reader_shared = shared.clone();
        let spawned = std::thread::Builder::new()
            .name(format!("{name}-lsp-read"))
            .spawn(move || read_loop(reader_shared, reader, handler, in_tx));
        if let Err(error) = spawned {
            tracing::error!(target: "quenchlight::lsp", "{name}: no reader thread: {error}");
        }

        (Self { shared }, in_rx)
    }

    pub fn name(&self) -> &str {
        &self.shared.name
    }

    /// Whether the server's stdout has closed.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.load(Ordering::Acquire)
    }

    pub fn stats(&self) -> (i64, i64) {
        (
            self.shared.stats.sent.load(Ordering::Relaxed),
            self.shared.stats.received.load(Ordering::Relaxed),
        )
    }

    /// The number of requests still waiting for an answer.
    pub fn pending_count(&self) -> usize {
        self.shared
            .pending
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len()
    }

    /// Send a typed request.
    pub fn request<R>(&self, params: R::Params) -> PendingRequest<R::Result>
    where
        R: lsp_types::request::Request,
        R::Params: Serialize,
        R::Result: DeserializeOwned,
    {
        self.request_raw(
            R::METHOD,
            serde_json::to_value(params).unwrap_or(Value::Null),
        )
    }

    /// Send a request by method name, for protocol extensions.
    pub fn request_raw<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> PendingRequest<T> {
        let id = self.shared.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        if self.is_closed() {
            let _ = tx.send(Err(RequestError::Disconnected));
        } else {
            self.shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, (method.to_owned(), tx.clone()));
            let message = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
            if !self.shared.send(&message) {
                self.shared
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                let _ = tx.send(Err(RequestError::Disconnected));
            }
        }
        PendingRequest {
            id,
            method: method.to_owned(),
            started: Instant::now(),
            receiver: rx,
            shared: Arc::downgrade(&self.shared),
            _result: PhantomData,
        }
    }

    /// Send a typed notification.
    pub fn notify<N>(&self, params: N::Params)
    where
        N: lsp_types::notification::Notification,
        N::Params: Serialize,
    {
        self.notify_raw(
            N::METHOD,
            serde_json::to_value(params).unwrap_or(Value::Null),
        );
    }

    pub fn notify_raw(&self, method: &str, params: Value) {
        let message = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        self.shared.send(&message);
    }

    /// Stop sending. Pending requests fail with `Disconnected`. Closing the
    /// writer closes the server's stdin, which servers treat as a request to
    /// exit.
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

fn read_loop(
    shared: Arc<Shared>,
    reader: impl Read,
    handler: RequestHandler,
    events: Sender<Incoming>,
) {
    let mut reader = BufReader::with_capacity(64 * 1024, reader);
    loop {
        let body = match read_message(&mut reader) {
            Ok(Some(body)) => body,
            Ok(None) => break,
            Err(error) => {
                tracing::warn!(target: "quenchlight::lsp", "{}: read failed: {error}", shared.name);
                break;
            }
        };
        shared.stats.received.fetch_add(1, Ordering::Relaxed);
        tracing::trace!(target: "quenchlight::lsp", "{} -> {}", shared.name, String::from_utf8_lossy(&body));
        let message: Value = match serde_json::from_slice(&body) {
            Ok(message) => message,
            Err(error) => {
                tracing::warn!(target: "quenchlight::lsp", "{}: invalid JSON: {error}", shared.name);
                continue;
            }
        };
        let method = message.get("method").and_then(Value::as_str);
        let id = message.get("id").filter(|id| !id.is_null());
        match (method, id) {
            (Some(method), Some(id)) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let reply = match handler(method, &params) {
                    Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                    Err((code, text)) => json!({
                        "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": text }
                    }),
                };
                shared.send(&reply);
                let _ = events.send(Incoming::Request {
                    method: method.to_owned(),
                    params,
                });
            }
            (Some(method), None) => {
                let params = message.get("params").cloned().unwrap_or(Value::Null);
                let _ = events.send(Incoming::Notification {
                    method: method.to_owned(),
                    params,
                });
            }
            (None, Some(id)) => {
                let Some(id) = id.as_i64() else { continue };
                let entry = shared
                    .pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&id);
                let Some((_, sender)) = entry else { continue };
                let response = match message.get("error") {
                    Some(error) => {
                        let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
                        if code == codes::REQUEST_CANCELLED || code == codes::SERVER_CANCELLED {
                            Err(RequestError::Cancelled)
                        } else {
                            let text = error.get("message").and_then(Value::as_str).unwrap_or("");
                            Err(RequestError::Server {
                                code,
                                message: text.to_owned(),
                            })
                        }
                    }
                    None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = sender.send(response);
            }
            (None, None) => {}
        }
    }
    shared.closed.store(true, Ordering::Release);
    shared
        .outgoing
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    shared.fail_all_pending();
    let _ = events.send(Incoming::Closed);
}

/// A request in flight.
pub struct PendingRequest<T> {
    id: i64,
    method: String,
    started: Instant,
    receiver: Receiver<RawResponse>,
    shared: std::sync::Weak<Shared>,
    _result: PhantomData<fn() -> T>,
}

impl<T> fmt::Debug for PendingRequest<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingRequest")
            .field("id", &self.id)
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

impl<T: DeserializeOwned> PendingRequest<T> {
    pub fn id(&self) -> i64 {
        self.id
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The answer if it has arrived. Does not block.
    pub fn try_take(&self) -> Option<Result<T, RequestError>> {
        match self.receiver.try_recv() {
            Ok(response) => Some(decode(response)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(RequestError::Disconnected)),
        }
    }

    /// Block until the answer arrives or `timeout` passes. On timeout the
    /// request is cancelled.
    pub fn wait(self, timeout: Duration) -> Result<T, RequestError> {
        match self.receiver.recv_timeout(timeout) {
            Ok(response) => decode(response),
            Err(RecvTimeoutError::Timeout) => {
                self.cancel();
                Err(RequestError::Timeout)
            }
            Err(RecvTimeoutError::Disconnected) => Err(RequestError::Disconnected),
        }
    }

    /// Ask the server to stop working on this request (`$/cancelRequest`).
    /// The server may still answer, with a result or a cancellation error.
    pub fn cancel(&self) {
        if let Some(shared) = self.shared.upgrade() {
            let still_pending = shared
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&self.id);
            if still_pending {
                shared.send(&json!({
                    "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": self.id }
                }));
            }
        }
    }
}

fn decode<T: DeserializeOwned>(response: RawResponse) -> Result<T, RequestError> {
    let value = response?;
    serde_json::from_value(value).map_err(|error| RequestError::Decode(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{PipeReader, PipeWriter};

    /// A fake server on the other end of two pipes.
    struct Fake {
        reader: BufReader<PipeReader>,
        writer: PipeWriter,
    }

    impl Fake {
        fn recv(&mut self) -> Value {
            let body = read_message(&mut self.reader)
                .expect("read")
                .expect("message");
            serde_json::from_slice(&body).expect("json")
        }

        fn send(&mut self, value: Value) {
            write_message(&mut self.writer, &serde_json::to_vec(&value).expect("json"))
                .expect("write");
        }
    }

    fn connect() -> (Connection, Receiver<Incoming>, Fake) {
        let (server_reader, client_writer) = std::io::pipe().expect("pipe");
        let (client_reader, server_writer) = std::io::pipe().expect("pipe");
        let handler: RequestHandler = Box::new(|method, _| match method {
            "workspace/configuration" => Ok(json!([null])),
            _ => Err((codes::METHOD_NOT_FOUND, "unknown".into())),
        });
        let (connection, events) = Connection::start("fake", client_reader, client_writer, handler);
        let fake = Fake {
            reader: BufReader::new(server_reader),
            writer: server_writer,
        };
        (connection, events, fake)
    }

    #[test]
    fn request_response_notification_and_server_request() {
        let (connection, events, mut fake) = connect();
        let pending = connection.request_raw::<i64>("test/add", json!([1, 2]));
        let request = fake.recv();
        assert_eq!(request["method"], "test/add");
        fake.send(json!({ "jsonrpc": "2.0", "id": request["id"], "result": 3 }));
        assert_eq!(pending.wait(Duration::from_secs(5)), Ok(3));

        fake.send(json!({ "jsonrpc": "2.0", "method": "window/logMessage", "params": { "type": 3, "message": "hi" } }));
        match events.recv_timeout(Duration::from_secs(5)).expect("event") {
            Incoming::Notification { method, .. } => assert_eq!(method, "window/logMessage"),
            other => panic!("unexpected {other:?}"),
        }

        fake.send(json!({ "jsonrpc": "2.0", "id": "s1", "method": "workspace/configuration", "params": {} }));
        let reply = fake.recv();
        assert_eq!(reply["id"], "s1");
        assert_eq!(reply["result"], json!([null]));

        fake.send(json!({ "jsonrpc": "2.0", "id": 7, "method": "x/unknown" }));
        let reply = fake.recv();
        assert_eq!(reply["error"]["code"], codes::METHOD_NOT_FOUND);
    }

    #[test]
    fn cancel_sends_cancel_request() {
        let (connection, _events, mut fake) = connect();
        let pending = connection.request_raw::<Value>("slow", Value::Null);
        let request = fake.recv();
        pending.cancel();
        let cancel = fake.recv();
        assert_eq!(cancel["method"], "$/cancelRequest");
        assert_eq!(cancel["params"]["id"], request["id"]);
        fake.send(json!({ "jsonrpc": "2.0", "id": request["id"], "error": { "code": codes::REQUEST_CANCELLED, "message": "cancelled" } }));
        assert_eq!(
            pending.wait(Duration::from_secs(5)),
            Err(RequestError::Cancelled)
        );
    }

    #[test]
    fn server_exit_fails_pending_requests() {
        let (connection, events, fake) = connect();
        let pending = connection.request_raw::<Value>("never", Value::Null);
        drop(fake);
        assert_eq!(
            pending.wait(Duration::from_secs(5)),
            Err(RequestError::Disconnected)
        );
        let closed = std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(5)).ok())
            .any(|event| matches!(event, Incoming::Closed));
        assert!(closed);
        assert!(connection.is_closed());
        let after = connection.request_raw::<Value>("late", Value::Null);
        assert_eq!(
            after.wait(Duration::from_secs(1)),
            Err(RequestError::Disconnected)
        );
    }
}
