//! One debug session: an adapter process, its connection, and the DAP
//! start-up sequence.
//!
//! The order DAP asks for is: `initialize`, then `launch` (whose response may
//! come late), then the `initialized` event, then breakpoints, then
//! `configurationDone`. Adapters differ in when they answer `launch`, so the
//! session sends it, sets breakpoints once `initialized` arrives, and only then
//! waits for the `launch` response.
//!
//! The calls block for at most the session's request timeout. The workbench
//! will drive a session from a background task, as it does language servers.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use quenchlight_process::{Health, LogBuffer, ManagedProcess, ProcessSpec};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::client::{Connection, Incoming, RequestError, refuse_all};
use crate::model::{
    Breakpoint, Capabilities, Scope, SourceBreakpoint, StackFrame, Stopped, Thread, Variable,
};

/// Why a session operation failed.
#[derive(Debug)]
pub enum SessionError {
    /// The adapter could not be started.
    Start(std::io::Error),
    /// A request failed.
    Request {
        command: &'static str,
        error: RequestError,
    },
    /// An expected event did not arrive in time.
    NoEvent { event: &'static str },
    /// The adapter's output closed.
    Closed,
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Start(error) => write!(f, "could not start the adapter: {error}"),
            SessionError::Request { command, error } => write!(f, "{command}: {error}"),
            SessionError::NoEvent { event } => write!(f, "no {event} event in time"),
            SessionError::Closed => f.write_str("the adapter exited"),
        }
    }
}

impl std::error::Error for SessionError {}

/// How to start an adapter that speaks DAP on stdin and stdout.
#[derive(Debug, Clone)]
pub struct AdapterConfig {
    /// Label for logs.
    pub name: String,
    /// Sent as `adapterID` in `initialize`.
    pub adapter_id: String,
    pub spec: ProcessSpec,
}

/// What to debug. `extra` is merged into the `launch` arguments for
/// adapter-specific settings.
#[derive(Debug, Clone, Default)]
pub struct LaunchConfig {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub stop_on_entry: bool,
    pub extra: serde_json::Map<String, Value>,
}

/// Why the debuggee stopped running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Halt {
    Stopped(Stopped),
    /// The debuggee exited, with its exit code when the adapter reports one.
    Exited(Option<i64>),
    /// The session ended without an `exited` event.
    Terminated,
}

/// Breakpoints for one source file.
#[derive(Debug, Clone)]
pub struct FileBreakpoints {
    pub path: PathBuf,
    pub breakpoints: Vec<SourceBreakpoint>,
}

/// A running debug session.
pub struct Session {
    process: ManagedProcess,
    connection: Connection,
    incoming: Receiver<Incoming>,
    /// Events read while waiting for a different one, oldest first.
    backlog: VecDeque<Incoming>,
    capabilities: Capabilities,
    timeout: Duration,
    debuggee_pid: Option<u32>,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("adapter", &self.connection.name())
            .field("debuggee_pid", &self.debuggee_pid)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Start the adapter and send `initialize`.
    pub fn start(adapter: &AdapterConfig, timeout: Duration) -> Result<Self, SessionError> {
        let mut process =
            ManagedProcess::spawn(&adapter.name, &adapter.spec).map_err(SessionError::Start)?;
        let (Some(stdout), Some(stdin)) = (process.take_stdout(), process.take_stdin()) else {
            return Err(SessionError::Start(std::io::Error::other(
                "adapter pipes missing",
            )));
        };
        let (connection, incoming) =
            Connection::start(adapter.name.clone(), stdout, stdin, refuse_all());
        let mut session = Self {
            process,
            connection,
            incoming,
            backlog: VecDeque::new(),
            capabilities: Capabilities::default(),
            timeout,
            debuggee_pid: None,
        };
        let body = session.call(
            "initialize",
            json!({
                "clientID": "quenchlight",
                "clientName": "Quenchlight",
                "adapterID": adapter.adapter_id,
                "linesStartAt1": true,
                "columnsStartAt1": true,
                "pathFormat": "path",
                "supportsVariableType": true,
                "supportsRunInTerminalRequest": false,
            }),
        )?;
        session.capabilities = serde_json::from_value(body).unwrap_or_default();
        session
            .connection
            .set_cancel_supported(session.capabilities.supports_cancel_request);
        Ok(session)
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// The adapter's stderr.
    pub fn adapter_log(&self) -> Arc<LogBuffer> {
        self.process.log()
    }

    pub fn adapter_pid(&self) -> u32 {
        self.process.pid()
    }

    /// The debuggee's process id, once the adapter has reported it in a
    /// `process` event.
    pub fn debuggee_pid(&self) -> Option<u32> {
        self.debuggee_pid
    }

    /// Launch the program with `breakpoints` set before it runs. Returns the
    /// adapter's view of each breakpoint, in order.
    pub fn launch(
        &mut self,
        config: &LaunchConfig,
        breakpoints: &[FileBreakpoints],
    ) -> Result<Vec<Breakpoint>, SessionError> {
        let mut arguments = json!({
            "program": config.program.to_string_lossy(),
            "args": config.args,
            "stopOnEntry": config.stop_on_entry,
        });
        if let Some(cwd) = &config.cwd {
            arguments["cwd"] = json!(cwd.to_string_lossy());
        }
        for (key, value) in &config.extra {
            arguments[key] = value.clone();
        }
        let launch = self.connection.request("launch", arguments);
        self.wait_event("initialized", self.timeout)?;

        let mut resolved = Vec::new();
        for file in breakpoints {
            resolved.extend(self.set_breakpoints(&file.path, &file.breakpoints)?);
        }
        if self.capabilities.supports_configuration_done_request {
            self.call("configurationDone", Value::Null)?;
        }
        launch
            .wait(self.timeout)
            .map_err(|error| SessionError::Request {
                command: "launch",
                error,
            })?;
        Ok(resolved)
    }

    /// Replace the breakpoints in one file.
    pub fn set_breakpoints(
        &mut self,
        path: &Path,
        breakpoints: &[SourceBreakpoint],
    ) -> Result<Vec<Breakpoint>, SessionError> {
        let body = self.call(
            "setBreakpoints",
            json!({ "source": { "path": path.to_string_lossy() }, "breakpoints": breakpoints }),
        )?;
        decode("setBreakpoints", body.get("breakpoints").cloned())
    }

    /// Wait for the next `stopped` event. Output and other events read on the
    /// way stay in [`Session::take_events`].
    pub fn wait_stopped(&mut self, timeout: Duration) -> Result<Stopped, SessionError> {
        let body = self.wait_event("stopped", timeout)?;
        decode("stopped", Some(body))
    }

    /// Wait for the debuggee to stop, exit or end the session, whichever
    /// comes first. Adapters that attach often send `terminated` without
    /// `exited`.
    pub fn wait_stopped_or_exited(&mut self, timeout: Duration) -> Result<Halt, SessionError> {
        let (event, body) = self.wait_any(&["stopped", "exited", "terminated"], timeout)?;
        match event.as_str() {
            "stopped" => decode("stopped", Some(body)).map(Halt::Stopped),
            "exited" => Ok(Halt::Exited(body.get("exitCode").and_then(Value::as_i64))),
            _ => Ok(Halt::Terminated),
        }
    }

    /// Wait for the debuggee to exit. Returns its exit code.
    pub fn wait_exited(&mut self, timeout: Duration) -> Result<Option<i64>, SessionError> {
        let body = self.wait_event("exited", timeout)?;
        Ok(body.get("exitCode").and_then(Value::as_i64))
    }

    pub fn threads(&mut self) -> Result<Vec<Thread>, SessionError> {
        let body = self.call("threads", Value::Null)?;
        decode("threads", body.get("threads").cloned())
    }

    pub fn stack_trace(
        &mut self,
        thread_id: i64,
        levels: u32,
    ) -> Result<Vec<StackFrame>, SessionError> {
        let body = self.call(
            "stackTrace",
            json!({ "threadId": thread_id, "startFrame": 0, "levels": levels }),
        )?;
        decode("stackTrace", body.get("stackFrames").cloned())
    }

    pub fn scopes(&mut self, frame_id: i64) -> Result<Vec<Scope>, SessionError> {
        let body = self.call("scopes", json!({ "frameId": frame_id }))?;
        decode("scopes", body.get("scopes").cloned())
    }

    pub fn variables(&mut self, reference: i64) -> Result<Vec<Variable>, SessionError> {
        let body = self.call("variables", json!({ "variablesReference": reference }))?;
        decode("variables", body.get("variables").cloned())
    }

    /// Evaluate an expression in a frame, as a watch would.
    pub fn evaluate(&mut self, expression: &str, frame_id: i64) -> Result<String, SessionError> {
        let body = self.call(
            "evaluate",
            json!({ "expression": expression, "frameId": frame_id, "context": "watch" }),
        )?;
        Ok(body
            .get("result")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    pub fn step_over(&mut self, thread_id: i64) -> Result<(), SessionError> {
        self.call("next", json!({ "threadId": thread_id }))
            .map(drop)
    }

    pub fn step_in(&mut self, thread_id: i64) -> Result<(), SessionError> {
        self.call("stepIn", json!({ "threadId": thread_id }))
            .map(drop)
    }

    pub fn step_out(&mut self, thread_id: i64) -> Result<(), SessionError> {
        self.call("stepOut", json!({ "threadId": thread_id }))
            .map(drop)
    }

    pub fn continue_(&mut self, thread_id: i64) -> Result<(), SessionError> {
        self.call("continue", json!({ "threadId": thread_id }))
            .map(drop)
    }

    pub fn pause(&mut self, thread_id: i64) -> Result<(), SessionError> {
        self.call("pause", json!({ "threadId": thread_id }))
            .map(drop)
    }

    /// Events read while waiting for others, oldest first.
    pub fn take_events(&mut self) -> Vec<Incoming> {
        self.drain_ready();
        self.backlog.drain(..).collect()
    }

    /// End the session: ask the adapter to disconnect (and end the debuggee
    /// when `terminate_debuggee` and the adapter supports it), give it `grace`
    /// to answer and `grace` again to exit, then kill it. Returns how the
    /// adapter process ended.
    pub fn disconnect(mut self, terminate_debuggee: bool, grace: Duration) -> Health {
        let arguments = if self.capabilities.support_terminate_debuggee {
            json!({ "terminateDebuggee": terminate_debuggee })
        } else {
            Value::Null
        };
        let request = self.connection.request("disconnect", arguments);
        if let Err(error) = request.wait(grace) {
            tracing::debug!(target: "quenchlight::dap", "disconnect: {error}");
        }
        self.connection.close();
        match self.process.wait_timeout(grace) {
            Some(health) => health,
            None => {
                tracing::warn!(target: "quenchlight::dap", "{}: did not exit after disconnect; killing", self.connection.name());
                self.process.kill()
            }
        }
    }

    /// Kill the adapter without asking. For a hung adapter, and to test what
    /// happens to the debuggee when its debugger dies.
    pub fn kill(mut self) -> Health {
        self.connection.close();
        self.process.kill()
    }

    fn call(&mut self, command: &'static str, arguments: Value) -> Result<Value, SessionError> {
        let result = self
            .connection
            .request(command, arguments)
            .wait(self.timeout);
        self.drain_ready();
        result.map_err(|error| SessionError::Request { command, error })
    }

    /// Move events that have already arrived into the backlog, noting the
    /// debuggee's process id on the way.
    fn drain_ready(&mut self) {
        while let Ok(message) = self.incoming.try_recv() {
            self.note(&message);
            self.backlog.push_back(message);
        }
    }

    fn note(&mut self, message: &Incoming) {
        if let Incoming::Event { event, body } = message
            && event == "process"
            && let Some(pid) = body.get("systemProcessId").and_then(Value::as_u64)
        {
            self.debuggee_pid = u32::try_from(pid).ok();
        }
    }

    fn wait_event(&mut self, name: &'static str, timeout: Duration) -> Result<Value, SessionError> {
        self.wait_any(&[name], timeout).map(|(_, body)| body)
    }

    /// Wait for the first event named in `names`. Earlier events of other
    /// kinds stay in the backlog.
    fn wait_any(
        &mut self,
        names: &[&'static str],
        timeout: Duration,
    ) -> Result<(String, Value), SessionError> {
        let wanted = |message: &Incoming| matches!(message, Incoming::Event { event, .. } if names.contains(&event.as_str()));
        self.drain_ready();
        if let Some(Incoming::Event { event, body }) = self
            .backlog
            .iter()
            .position(wanted)
            .and_then(|i| self.backlog.remove(i))
        {
            return Ok((event, body));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.incoming.recv_timeout(left) {
                Ok(message) if wanted(&message) => {
                    self.note(&message);
                    if let Incoming::Event { event, body } = message {
                        return Ok((event, body));
                    }
                }
                Ok(Incoming::Closed) => {
                    self.backlog.push_back(Incoming::Closed);
                    return Err(SessionError::Closed);
                }
                Ok(other) => {
                    self.note(&other);
                    self.backlog.push_back(other);
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(SessionError::NoEvent {
                        event: names.first().copied().unwrap_or("any"),
                    });
                }
                Err(RecvTimeoutError::Disconnected) => return Err(SessionError::Closed),
            }
        }
    }
}

fn decode<T: DeserializeOwned>(
    command: &'static str,
    value: Option<Value>,
) -> Result<T, SessionError> {
    serde_json::from_value(value.unwrap_or(Value::Null)).map_err(|error| SessionError::Request {
        command,
        error: RequestError::Decode(error.to_string()),
    })
}
