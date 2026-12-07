//! Commands that run to completion: builds, `cargo metadata`, CMake configure.
//!
//! Unlike a [`ManagedProcess`](crate::ManagedProcess), which keeps a server's
//! pipes open for a protocol, these commands are read line by line until they
//! exit. They can be cancelled from another thread, and cancelling stops the
//! whole process tree: a build script that started a compiler must not leave
//! the compiler running.

use std::io::{self, BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use crate::ProcessSpec;

/// A flag another thread sets to stop a command.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Which pipe a line came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// How a command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The process exited. `code` is `None` when a signal ended it.
    Exited { code: Option<i32>, success: bool },
    /// Stopped through the [`CancelToken`].
    Cancelled,
    /// Stopped because it ran longer than the time limit.
    TimedOut,
}

impl Outcome {
    pub fn success(self) -> bool {
        matches!(self, Outcome::Exited { success: true, .. })
    }
}

/// The result of [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    pub outcome: Outcome,
    pub duration: Duration,
}

/// The result of [`run_captured`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Captured {
    pub outcome: Outcome,
    pub duration: Duration,
    pub stdout: String,
    pub stderr: String,
}

/// Run `spec` to completion, passing each output line to `on_line` as it
/// arrives. Returns when the process has exited and both pipes are drained,
/// or once it was cancelled or ran past `timeout`.
///
/// Output is decoded as UTF-8, with invalid bytes replaced: compilers on
/// Windows may write in the console code page.
pub fn run(
    spec: &ProcessSpec,
    cancel: &CancelToken,
    timeout: Option<Duration>,
    mut on_line: impl FnMut(Stream, &str),
) -> io::Result<RunResult> {
    let started = Instant::now();
    let mut child = spawn(spec)?;
    let (tx, rx) = mpsc::channel::<(Stream, String)>();
    let mut readers = 0;
    if let Some(stdout) = child.stdout.take() {
        readers += 1;
        forward_lines(stdout, Stream::Stdout, tx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        readers += 1;
        forward_lines(stderr, Stream::Stderr, tx.clone());
    }
    drop(tx);
    tracing::info!(target: "quenchlight::process", "run: pid {} ({spec})", child.id());

    let deadline = timeout.map(|t| started + t);
    let mut stopped = None;
    let mut open = readers;
    // Read until both pipes close. A pipe can stay open after the process
    // exits when a grandchild inherited it, so the exit status is also
    // checked on every tick.
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok((stream, line)) => on_line(stream, &line),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if cancel.is_cancelled() {
            stopped = Some(Outcome::Cancelled);
        } else if deadline.is_some_and(|d| Instant::now() >= d) {
            stopped = Some(Outcome::TimedOut);
        }
        if stopped.is_some() {
            kill_tree(&mut child);
            break;
        }
        if open == 0 {
            break;
        }
        if let Ok(Some(_)) = child.try_wait() {
            // Give the readers a moment to deliver what is buffered, then
            // stop waiting for pipes a grandchild may hold.
            let grace = Instant::now() + Duration::from_millis(500);
            while let Ok((stream, line)) = rx.recv_timeout(
                grace
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1)),
            ) {
                on_line(stream, &line);
                if Instant::now() >= grace {
                    break;
                }
            }
            open = 0;
        }
    }
    // Deliver anything still queued, without waiting.
    while let Ok((stream, line)) = rx.try_recv() {
        on_line(stream, &line);
    }

    let outcome = match stopped {
        Some(outcome) => outcome,
        None => {
            let status = child.wait()?;
            Outcome::Exited {
                code: status.code(),
                success: status.success(),
            }
        }
    };
    let duration = started.elapsed();
    tracing::info!(target: "quenchlight::process", "run: {outcome:?} after {duration:?} ({spec})");
    Ok(RunResult { outcome, duration })
}

/// Run `spec` to completion and keep its output.
pub fn run_captured(
    spec: &ProcessSpec,
    cancel: &CancelToken,
    timeout: Option<Duration>,
) -> io::Result<Captured> {
    let mut stdout = String::new();
    let mut stderr = String::new();
    let result = run(spec, cancel, timeout, |stream, line| {
        let target = match stream {
            Stream::Stdout => &mut stdout,
            Stream::Stderr => &mut stderr,
        };
        target.push_str(line);
        target.push('\n');
    })?;
    Ok(Captured {
        outcome: result.outcome,
        duration: result.duration,
        stdout,
        stderr,
    })
}

fn spawn(spec: &ProcessSpec) -> io::Result<Child> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .stdin(Stdio::null())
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
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group, so cancelling can stop the whole tree.
        command.process_group(0);
    }
    command.spawn().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!("could not start {}: {error}", spec.program.display()),
        )
    })
}

fn forward_lines(
    pipe: impl Read + Send + 'static,
    stream: Stream,
    tx: mpsc::Sender<(Stream, String)>,
) {
    let spawned = std::thread::Builder::new()
        .name("process-output".into())
        .spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut buffer = Vec::new();
            loop {
                buffer.clear();
                match reader.read_until(b'\n', &mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let line = String::from_utf8_lossy(&buffer);
                        let line = line.trim_end_matches(['\r', '\n']);
                        if tx.send((stream, line.to_owned())).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    if let Err(error) = spawned {
        tracing::error!(target: "quenchlight::process", "no output reader thread: {error}");
    }
}

/// Stop a process and everything it started.
fn kill_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let status = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000)
            .status();
        if !status.is_ok_and(|s| s.success()) {
            let _ = child.kill();
        }
    }
    #[cfg(unix)]
    {
        // The child leads its own process group (see `spawn`).
        let status = Command::new("kill")
            .args(["-KILL", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if !status.is_ok_and(|s| s.success()) {
            let _ = child.kill();
        }
    }
    #[cfg(not(any(windows, unix)))]
    let _ = child.kill();
    let _ = child.wait();
    tracing::info!(target: "quenchlight::process", "run: stopped pid {pid} and its children");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script_windows: &str, script_unix: &str) -> ProcessSpec {
        if cfg!(windows) {
            ProcessSpec::new("powershell").args(["-NoProfile", "-Command", script_windows])
        } else {
            ProcessSpec::new("sh").args(["-c", script_unix])
        }
    }

    #[test]
    fn captures_both_streams_and_exit_code() {
        let spec = shell(
            "Write-Output 'out1'; [Console]::Error.WriteLine('err1'); Write-Output 'out2'; exit 3",
            "echo out1; echo err1 >&2; echo out2; exit 3",
        );
        let captured = run_captured(&spec, &CancelToken::new(), None).expect("run");
        assert_eq!(captured.stdout, "out1\nout2\n");
        assert_eq!(captured.stderr, "err1\n");
        assert_eq!(
            captured.outcome,
            Outcome::Exited {
                code: Some(3),
                success: false
            }
        );
    }

    #[test]
    fn cancel_stops_a_long_command() {
        let spec = shell("Start-Sleep -Seconds 60", "sleep 60");
        let cancel = CancelToken::new();
        let trigger = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            trigger.cancel();
        });
        let result = run(&spec, &cancel, None, |_, _| {}).expect("run");
        assert_eq!(result.outcome, Outcome::Cancelled);
        assert!(result.duration < Duration::from_secs(30));
    }

    #[test]
    fn timeout_stops_a_long_command() {
        let spec = shell("Start-Sleep -Seconds 60", "sleep 60");
        let result = run(
            &spec,
            &CancelToken::new(),
            Some(Duration::from_millis(300)),
            |_, _| {},
        )
        .expect("run");
        assert_eq!(result.outcome, Outcome::TimedOut);
    }
}
