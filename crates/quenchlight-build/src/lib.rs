//! Task, build and run-configuration execution.
//!
//! A [`TaskRun`] runs one [`Task`] from the project model on a background
//! thread. The caller polls it for output lines (the UI does so every frame)
//! and can cancel it, which stops the whole process tree. Compiler messages
//! in the output are collected as [`Problem`]s so the UI can list them and
//! jump to the file.

mod problems;

use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;
use std::time::Duration;

pub use quenchlight_process::{CancelToken, Outcome, Stream};
pub use quenchlight_project_model::Task;

pub use crate::problems::{Problem, ProblemSeverity, parse_problem};

/// Something that happened while a task ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskEvent {
    Output {
        stream: Stream,
        line: String,
    },
    /// A compiler message found in the output.
    Problem(Problem),
    /// The task ended. The last event of a run.
    Finished {
        outcome: Outcome,
        duration: Duration,
    },
    /// The task could not be started.
    Failed {
        message: String,
    },
}

/// How a finished task went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskResult {
    pub outcome: Option<Outcome>,
    pub duration: Duration,
    pub problems: Vec<Problem>,
    /// Set when the task could not be started.
    pub error: Option<String>,
}

impl TaskResult {
    pub fn success(&self) -> bool {
        self.outcome.is_some_and(Outcome::success)
    }
}

/// A task running on a background thread.
#[derive(Debug)]
pub struct TaskRun {
    label: String,
    cancel: CancelToken,
    events: Receiver<TaskEvent>,
    thread: Option<JoinHandle<()>>,
    finished: bool,
}

impl TaskRun {
    /// Start `task`. Returns at once.
    pub fn start(task: &Task) -> Self {
        let cancel = CancelToken::new();
        let (tx, events) = mpsc::channel();
        let spec = task.spec.clone();
        let label = task.label.clone();
        let thread_cancel = cancel.clone();
        let thread = std::thread::Builder::new()
            .name(format!("task {label}"))
            .spawn(move || {
                tracing::info!(target: "quenchlight::build", "task: {spec}");
                let send = |event| {
                    let _ = tx.send(event);
                };
                let result =
                    quenchlight_process::run(&spec, &thread_cancel, None, |stream, line| {
                        let line = strip_ansi(line);
                        if let Some(problem) = parse_problem(&line) {
                            send(TaskEvent::Problem(problem));
                        }
                        send(TaskEvent::Output { stream, line });
                    });
                match result {
                    Ok(result) => send(TaskEvent::Finished {
                        outcome: result.outcome,
                        duration: result.duration,
                    }),
                    Err(error) => send(TaskEvent::Failed {
                        message: error.to_string(),
                    }),
                }
            });
        let thread = match thread {
            Ok(thread) => Some(thread),
            Err(error) => {
                tracing::error!(target: "quenchlight::build", "no task thread: {error}");
                None
            }
        };
        Self {
            label: task.label.clone(),
            cancel,
            events,
            thread,
            finished: false,
        }
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// Stop the task and everything it started. Its `Finished` event reports
    /// [`Outcome::Cancelled`].
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// The events since the last call. Does not block.
    pub fn poll(&mut self) -> Vec<TaskEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            if matches!(event, TaskEvent::Finished { .. } | TaskEvent::Failed { .. }) {
                self.finished = true;
            }
            events.push(event);
        }
        if self.thread.is_none() && !self.finished {
            self.finished = true;
            events.push(TaskEvent::Failed {
                message: "could not start a thread for the task".to_owned(),
            });
        }
        events
    }

    /// Block until the task ends, passing each event to `on_event`.
    pub fn wait(mut self, mut on_event: impl FnMut(&TaskEvent)) -> TaskResult {
        let mut result = TaskResult {
            outcome: None,
            duration: Duration::ZERO,
            problems: Vec::new(),
            error: None,
        };
        let mut handle = |event: TaskEvent, result: &mut TaskResult| {
            on_event(&event);
            match event {
                TaskEvent::Problem(problem) => result.problems.push(problem),
                TaskEvent::Finished { outcome, duration } => {
                    result.outcome = Some(outcome);
                    result.duration = duration;
                }
                TaskEvent::Failed { message } => result.error = Some(message),
                TaskEvent::Output { .. } => {}
            }
        };
        if self.thread.is_none() {
            result.error = Some("could not start a thread for the task".to_owned());
            return result;
        }
        while let Ok(event) = self.events.recv() {
            handle(event, &mut result);
        }
        self.finished = true;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        result
    }
}

/// `line` without ANSI escape sequences (colours, cursor moves), which tools
/// such as Godot write even into a pipe.
pub fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.peek() {
            // CSI: ESC [ parameters final-byte
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            // OSC: ESC ] ... BEL or ESC \
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{7}' || (next == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

impl Drop for TaskRun {
    fn drop(&mut self) {
        // An abandoned build must not keep compiling in the background.
        if !self.finished {
            self.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quenchlight_project_model::{ProcessSpec, TaskKind};

    fn task(windows: &str, unix: &str) -> Task {
        let spec = if cfg!(windows) {
            ProcessSpec::new("powershell").args(["-NoProfile", "-Command", windows])
        } else {
            ProcessSpec::new("sh").args(["-c", unix])
        };
        Task {
            label: "test".into(),
            kind: TaskKind::Build,
            target: None,
            spec,
        }
    }

    #[test]
    fn reports_output_problems_and_exit() {
        let task = task(
            "Write-Output 'compiling'; Write-Output 'src/a.cpp:3:5: error: expected ;'; exit 1",
            "echo compiling; echo 'src/a.cpp:3:5: error: expected ;'; exit 1",
        );
        let mut lines = Vec::new();
        let result = TaskRun::start(&task).wait(|event| {
            if let TaskEvent::Output { line, .. } = event {
                lines.push(line.clone());
            }
        });
        assert_eq!(lines, ["compiling", "src/a.cpp:3:5: error: expected ;"]);
        assert!(!result.success());
        assert_eq!(result.problems.len(), 1);
        assert_eq!(result.problems[0].line, Some(3));
    }

    #[test]
    fn cancel_ends_the_run() {
        let task = task("Start-Sleep -Seconds 60", "sleep 60");
        let mut run = TaskRun::start(&task);
        std::thread::sleep(Duration::from_millis(300));
        run.cancel();
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let mut outcome = None;
        while outcome.is_none() && std::time::Instant::now() < deadline {
            for event in run.poll() {
                if let TaskEvent::Finished { outcome: o, .. } = event {
                    outcome = Some(o);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(outcome, Some(Outcome::Cancelled));
        assert!(run.is_finished());
    }

    #[test]
    fn ansi_sequences_are_removed() {
        assert_eq!(
            strip_ansi("\u{1b}[92m\u{1b}[1m[ DONE ]\u{1b}[22m update\u{1b}[0m"),
            "[ DONE ] update"
        );
        assert_eq!(strip_ansi("\u{1b}]0;title\u{7}plain"), "plain");
        assert_eq!(strip_ansi("no escapes"), "no escapes");
    }

    #[test]
    fn missing_program_fails() {
        let task = Task {
            label: "missing".into(),
            kind: TaskKind::Build,
            target: None,
            spec: ProcessSpec::new("quenchlight-no-such-tool"),
        };
        let result = TaskRun::start(&task).wait(|_| {});
        assert!(
            result
                .error
                .is_some_and(|e| e.contains("quenchlight-no-such-tool"))
        );
    }
}
