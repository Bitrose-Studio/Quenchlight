//! The UI's handle on language services.
//!
//! One `LanguageHub` per application owns the [`LanguageService`], polls it on
//! a timer (the service never blocks) and broadcasts what changed. Editor
//! views and the workbench subscribe to it; none of them talks to a language
//! server directly (ARCHITECTURE.md).

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task, WeakEntity};
use quenchlight_language::{LanguageService, ServiceEvent, StatusState, same_file};

use crate::panels::EditorPanel;

/// How often the hub checks the servers for news.
const POLL_INTERVAL: Duration = Duration::from_millis(30);

#[derive(Debug, Clone, PartialEq)]
pub enum HubEvent {
    /// Diagnostics for this file changed.
    Diagnostics(PathBuf),
    /// Show `path` with `range` selected (go-to-definition into another file).
    Open { path: PathBuf, range: Range<usize> },
}

pub struct LanguageHub {
    service: LanguageService,
    /// The latest message for the status bar.
    message: Option<String>,
    /// Editor tabs showing files, so go-to-definition can reuse a tab.
    editors: Vec<(PathBuf, WeakEntity<EditorPanel>)>,
    _poll: Task<()>,
}

struct GlobalHub(Entity<LanguageHub>);

impl Global for GlobalHub {}

impl EventEmitter<HubEvent> for LanguageHub {}

impl LanguageHub {
    /// Create the application's hub. Call once at startup.
    pub fn init(cx: &mut App) {
        let hub = cx.new(|cx: &mut Context<Self>| Self {
            service: LanguageService::new(),
            message: None,
            editors: Vec::new(),
            _poll: cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(POLL_INTERVAL).await;
                    if this.update(cx, |hub, cx| hub.poll(cx)).is_err() {
                        break;
                    }
                }
            }),
        });
        cx.set_global(GlobalHub(hub));
    }

    pub fn global(cx: &App) -> Option<Entity<LanguageHub>> {
        cx.try_global::<GlobalHub>().map(|hub| hub.0.clone())
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let mut status_changed = false;
        for event in self.service.poll() {
            match event {
                ServiceEvent::Diagnostics(path) => cx.emit(HubEvent::Diagnostics(path)),
                ServiceEvent::Status => status_changed = true,
                ServiceEvent::Message(text) => {
                    tracing::info!(target: "quenchlight::lsp", "{text}");
                    self.message = Some(text);
                    status_changed = true;
                }
            }
        }
        if status_changed {
            cx.notify();
        }
    }

    pub fn service(&self) -> &LanguageService {
        &self.service
    }

    /// Start language services for a file. Problems (a server that is not
    /// installed) go to the status bar; the editor works without them.
    pub fn open(&mut self, path: &Path, text: &str, cx: &mut Context<Self>) -> bool {
        match self.service.open(path, text) {
            Ok(handled) => handled,
            Err(error) => {
                tracing::warn!(target: "quenchlight::lsp", file = %path.display(), "{error}");
                self.message = Some(error);
                cx.notify();
                false
            }
        }
    }

    pub fn register_editor(&mut self, path: &Path, panel: WeakEntity<EditorPanel>) {
        self.editors.retain(|(_, p)| p.upgrade().is_some());
        self.editors.push((path.to_owned(), panel));
    }

    /// An open editor tab for `path`, if there is one.
    pub fn find_editor(&self, path: &Path) -> Option<Entity<EditorPanel>> {
        self.editors
            .iter()
            .filter(|(p, _)| same_file(p, path))
            .find_map(|(_, panel)| panel.upgrade())
    }

    pub fn service_mut(&mut self) -> &mut LanguageService {
        &mut self.service
    }

    /// Ask the workbench to show a location in another file.
    pub fn open_location(&mut self, path: PathBuf, range: Range<usize>, cx: &mut Context<Self>) {
        cx.emit(HubEvent::Open { path, range });
    }

    /// One line for the status bar: each server's state, then the latest
    /// message.
    pub fn status_line(&self) -> String {
        let mut parts: Vec<String> = self
            .service
            .statuses()
            .into_iter()
            .map(|status| {
                let state = match &status.state {
                    StatusState::Starting => "starting".to_owned(),
                    StatusState::Ready => match &status.progress {
                        Some(progress) => truncate(progress, 48),
                        None => "ready".to_owned(),
                    },
                    StatusState::Restarting => "restarting".to_owned(),
                    StatusState::Failed(_) => "stopped (crashed)".to_owned(),
                    StatusState::Stopped => "stopped".to_owned(),
                };
                let restarts = if status.restarts > 0 {
                    format!(" (restarted {}×)", status.restarts)
                } else {
                    String::new()
                };
                format!("{}: {state}{restarts}", status.kind)
            })
            .collect();
        if let Some(message) = &self.message {
            parts.push(truncate(message, 96));
        }
        parts.join("  ·  ")
    }

    /// Stop every server, waiting briefly for each. For window close.
    pub fn stop_all(&mut self) {
        self.service.stop_all(Duration::from_millis(500));
    }
}

fn truncate(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("");
    if line.chars().count() <= max {
        line.to_owned()
    } else {
        let cut: String = line.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}
