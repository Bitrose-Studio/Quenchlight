//! External process lifecycle: health, logs, cancellation and restart policy.
//!
//! Language servers, build tools and debug adapters all run as child processes
//! that talk over pipes. This crate owns the parts they share: starting a
//! process without a console window, keeping its stderr as a log, reporting
//! whether it is still alive, stopping it, and deciding whether a crashed
//! process may be started again. Commands that run to completion (builds,
//! `cargo metadata`) go through [`run`] instead, which streams their output and
//! can be cancelled. [`framing`] reads and writes the `Content-Length` framed
//! messages that language servers and debug adapters both speak.

pub mod framing;
mod log;
mod restart;
mod run;

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use crate::log::{LogBuffer, LogLine};
pub use crate::restart::{RestartDecision, RestartPolicy, RestartTracker};
pub use crate::run::{CancelToken, Captured, Outcome, RunResult, Stream, run, run_captured};

/// What to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(OsString, OsString)>,
}

impl ProcessSpec {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }
}

impl fmt::Display for ProcessSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.program.display())?;
        for arg in &self.args {
            write!(f, " {}", arg.to_string_lossy())?;
        }
        Ok(())
    }
}

/// Whether a process is still running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Running,
    /// The process ended. `code` is `None` when it was killed by a signal.
    Exited {
        code: Option<i32>,
        success: bool,
    },
}

impl From<ExitStatus> for Health {
    fn from(status: ExitStatus) -> Self {
        Health::Exited {
            code: status.code(),
            success: status.success(),
        }
    }
}

/// A running child process with piped stdin and stdout and a captured stderr.
///
/// Dropping it kills the process, so a crashed or abandoned session never
/// leaves a server running in the background.
pub struct ManagedProcess {
    name: String,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    log: Arc<LogBuffer>,
    started: Instant,
}

impl fmt::Debug for ManagedProcess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManagedProcess")
            .field("name", &self.name)
            .field("pid", &self.child.id())
            .finish_non_exhaustive()
    }
}

impl ManagedProcess {
    /// Start `spec`. `name` labels its log lines.
    pub fn spawn(name: impl Into<String>, spec: &ProcessSpec) -> io::Result<Self> {
        let name = name.into();
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(cwd) = &spec.cwd {
            command.current_dir(cwd);
        }
        for (key, value) in &spec.env {
            command.env(key, value);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW: a GUI app's children must not open consoles.
            command.creation_flags(0x0800_0000);
        }

        let mut child = command.spawn().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not start {}: {error}", spec.program.display()),
            )
        })?;
        let log = Arc::new(LogBuffer::new(name.clone(), 4000));
        if let Some(stderr) = child.stderr.take() {
            log.capture(stderr);
        }
        tracing::info!(target: "quenchlight::process", "{name}: started pid {} ({spec})", child.id());
        Ok(Self {
            name,
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            child,
            log,
            started: Instant::now(),
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn uptime(&self) -> Duration {
        self.started.elapsed()
    }

    /// The process's stdin, once. The caller owns writing to it.
    pub fn take_stdin(&mut self) -> Option<ChildStdin> {
        self.stdin.take()
    }

    /// The process's stdout, once. The caller owns reading from it.
    pub fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.stdout.take()
    }

    /// The captured stderr, shared with the thread that reads it.
    pub fn log(&self) -> Arc<LogBuffer> {
        self.log.clone()
    }

    /// Whether the process is still running. Does not block.
    pub fn health(&mut self) -> Health {
        match self.child.try_wait() {
            Ok(Some(status)) => status.into(),
            Ok(None) => Health::Running,
            Err(error) => {
                tracing::warn!(target: "quenchlight::process", "{}: status unknown: {error}", self.name);
                Health::Running
            }
        }
    }

    /// Wait up to `timeout` for the process to exit by itself.
    pub fn wait_timeout(&mut self, timeout: Duration) -> Option<Health> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.health() {
                Health::Running if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Health::Running => return None,
                exited => return Some(exited),
            }
        }
    }

    /// Stop the process immediately and reap it.
    pub fn kill(&mut self) -> Health {
        if let Health::Exited { .. } = self.health() {
            return self.health();
        }
        if let Err(error) = self.child.kill() {
            tracing::warn!(target: "quenchlight::process", "{}: kill failed: {error}", self.name);
        }
        match self.child.wait() {
            Ok(status) => {
                tracing::info!(target: "quenchlight::process", "{}: killed", self.name);
                status.into()
            }
            Err(_) => Health::Exited {
                code: None,
                success: false,
            },
        }
    }
}

impl Drop for ManagedProcess {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    /// A command that echoes stdin lines to stdout and writes one stderr line.
    fn echo_spec() -> ProcessSpec {
        if cfg!(windows) {
            ProcessSpec::new("powershell").args([
                "-NoProfile",
                "-Command",
                "[Console]::Error.WriteLine('ready'); while ($l = [Console]::In.ReadLine()) { [Console]::Out.WriteLine($l); [Console]::Out.Flush() }",
            ])
        } else {
            ProcessSpec::new("sh").args(["-c", "echo ready >&2; cat"])
        }
    }

    #[test]
    fn pipes_logs_and_kill() {
        let mut process = ManagedProcess::spawn("echo", &echo_spec()).expect("spawn");
        let mut stdin = process.take_stdin().expect("stdin");
        let mut stdout = BufReader::new(process.take_stdout().expect("stdout"));
        writeln!(stdin, "hello").expect("write");
        stdin.flush().expect("flush");
        let mut line = String::new();
        stdout.read_line(&mut line).expect("read");
        assert_eq!(line.trim(), "hello");
        assert_eq!(process.health(), Health::Running);

        let log = process.log();
        let deadline = Instant::now() + Duration::from_secs(10);
        while log.lines().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(log.lines()[0].text, "ready");

        assert!(matches!(process.kill(), Health::Exited { .. }));
        assert!(matches!(process.health(), Health::Exited { .. }));
    }

    #[test]
    fn missing_program_is_an_error() {
        let error = ManagedProcess::spawn("none", &ProcessSpec::new("quenchlight-no-such-program"))
            .expect_err("should fail");
        assert!(error.to_string().contains("quenchlight-no-such-program"));
    }
}
