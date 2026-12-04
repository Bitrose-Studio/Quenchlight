//! All language servers of a window, behind one interface for the UI.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use quenchlight_lsp::lsp_types::{CompletionResponse, GotoDefinitionResponse};
use quenchlight_lsp::{
    CompletionEntry, FileDiagnostic, PendingRequest, ServerKind, Session, SessionConfig,
    SessionEvent, SessionState,
};

use quenchlight_process::{Health, RestartDecision};

use crate::roots::find_root;

/// A server for one workspace root.
type SessionKey = (ServerKind, PathBuf);

/// Something the UI should react to.
#[derive(Debug, Clone, PartialEq)]
pub enum ServiceEvent {
    /// Diagnostics for this file changed.
    Diagnostics(PathBuf),
    /// A server's state or progress changed.
    Status,
    /// A message for the user (a server could not start, crashed, or asked
    /// to show something).
    Message(String),
}

/// What the status bar shows for one server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerStatus {
    pub kind: ServerKind,
    pub root: PathBuf,
    pub state: StatusState,
    /// The latest work-done progress title, while work is in progress.
    pub progress: Option<String>,
    pub restarts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusState {
    Starting,
    Ready,
    Restarting,
    Failed(String),
    Stopped,
}

/// A place to go to, from go-to-definition.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub path: PathBuf,
    pub range: Range<usize>,
}

/// A completion request in flight.
#[derive(Debug)]
pub struct CompletionRequest {
    key: SessionKey,
    path: PathBuf,
    pending: PendingRequest<Option<CompletionResponse>>,
}

impl CompletionRequest {
    pub fn cancel(&self) {
        self.pending.cancel();
    }
}

/// A go-to-definition request in flight.
#[derive(Debug)]
pub struct DefinitionRequest {
    key: SessionKey,
    pending: PendingRequest<Option<GotoDefinitionResponse>>,
}

impl DefinitionRequest {
    pub fn cancel(&self) {
        self.pending.cancel();
    }
}

/// Starts the right server for each opened file, routes edits and requests
/// to it, and reports what changed. Nothing here blocks except stopping.
#[derive(Debug, Default)]
pub struct LanguageService {
    sessions: HashMap<SessionKey, SessionSlot>,
    /// Open files and the session that owns each.
    files: HashMap<PathBuf, SessionKey>,
    /// Server binaries found (or not) per workspace root.
    programs: HashMap<SessionKey, Result<PathBuf, String>>,
}

#[derive(Debug)]
struct SessionSlot {
    session: Session,
    progress: Option<String>,
}

impl LanguageService {
    pub fn new() -> Self {
        Self::default()
    }

    /// Start tracking a file. Returns whether a language server handles it.
    pub fn open(&mut self, path: &Path, text: &str) -> Result<bool, String> {
        let Some(kind) = ServerKind::for_path(path) else {
            return Ok(false);
        };
        let Some(root) = find_root(kind, path) else {
            return Ok(false);
        };
        let key = (kind, root.clone());
        if !self.sessions.contains_key(&key) {
            let program = self
                .programs
                .entry(key.clone())
                .or_insert_with(|| kind.locate_for(&root).map_err(|e| e.to_string()))
                .clone()?;
            let config = SessionConfig::new(kind, program, root);
            let session = Session::start(config).map_err(|e| format!("{kind}: {e}"))?;
            self.sessions.insert(
                key.clone(),
                SessionSlot {
                    session,
                    progress: None,
                },
            );
        }
        if let Some(slot) = self.sessions.get_mut(&key) {
            slot.session.open(path, text);
        }
        self.files.insert(file_key(path), key);
        Ok(true)
    }

    fn session(&self, path: &Path) -> Option<&Session> {
        let key = self.files.get(&file_key(path))?;
        self.sessions.get(key).map(|slot| &slot.session)
    }

    fn session_mut(&mut self, path: &Path) -> Option<&mut Session> {
        let key = self.files.get(&file_key(path))?;
        self.sessions.get_mut(key).map(|slot| &mut slot.session)
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.files.contains_key(&file_key(path))
    }

    /// Edits as byte ranges in the text the service last saw, sorted and not
    /// overlapping.
    pub fn change(&mut self, path: &Path, edits: &[(Range<usize>, String)]) {
        if let Some(session) = self.session_mut(path) {
            session.change(path, edits);
        }
    }

    pub fn save(&mut self, path: &Path) {
        if let Some(session) = self.session_mut(path) {
            session.save(path);
        }
    }

    pub fn close(&mut self, path: &Path) {
        if let Some(session) = self.session_mut(path) {
            session.close(path);
        }
        self.files.remove(&file_key(path));
    }

    pub fn diagnostics(&self, path: &Path) -> Vec<FileDiagnostic> {
        self.session(path)
            .map(|s| s.diagnostics(path).to_vec())
            .unwrap_or_default()
    }

    pub fn completion(&self, path: &Path, offset: usize) -> Option<CompletionRequest> {
        let key = self.files.get(&file_key(path))?.clone();
        let pending = self.session(path)?.completion(path, offset)?;
        Some(CompletionRequest {
            key,
            path: path.to_owned(),
            pending,
        })
    }

    /// The entries once the answer has arrived; `None` while waiting.
    pub fn poll_completion(
        &self,
        request: &CompletionRequest,
    ) -> Option<Result<Vec<CompletionEntry>, String>> {
        let result = request.pending.try_take()?;
        let Some(slot) = self.sessions.get(&request.key) else {
            return Some(Err("server gone".into()));
        };
        Some(
            result
                .map(|response| slot.session.completion_entries(&request.path, response))
                .map_err(|e| e.to_string()),
        )
    }

    pub fn definition(&self, path: &Path, offset: usize) -> Option<DefinitionRequest> {
        let key = self.files.get(&file_key(path))?.clone();
        let pending = self.session(path)?.definition(path, offset)?;
        Some(DefinitionRequest { key, pending })
    }

    /// The targets once the answer has arrived; `None` while waiting. A
    /// target in a file that is not open is resolved by reading the file.
    pub fn poll_definition(
        &self,
        request: &DefinitionRequest,
    ) -> Option<Result<Vec<Target>, String>> {
        let result = request.pending.try_take()?;
        let Some(slot) = self.sessions.get(&request.key) else {
            return Some(Err("server gone".into()));
        };
        let response = match result {
            Ok(response) => response,
            Err(error) => return Some(Err(error.to_string())),
        };
        let targets = Session::definition_locations(response)
            .into_iter()
            .filter_map(|location| {
                let text = if slot.session.has_document(&location.path) {
                    None
                } else {
                    Some(std::fs::read_to_string(&location.path).ok()?)
                };
                let range = slot.session.resolve_location(&location, text.as_deref())?;
                Some(Target {
                    path: location.path,
                    range,
                })
            })
            .collect();
        Some(Ok(targets))
    }

    /// Handle everything the servers sent. Call regularly; never blocks.
    pub fn poll(&mut self) -> Vec<ServiceEvent> {
        let mut out = Vec::new();
        for ((kind, _), slot) in &mut self.sessions {
            for event in slot.session.poll() {
                match event {
                    SessionEvent::Diagnostics { path } => out.push(ServiceEvent::Diagnostics(path)),
                    SessionEvent::Ready { .. } | SessionEvent::Restarted { .. } => {
                        out.push(ServiceEvent::Status)
                    }
                    SessionEvent::ProjectsLoaded => {
                        slot.progress = None;
                        out.push(ServiceEvent::Status);
                    }
                    SessionEvent::Progress {
                        title,
                        message,
                        done,
                    } => {
                        slot.progress = (!done).then(|| match message {
                            Some(message) if !message.is_empty() => format!("{title} {message}"),
                            _ => title,
                        });
                        out.push(ServiceEvent::Status);
                    }
                    SessionEvent::Crashed {
                        health, decision, ..
                    } => {
                        let next = match decision {
                            RestartDecision::After(delay) => {
                                format!("restarting in {} ms", delay.as_millis())
                            }
                            RestartDecision::GiveUp => {
                                "not restarting: it crashed too often".to_owned()
                            }
                        };
                        let exit = match health {
                            Health::Exited {
                                code: Some(code), ..
                            } => format!("exit code {code}"),
                            _ => "no exit code".to_owned(),
                        };
                        out.push(ServiceEvent::Message(format!(
                            "{kind} stopped unexpectedly ({exit}); {next}"
                        )));
                        out.push(ServiceEvent::Status);
                    }
                    SessionEvent::Message { text } => {
                        out.push(ServiceEvent::Message(format!("{kind}: {text}")))
                    }
                }
            }
        }
        out
    }

    pub fn statuses(&self) -> Vec<ServerStatus> {
        let mut list: Vec<ServerStatus> = self
            .sessions
            .iter()
            .map(|((kind, root), slot)| ServerStatus {
                kind: *kind,
                root: root.clone(),
                state: match slot.session.state() {
                    SessionState::Starting => StatusState::Starting,
                    SessionState::Running => StatusState::Ready,
                    SessionState::Restarting { .. } => StatusState::Restarting,
                    SessionState::Failed { reason } => StatusState::Failed(reason.clone()),
                    SessionState::Stopped => StatusState::Stopped,
                },
                progress: slot.progress.clone(),
                restarts: slot.session.restarts(),
            })
            .collect();
        list.sort_by(|a, b| (a.kind.name(), &a.root).cmp(&(b.kind.name(), &b.root)));
        list
    }

    /// Kill the server for a file, as a crash would. For testing recovery
    /// from the UI.
    pub fn kill_server_for(&mut self, path: &Path) {
        if let Some(session) = self.session_mut(path) {
            session.kill();
        }
    }

    /// Shut every server down, waiting at most `timeout` for each.
    pub fn stop_all(&mut self, timeout: Duration) {
        for slot in self.sessions.values_mut() {
            slot.session.stop(timeout);
        }
        self.sessions.clear();
        self.files.clear();
    }
}

/// Windows paths compare case-insensitively.
pub(crate) fn file_key(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    if cfg!(windows) {
        PathBuf::from(absolute.to_string_lossy().to_lowercase())
    } else {
        absolute
    }
}
