//! The UI's handle on the open project and its build tasks.
//!
//! One `ProjectHub` per application. It loads the project folder on a
//! background thread (loading can run CMake or `cargo metadata`), runs tasks
//! through `quenchlight-build`, polls them on a timer and keeps their output
//! for the Build panel. Panels only render what the hub holds: project-system
//! logic stays in `quenchlight-project-model` (ARCHITECTURE.md).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, Global, Task};
use quenchlight_build::{Outcome, Problem, TaskEvent, TaskRun};
use quenchlight_project_model::{LoadOptions, Project, Task as ProjectTask, detect, load};

const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// Output lines kept for the Build panel; older lines are dropped.
const OUTPUT_LINES: usize = 5000;

/// Where loading the project folder is.
#[derive(Debug, Clone, PartialEq)]
pub enum LoadState {
    /// No folder was given.
    NoFolder,
    Loading,
    /// The projects found in the folder (several project systems can share
    /// one) and the ones that failed to load.
    Loaded {
        projects: Vec<Project>,
        errors: Vec<String>,
    },
}

/// The last task that finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    pub label: String,
    pub text: String,
    pub success: bool,
}

pub struct ProjectHub {
    folder: Option<PathBuf>,
    state: LoadState,
    run: Option<TaskRun>,
    output: VecDeque<String>,
    problems: Vec<Problem>,
    last: Option<RunSummary>,
    _poll: Task<()>,
    _load: Option<Task<()>>,
}

struct GlobalProjectHub(Entity<ProjectHub>);

impl Global for GlobalProjectHub {}

impl ProjectHub {
    /// Create the application's hub and start loading `folder`. Call once.
    pub fn init(folder: Option<PathBuf>, cx: &mut App) {
        let hub = cx.new(|cx: &mut Context<Self>| {
            let mut hub = Self {
                folder: folder.clone(),
                state: LoadState::NoFolder,
                run: None,
                output: VecDeque::new(),
                problems: Vec::new(),
                last: None,
                _poll: cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(POLL_INTERVAL).await;
                        if this.update(cx, |hub, cx| hub.poll(cx)).is_err() {
                            break;
                        }
                    }
                }),
                _load: None,
            };
            if let Some(folder) = folder {
                hub.reload(folder, cx);
            }
            hub
        });
        cx.set_global(GlobalProjectHub(hub));
    }

    pub fn global(cx: &App) -> Option<Entity<ProjectHub>> {
        cx.try_global::<GlobalProjectHub>().map(|hub| hub.0.clone())
    }

    /// Detect and load the projects in `folder` off the UI thread.
    pub fn reload(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.folder = Some(folder.clone());
        self.state = LoadState::Loading;
        cx.notify();
        let started = std::time::Instant::now();
        let work = cx.background_executor().spawn(async move {
            let options = LoadOptions::default();
            let mut projects = Vec::new();
            let mut errors = Vec::new();
            for detected in detect(&folder) {
                match load(&detected, &options) {
                    Ok(project) => projects.push(project),
                    Err(error) => errors.push(format!("{}: {error}", detected.kind)),
                }
            }
            if projects.is_empty() && errors.is_empty() {
                errors.push(format!(
                    "no CMake, Cargo, .NET, Unreal or Godot project in {}",
                    folder.display()
                ));
            }
            (projects, errors)
        });
        self._load = Some(cx.spawn(async move |this, cx| {
            let (projects, errors) = work.await;
            let _ = this.update(cx, |hub, cx| {
                tracing::info!(
                    target: "quenchlight::perf",
                    projects = projects.len(),
                    elapsed_ms = started.elapsed().as_millis(),
                    "project loaded"
                );
                hub.state = LoadState::Loaded { projects, errors };
                hub._load = None;
                cx.notify();
            });
        }));
    }

    pub fn folder(&self) -> Option<&PathBuf> {
        self.folder.as_ref()
    }

    pub fn state(&self) -> &LoadState {
        &self.state
    }

    pub fn projects(&self) -> &[Project] {
        match &self.state {
            LoadState::Loaded { projects, .. } => projects,
            _ => &[],
        }
    }

    /// The task the toolbar's Build button runs.
    pub fn default_build(&self) -> Option<&ProjectTask> {
        self.projects().iter().find_map(Project::default_build)
    }

    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    pub fn running_label(&self) -> Option<&str> {
        self.run.as_ref().map(TaskRun::label)
    }

    pub fn output(&self) -> &VecDeque<String> {
        &self.output
    }

    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    pub fn last(&self) -> Option<&RunSummary> {
        self.last.as_ref()
    }

    /// Run `task`, replacing the output of the previous one. Ignored while
    /// another task runs.
    pub fn run(&mut self, task: &ProjectTask, cx: &mut Context<Self>) {
        if self.run.is_some() {
            return;
        }
        self.output.clear();
        self.problems.clear();
        self.push_line(format!("> {}", task.spec));
        self.run = Some(TaskRun::start(task));
        cx.notify();
    }

    pub fn cancel(&mut self) {
        if let Some(run) = &self.run {
            run.cancel();
        }
    }

    fn push_line(&mut self, line: String) {
        if self.output.len() == OUTPUT_LINES {
            self.output.pop_front();
        }
        self.output.push_back(line);
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let Some(run) = &mut self.run else {
            return;
        };
        let events = run.poll();
        if events.is_empty() {
            return;
        }
        let label = run.label().to_owned();
        let mut finished = None;
        for event in events {
            match event {
                TaskEvent::Output { line, .. } => self.push_line(line),
                TaskEvent::Problem(problem) => self.problems.push(problem),
                TaskEvent::Finished { outcome, duration } => {
                    let text = match outcome {
                        Outcome::Exited { success: true, .. } => {
                            format!("succeeded in {:.1} s", duration.as_secs_f64())
                        }
                        Outcome::Exited { code, .. } => format!(
                            "failed (exit code {}) after {:.1} s",
                            code.map_or("none".to_owned(), |c| c.to_string()),
                            duration.as_secs_f64()
                        ),
                        Outcome::Cancelled => "cancelled".to_owned(),
                        Outcome::TimedOut => "timed out".to_owned(),
                    };
                    finished = Some(RunSummary {
                        label: label.clone(),
                        text,
                        success: outcome.success(),
                    });
                }
                TaskEvent::Failed { message } => {
                    finished = Some(RunSummary {
                        label: label.clone(),
                        text: format!("could not start: {message}"),
                        success: false,
                    });
                }
            }
        }
        if let Some(summary) = finished {
            self.push_line(format!("{}: {}", summary.label, summary.text));
            self.last = Some(summary);
            self.run = None;
        }
        cx.notify();
    }
}
