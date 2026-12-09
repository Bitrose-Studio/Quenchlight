//! One running language server for one workspace root: start-up, documents,
//! diagnostics, requests, crash detection and restart.
//!
//! A session never blocks its caller. Call [`Session::poll`] regularly (the UI
//! does it on a timer); it handles the server's messages and returns what
//! changed.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, BufRead, BufReader, Read};
use std::net::SocketAddr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use lsp_types::{
    CompletionResponse, Diagnostic, DiagnosticSeverity, DocumentDiagnosticReport,
    DocumentDiagnosticReportResult, GotoDefinitionResponse, InitializeResult,
    PublishDiagnosticsParams, ServerCapabilities, Uri,
};
use quenchlight_process::{
    Health, LogBuffer, ManagedProcess, RestartDecision, RestartPolicy, RestartTracker,
};
use serde_json::{Value, json};

use crate::client::{Connection, Incoming, PendingRequest, RequestError, RequestHandler, codes};
use crate::document::{Document, PositionEncoding};
use crate::server::{ServerKind, Transport};
use crate::tcp;

/// Copy a server's stdout into its log line by line, and set `exited` when
/// the pipe closes (the process ended).
fn drain_to_log(stdout: impl Read + Send + 'static, log: Arc<LogBuffer>, exited: Arc<AtomicBool>) {
    let spawned = std::thread::Builder::new()
        .name("lsp-stdout".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut bytes = Vec::new();
            loop {
                bytes.clear();
                match reader.read_until(b'\n', &mut bytes) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => log.push(
                        String::from_utf8_lossy(&bytes)
                            .trim_end_matches(['\r', '\n'])
                            .to_owned(),
                    ),
                }
            }
            exited.store(true, Ordering::SeqCst);
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "quenchlight::lsp", "no stdout reader: {error}");
    }
}

/// What a session needs to start a server.
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub kind: ServerKind,
    pub program: PathBuf,
    /// The workspace root: the folder with `compile_commands.json`,
    /// `Cargo.toml` or the `.sln`.
    pub root: PathBuf,
    /// Where servers that write log files (Roslyn) put them.
    pub log_dir: PathBuf,
    pub restart: RestartPolicy,
    /// How long to wait for `initialize` before treating the start as failed.
    pub init_timeout: Duration,
    /// For a TCP server (Godot): connect to a server already listening on
    /// this port, such as the Godot editor the user has open, instead of
    /// starting one. `program` is then not run.
    pub attach_port: Option<u16>,
}

impl SessionConfig {
    pub fn new(kind: ServerKind, program: PathBuf, root: PathBuf) -> Self {
        let log_dir = std::env::temp_dir()
            .join("quenchlight")
            .join("logs")
            .join(kind.name());
        Self {
            kind,
            program,
            root,
            log_dir,
            restart: RestartPolicy::default(),
            init_timeout: Duration::from_secs(120),
            attach_port: None,
        }
    }
}

/// Where a session is in its life.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    /// The process runs; `initialize` has not been answered yet.
    Starting,
    Running,
    /// The server crashed and will be started again at `at`.
    Restarting {
        at: Instant,
    },
    /// The server is down and will not be restarted automatically.
    Failed {
        reason: String,
    },
    /// Shut down on request.
    Stopped,
}

/// Something that changed during [`Session::poll`].
#[derive(Debug, Clone, PartialEq)]
pub enum SessionEvent {
    /// The server answered `initialize`.
    Ready { startup: Duration },
    /// Diagnostics for a file changed.
    Diagnostics { path: PathBuf },
    /// Work-done progress from the server (indexing, loading projects).
    Progress {
        title: String,
        message: Option<String>,
        done: bool,
    },
    /// Roslyn finished loading the solution or projects.
    ProjectsLoaded,
    /// The server exited without being asked to.
    Crashed {
        health: Health,
        decision: RestartDecision,
        log_tail: String,
    },
    /// The server was started again after a crash; open documents are being
    /// sent to it again.
    Restarted { attempt: u32 },
    /// The server reported a message for the user (`window/showMessage`).
    Message { text: String },
}

/// A diagnostic converted to byte offsets in the document as it was when the
/// diagnostic arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiagnostic {
    pub range: Range<usize>,
    pub severity: Severity,
    pub message: String,
    pub source: Option<String>,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Information,
    Hint,
}

impl From<Option<DiagnosticSeverity>> for Severity {
    fn from(severity: Option<DiagnosticSeverity>) -> Self {
        match severity {
            Some(DiagnosticSeverity::WARNING) => Severity::Warning,
            Some(DiagnosticSeverity::INFORMATION) => Severity::Information,
            Some(DiagnosticSeverity::HINT) => Severity::Hint,
            // Missing severity: the protocol leaves it to the client; treat it
            // as an error so it is not overlooked.
            _ => Severity::Error,
        }
    }
}

/// A completion suggestion with its edit in byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionEntry {
    pub label: String,
    pub detail: Option<String>,
    pub kind: Option<lsp_types::CompletionItemKind>,
    /// The text to insert. Snippet placeholders are stripped.
    pub insert_text: String,
    /// The range the insert replaces, if the server gave one.
    pub replace: Option<Range<usize>>,
    pub sort_text: Option<String>,
    pub filter_text: Option<String>,
}

/// A place in a file, from go-to-definition. The range uses the session's
/// position encoding; [`Session::resolve_location`] converts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLocation {
    pub path: PathBuf,
    pub range: lsp_types::Range,
}

/// A running language server for one workspace.
pub struct Session {
    config: SessionConfig,
    state: SessionState,
    process: Option<ManagedProcess>,
    connection: Option<Connection>,
    incoming: Option<Receiver<Incoming>>,
    initialize: Option<PendingRequest<InitializeResult>>,
    started: Instant,
    capabilities: Option<ServerCapabilities>,
    encoding: PositionEncoding,
    /// Open documents by [`key`], with the path as the caller gave it.
    documents: HashMap<PathBuf, (PathBuf, Document)>,
    diagnostics: HashMap<PathBuf, Reported>,
    /// Documents whose pull diagnostics must be requested again.
    pull_dirty: HashSet<PathBuf>,
    pull_pending: HashMap<PathBuf, PendingRequest<DocumentDiagnosticReportResult>>,
    progress_titles: HashMap<String, String>,
    tracker: RestartTracker,
    restarts: u32,
    logs: Vec<Arc<LogBuffer>>,
    shutting_down: bool,
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("kind", &self.config.kind)
            .field("root", &self.config.root)
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl Session {
    /// Start the server and send `initialize`. Returns once the process runs;
    /// [`poll`](Self::poll) reports when it is ready.
    pub fn start(config: SessionConfig) -> io::Result<Self> {
        let tracker = RestartTracker::new(config.restart);
        let mut session = Self {
            config,
            state: SessionState::Starting,
            process: None,
            connection: None,
            incoming: None,
            initialize: None,
            started: Instant::now(),
            capabilities: None,
            encoding: PositionEncoding::Utf16,
            documents: HashMap::new(),
            diagnostics: HashMap::new(),
            pull_dirty: HashSet::new(),
            pull_pending: HashMap::new(),
            progress_titles: HashMap::new(),
            tracker,
            restarts: 0,
            logs: Vec::new(),
            shutting_down: false,
        };
        session.launch()?;
        Ok(session)
    }

    fn launch(&mut self) -> io::Result<()> {
        let kind = self.config.kind;
        if let Err(error) = std::fs::create_dir_all(&self.config.log_dir) {
            tracing::warn!(target: "quenchlight::lsp", "{kind}: no log directory: {error}");
        }
        let mut spec = kind.process_spec(
            &self.config.program,
            &self.config.root,
            &self.config.log_dir,
        );
        let (process, connection, incoming) = match kind.transport() {
            Transport::Stdio => {
                let mut process = ManagedProcess::spawn(kind.name(), &spec)?;
                let stdin = process
                    .take_stdin()
                    .ok_or_else(|| io::Error::other("server has no stdin"))?;
                let stdout = process
                    .take_stdout()
                    .ok_or_else(|| io::Error::other("server has no stdout"))?;
                let (connection, incoming) =
                    Connection::start(kind.name(), stdout, stdin, server_request_handler());
                (Some(process), connection, incoming)
            }
            Transport::Tcp => {
                let (process, port, exited) = match self.config.attach_port {
                    Some(port) => (None, port, Arc::new(AtomicBool::new(false))),
                    None => {
                        let port = tcp::free_port()?;
                        spec = spec.arg("--lsp-port").arg(port.to_string());
                        let mut process = ManagedProcess::spawn(kind.name(), &spec)?;
                        // The server talks over the socket; its stdout is a
                        // log, and must be read so the pipe never fills up.
                        let exited = Arc::new(AtomicBool::new(false));
                        if let Some(stdout) = process.take_stdout() {
                            drain_to_log(stdout, process.log(), exited.clone());
                        }
                        (Some(process), port, exited)
                    }
                };
                let address = SocketAddr::from(([127, 0, 0, 1], port));
                let (reader, writer) = tcp::connect(address, self.config.init_timeout, move || {
                    exited.load(Ordering::SeqCst)
                });
                let (connection, incoming) =
                    Connection::start(kind.name(), reader, writer, server_request_handler());
                (process, connection, incoming)
            }
        };
        if let Some(process) = &process {
            self.logs.push(process.log());
            if self.logs.len() > 4 {
                self.logs.remove(0);
            }
        }
        let root_uri = path_to_uri(&self.config.root);
        let root_name = self
            .config
            .root
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("workspace");
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "Quenchlight", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": root_uri.as_ref().map(|u| u.as_str()),
            "workspaceFolders": root_uri.as_ref().map(|u| json!([{ "uri": u.as_str(), "name": root_name }])),
            "initializationOptions": kind.initialization_options(),
            "capabilities": client_capabilities(),
        });
        self.initialize = Some(connection.request_raw("initialize", params));
        self.connection = Some(connection);
        self.incoming = Some(incoming);
        self.process = process;
        self.started = Instant::now();
        self.state = SessionState::Starting;
        self.capabilities = None;
        Ok(())
    }

    pub fn kind(&self) -> ServerKind {
        self.config.kind
    }

    pub fn root(&self) -> &Path {
        &self.config.root
    }

    pub fn state(&self) -> &SessionState {
        &self.state
    }

    pub fn is_ready(&self) -> bool {
        self.state == SessionState::Running
    }

    pub fn encoding(&self) -> PositionEncoding {
        self.encoding
    }

    pub fn capabilities(&self) -> Option<&ServerCapabilities> {
        self.capabilities.as_ref()
    }

    pub fn pid(&self) -> Option<u32> {
        self.process.as_ref().map(ManagedProcess::pid)
    }

    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// The server's stderr, newest process last.
    pub fn logs(&self) -> &[Arc<LogBuffer>] {
        &self.logs
    }

    /// Messages sent and received on the current connection.
    pub fn message_counts(&self) -> (i64, i64) {
        self.connection
            .as_ref()
            .map(Connection::stats)
            .unwrap_or_default()
    }

    // --- Documents --------------------------------------------------------

    pub fn has_document(&self, path: &Path) -> bool {
        self.documents.contains_key(&key(path))
    }

    /// Start tracking a file. Its text is sent once the server is ready.
    pub fn open(&mut self, path: &Path, text: &str) {
        let language_id = self.config.kind.language_id(path);
        let document = Document::new(language_id, text);
        if self.is_ready() {
            self.send_did_open(path, &document);
        }
        self.documents
            .insert(key(path), (path.to_owned(), document));
        self.pull_dirty.insert(key(path));
    }

    /// Apply edits (byte ranges in the document as last sent, sorted, not
    /// overlapping) and send them incrementally.
    pub fn change(&mut self, path: &Path, edits: &[(Range<usize>, String)]) {
        let encoding = self.encoding;
        let ready = self.is_ready();
        let Some((_, document)) = self.documents.get_mut(&key(path)) else {
            return;
        };
        let events = document.apply(edits, encoding);
        let version = document.version;
        // Keep stored diagnostics on the text they describe until the server
        // reports again (last edit first, so earlier ranges stay valid).
        if let Some(reported) = self.diagnostics.get_mut(&key(path)) {
            for (range, text) in edits.iter().rev() {
                reported.shift(range.clone(), text.len());
            }
        }
        if ready && let Some(connection) = &self.connection {
            let full_sync = matches!(
                sync_kind(self.capabilities.as_ref()),
                lsp_types::TextDocumentSyncKind::FULL
            );
            let changes = if full_sync {
                vec![json!({ "text": document.text() })]
            } else {
                events
                    .iter()
                    .map(|e| serde_json::to_value(e).unwrap_or(Value::Null))
                    .collect()
            };
            connection.notify_raw(
                "textDocument/didChange",
                json!({
                    "textDocument": { "uri": uri_string(path), "version": version },
                    "contentChanges": changes,
                }),
            );
        }
        self.pull_dirty.insert(key(path));
    }

    /// Replace the whole text of a document (for example after a reload).
    pub fn replace(&mut self, path: &Path, text: &str) {
        let Some((_, document)) = self.documents.get(&key(path)) else {
            return;
        };
        let length = document.len();
        self.change(path, &[(0..length, text.to_owned())]);
    }

    pub fn save(&mut self, path: &Path) {
        if let (true, Some(connection)) = (self.is_ready(), &self.connection) {
            connection.notify_raw(
                "textDocument/didSave",
                json!({ "textDocument": { "uri": uri_string(path) } }),
            );
        }
    }

    pub fn close(&mut self, path: &Path) {
        if self.documents.remove(&key(path)).is_none() {
            return;
        }
        self.diagnostics.remove(&key(path));
        self.pull_dirty.remove(&key(path));
        if let Some(pending) = self.pull_pending.remove(&key(path)) {
            pending.cancel();
        }
        if let (true, Some(connection)) = (self.is_ready(), &self.connection) {
            connection.notify_raw(
                "textDocument/didClose",
                json!({ "textDocument": { "uri": uri_string(path) } }),
            );
        }
    }

    pub fn document_text(&self, path: &Path) -> Option<String> {
        self.documents.get(&key(path)).map(|(_, d)| d.text())
    }

    pub fn diagnostics(&self, path: &Path) -> &[FileDiagnostic] {
        self.diagnostics
            .get(&key(path))
            .map(|reported| reported.all.as_slice())
            .unwrap_or_default()
    }

    /// Every file that has diagnostics.
    pub fn diagnostic_paths(&self) -> impl Iterator<Item = &Path> {
        self.diagnostics.keys().map(PathBuf::as_path)
    }

    // --- Requests ---------------------------------------------------------

    /// Ask for completions at a byte offset. `None` if the server is not ready
    /// or the file is not open.
    pub fn completion(
        &self,
        path: &Path,
        offset: usize,
    ) -> Option<PendingRequest<Option<CompletionResponse>>> {
        let params = self.position_params(path, offset)?;
        Some(
            self.connection
                .as_ref()?
                .request_raw("textDocument/completion", params),
        )
    }

    /// Ask where the symbol at a byte offset is defined.
    pub fn definition(
        &self,
        path: &Path,
        offset: usize,
    ) -> Option<PendingRequest<Option<GotoDefinitionResponse>>> {
        let params = self.position_params(path, offset)?;
        Some(
            self.connection
                .as_ref()?
                .request_raw("textDocument/definition", params),
        )
    }

    fn position_params(&self, path: &Path, offset: usize) -> Option<Value> {
        if !self.is_ready() {
            return None;
        }
        let (_, document) = self.documents.get(&key(path))?;
        let position = document.position(offset, self.encoding);
        Some(json!({
            "textDocument": { "uri": uri_string(path) },
            "position": position,
        }))
    }

    /// Convert a completion answer to byte offsets in the open document.
    pub fn completion_entries(
        &self,
        path: &Path,
        response: Option<CompletionResponse>,
    ) -> Vec<CompletionEntry> {
        let items = match response {
            Some(CompletionResponse::Array(items)) => items,
            Some(CompletionResponse::List(list)) => list.items,
            None => Vec::new(),
        };
        let document = self.documents.get(&key(path)).map(|(_, d)| d);
        items
            .into_iter()
            .map(|item| {
                let (text, replace) = match &item.text_edit {
                    Some(lsp_types::CompletionTextEdit::Edit(edit)) => {
                        (edit.new_text.clone(), Some(edit.range))
                    }
                    Some(lsp_types::CompletionTextEdit::InsertAndReplace(edit)) => {
                        (edit.new_text.clone(), Some(edit.replace))
                    }
                    None => (
                        item.insert_text
                            .clone()
                            .unwrap_or_else(|| item.label.clone()),
                        None,
                    ),
                };
                let snippet = item.insert_text_format == Some(lsp_types::InsertTextFormat::SNIPPET);
                CompletionEntry {
                    label: item.label.trim().to_owned(),
                    detail: item.detail.clone(),
                    kind: item.kind,
                    insert_text: if snippet { strip_snippet(&text) } else { text },
                    replace: replace
                        .zip(document)
                        .map(|(range, doc)| doc.offset_range(range, self.encoding)),
                    sort_text: item.sort_text.clone(),
                    filter_text: item.filter_text.clone(),
                }
            })
            .collect()
    }

    /// Flatten a definition answer.
    pub fn definition_locations(response: Option<GotoDefinitionResponse>) -> Vec<FileLocation> {
        let locations: Vec<(Uri, lsp_types::Range)> = match response {
            None => Vec::new(),
            Some(GotoDefinitionResponse::Scalar(location)) => vec![(location.uri, location.range)],
            Some(GotoDefinitionResponse::Array(locations)) => {
                locations.into_iter().map(|l| (l.uri, l.range)).collect()
            }
            Some(GotoDefinitionResponse::Link(links)) => links
                .into_iter()
                .map(|l| (l.target_uri, l.target_selection_range))
                .collect(),
        };
        locations
            .into_iter()
            .filter_map(|(uri, range)| {
                Some(FileLocation {
                    path: uri_to_path(&uri)?,
                    range,
                })
            })
            .collect()
    }

    /// The byte range of a location: in the open document if there is one,
    /// otherwise in `text` (the file as read from disk).
    pub fn resolve_location(
        &self,
        location: &FileLocation,
        text: Option<&str>,
    ) -> Option<Range<usize>> {
        if let Some((_, document)) = self.documents.get(&key(&location.path)) {
            return Some(document.offset_range(location.range, self.encoding));
        }
        let document = Document::new("", text?);
        Some(document.offset_range(location.range, self.encoding))
    }

    // --- Lifecycle --------------------------------------------------------

    /// Handle everything the server sent since the last call. Never blocks.
    pub fn poll(&mut self) -> Vec<SessionEvent> {
        let mut events = Vec::new();

        if let SessionState::Restarting { at } = self.state {
            if Instant::now() >= at {
                self.restarts += 1;
                match self.launch() {
                    Ok(()) => events.push(SessionEvent::Restarted {
                        attempt: self.restarts,
                    }),
                    Err(error) => {
                        self.state = SessionState::Failed {
                            reason: error.to_string(),
                        };
                    }
                }
            }
            return events;
        }
        if matches!(
            self.state,
            SessionState::Failed { .. } | SessionState::Stopped
        ) {
            return events;
        }

        self.poll_initialize(&mut events);

        let mut closed = false;
        while let Some(incoming) = &self.incoming {
            let message = incoming.try_recv();
            match message {
                Ok(Incoming::Closed) | Err(TryRecvError::Disconnected) => {
                    closed = true;
                    break;
                }
                Ok(Incoming::Notification { method, params }) => {
                    self.on_notification(&method, params, &mut events)
                }
                Ok(Incoming::Request { method, params }) => self.on_request(&method, &params),
                Err(TryRecvError::Empty) => break,
            }
        }

        if self.is_ready() {
            self.poll_pull_diagnostics(&mut events);
        }

        if closed && !self.shutting_down {
            self.on_crash(&mut events);
        }
        events
    }

    fn poll_initialize(&mut self, events: &mut Vec<SessionEvent>) {
        let Some(pending) = &self.initialize else {
            return;
        };
        let result = match pending.try_take() {
            Some(result) => result,
            None if pending.elapsed() > self.config.init_timeout => Err(RequestError::Timeout),
            None => return,
        };
        self.initialize = None;
        match result {
            Ok(result) => {
                self.encoding =
                    PositionEncoding::from_kind(result.capabilities.position_encoding.as_ref());
                self.capabilities = Some(result.capabilities);
                self.state = SessionState::Running;
                let startup = self.started.elapsed();
                tracing::info!(
                    target: "quenchlight::perf",
                    "{}: initialized in {:.0} ms ({:?} positions)",
                    self.config.kind,
                    startup.as_secs_f64() * 1000.0,
                    self.encoding
                );
                if let Some(connection) = &self.connection {
                    connection.notify_raw("initialized", json!({}));
                }
                self.open_projects();
                for (path, document) in self.documents.values() {
                    self.send_did_open(path, document);
                }
                self.pull_dirty.extend(self.documents.keys().cloned());
                events.push(SessionEvent::Ready { startup });
            }
            Err(error) => {
                let reason = format!("initialize failed: {error}");
                tracing::warn!(target: "quenchlight::lsp", "{}: {reason}", self.config.kind);
                if let Some(process) = &mut self.process {
                    process.kill();
                }
                // A failed start counts as a crash: retry within the policy.
                self.on_crash(events);
            }
        }
    }

    /// Roslyn does not discover projects by itself: tell it which solution or
    /// projects to load.
    fn open_projects(&self) {
        if self.config.kind != ServerKind::Roslyn {
            return;
        }
        let Some(connection) = &self.connection else {
            return;
        };
        let entries: Vec<PathBuf> = std::fs::read_dir(&self.config.root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        let with_extension = |ext: &str| -> Vec<PathBuf> {
            let mut found: Vec<PathBuf> = entries
                .iter()
                .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
                .cloned()
                .collect();
            found.sort();
            found
        };
        let solutions = [with_extension("sln"), with_extension("slnx")].concat();
        if let Some(solution) = solutions.first() {
            connection.notify_raw("solution/open", json!({ "solution": uri_string(solution) }));
        } else {
            let projects: Vec<String> = with_extension("csproj")
                .iter()
                .map(|p| uri_string(p))
                .collect();
            connection.notify_raw("project/open", json!({ "projects": projects }));
        }
    }

    fn send_did_open(&self, path: &Path, document: &Document) {
        if let Some(connection) = &self.connection {
            connection.notify_raw(
                "textDocument/didOpen",
                json!({
                    "textDocument": {
                        "uri": uri_string(path),
                        "languageId": document.language_id,
                        "version": document.version,
                        "text": document.text(),
                    }
                }),
            );
        }
    }

    fn on_notification(&mut self, method: &str, params: Value, events: &mut Vec<SessionEvent>) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Ok(params) = serde_json::from_value::<PublishDiagnosticsParams>(params) else {
                    return;
                };
                if let Some(path) = uri_to_path(&params.uri) {
                    self.store_diagnostics(&path, params.diagnostics, Channel::Push);
                    // Report an open document under the path the caller
                    // opened it with, as pull diagnostics do: the server's
                    // spelling can differ (`..` resolved, drive-letter case).
                    let path = self
                        .documents
                        .get(&key(&path))
                        .map(|(original, _)| original.clone())
                        .unwrap_or(path);
                    events.push(SessionEvent::Diagnostics { path });
                }
            }
            "$/progress" => {
                let token = params
                    .get("token")
                    .map(|t| t.to_string())
                    .unwrap_or_default();
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
                let text = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
                if kind == "begin" {
                    self.progress_titles
                        .insert(token.clone(), text("title").unwrap_or_default());
                }
                let title = self
                    .progress_titles
                    .get(&token)
                    .cloned()
                    .unwrap_or_default();
                let done = kind == "end";
                if done {
                    self.progress_titles.remove(&token);
                }
                events.push(SessionEvent::Progress {
                    title,
                    message: text("message"),
                    done,
                });
            }
            "window/logMessage" => {
                if let Some(text) = params.get("message").and_then(Value::as_str)
                    && let Some(log) = self.logs.last()
                {
                    log.push(text);
                }
            }
            "window/showMessage" => {
                if let Some(text) = params.get("message").and_then(Value::as_str) {
                    events.push(SessionEvent::Message {
                        text: text.to_owned(),
                    });
                }
            }
            "workspace/projectInitializationComplete" => {
                // Roslyn: projects are loaded, so earlier diagnostics (computed
                // without project context) are stale.
                self.pull_dirty.extend(self.documents.keys().cloned());
                events.push(SessionEvent::ProjectsLoaded);
            }
            _ => {}
        }
    }

    fn on_request(&mut self, method: &str, _params: &Value) {
        if method == "workspace/diagnostic/refresh" {
            self.pull_dirty.extend(self.documents.keys().cloned());
        }
    }

    /// Store one channel's diagnostics for a file. A server may use both:
    /// rust-analyzer pulls its own analysis and pushes `cargo check` results,
    /// so a pull must not erase what was pushed, nor the other way round.
    fn store_diagnostics(&mut self, path: &Path, diagnostics: Vec<Diagnostic>, channel: Channel) {
        let Some((_, document)) = self.documents.get(&key(path)) else {
            // Not open in the editor: keep only the count-relevant data, using
            // line/character as given. The UI resolves these when it opens
            // the file. For POC 3, diagnostics of closed files are dropped.
            return;
        };
        let converted = diagnostics
            .into_iter()
            .map(|d| FileDiagnostic {
                range: document.offset_range(d.range, self.encoding),
                severity: d.severity.into(),
                message: d.message,
                source: d.source,
                code: d.code.map(|code| match code {
                    lsp_types::NumberOrString::Number(n) => n.to_string(),
                    lsp_types::NumberOrString::String(s) => s,
                }),
            })
            .collect();
        self.diagnostics
            .entry(key(path))
            .or_default()
            .set(channel, converted);
    }

    /// Servers that offer pull diagnostics (Roslyn) answer
    /// `textDocument/diagnostic` instead of publishing. Re-request for each
    /// changed document, cancelling an answer that is now out of date.
    fn poll_pull_diagnostics(&mut self, events: &mut Vec<SessionEvent>) {
        let pull = self
            .capabilities
            .as_ref()
            .is_some_and(|c| c.diagnostic_provider.is_some());
        if !pull {
            self.pull_dirty.clear();
            return;
        }

        let finished: Vec<(PathBuf, Result<_, RequestError>)> = self
            .pull_pending
            .iter()
            .filter_map(|(path, pending)| pending.try_take().map(|r| (path.clone(), r)))
            .collect();
        for (path, result) in finished {
            self.pull_pending.remove(&path);
            match result {
                Ok(DocumentDiagnosticReportResult::Report(DocumentDiagnosticReport::Full(
                    report,
                ))) => {
                    let Some((original, _)) = self.documents.get(&path) else {
                        continue;
                    };
                    let original = original.clone();
                    self.store_diagnostics(
                        &original,
                        report.full_document_diagnostic_report.items,
                        Channel::Pull,
                    );
                    events.push(SessionEvent::Diagnostics { path: original });
                }
                // "Unchanged" reports, and answers made stale by a later edit.
                Ok(_) | Err(RequestError::Cancelled) => {}
                Err(RequestError::Server { code, .. }) if code == codes::CONTENT_MODIFIED => {}
                Err(error) => {
                    tracing::debug!(target: "quenchlight::lsp", "pull diagnostics failed: {error}");
                }
            }
        }

        let dirty: Vec<PathBuf> = self.pull_dirty.drain().collect();
        for path in dirty {
            let Some((original, _)) = self.documents.get(&path) else {
                continue;
            };
            let uri = uri_string(original);
            if let Some(stale) = self.pull_pending.remove(&path) {
                stale.cancel();
            }
            if let Some(connection) = &self.connection {
                let pending = connection.request_raw(
                    "textDocument/diagnostic",
                    json!({ "textDocument": { "uri": uri } }),
                );
                self.pull_pending.insert(path, pending);
            }
        }
    }

    fn on_crash(&mut self, events: &mut Vec<SessionEvent>) {
        let health = match &mut self.process {
            Some(process) => process
                .wait_timeout(Duration::from_secs(2))
                .unwrap_or_else(|| process.kill()),
            None => Health::Exited {
                code: None,
                success: false,
            },
        };
        let log_tail = self.logs.last().map(|log| log.tail(20)).unwrap_or_default();
        let decision = self.tracker.crashed(Instant::now());
        tracing::warn!(
            target: "quenchlight::lsp",
            "{}: server exited ({health:?}); {decision:?}",
            self.config.kind
        );
        self.drop_connection();
        self.diagnostics.clear();
        for (path, _) in self.documents.values() {
            events.push(SessionEvent::Diagnostics { path: path.clone() });
        }
        self.state = match decision {
            RestartDecision::After(delay) => SessionState::Restarting {
                at: Instant::now() + delay,
            },
            RestartDecision::GiveUp => SessionState::Failed {
                reason: format!(
                    "{} crashed {} times in {} s; restart it manually",
                    self.config.kind,
                    self.config.restart.max_restarts + 1,
                    self.config.restart.window.as_secs()
                ),
            },
        };
        events.push(SessionEvent::Crashed {
            health,
            decision,
            log_tail,
        });
    }

    fn drop_connection(&mut self) {
        if let Some(connection) = self.connection.take() {
            connection.close();
        }
        self.incoming = None;
        self.initialize = None;
        self.pull_pending.clear();
        self.pull_dirty.clear();
        self.progress_titles.clear();
        self.process = None;
    }

    /// Kill the server process without shutting it down, as a crash would.
    /// For testing recovery.
    pub fn kill(&mut self) {
        if let Some(process) = &mut self.process {
            process.kill();
        }
    }

    /// Shut down and start again, forgetting earlier crashes. Open documents
    /// are sent to the new server.
    pub fn restart(&mut self) -> io::Result<()> {
        self.stop(Duration::from_secs(2));
        self.tracker.reset();
        self.shutting_down = false;
        self.restarts += 1;
        self.launch()
    }

    /// `shutdown` then `exit`; kill the process if it does not stop within
    /// `timeout`.
    pub fn stop(&mut self, timeout: Duration) {
        self.shutting_down = true;
        if let Some(connection) = &self.connection
            && self.state == SessionState::Running
        {
            let reply = connection.request_raw::<Value>("shutdown", Value::Null);
            let _ = reply.wait(timeout);
            connection.notify_raw("exit", Value::Null);
        }
        if let Some(connection) = &self.connection {
            connection.close();
        }
        if let Some(process) = &mut self.process
            && process.wait_timeout(timeout).is_none()
        {
            process.kill();
        }
        self.drop_connection();
        self.diagnostics.clear();
        self.state = SessionState::Stopped;
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !matches!(self.state, SessionState::Stopped) {
            self.stop(Duration::from_millis(500));
        }
    }
}

/// Answers for the requests servers send to clients.
fn server_request_handler() -> RequestHandler {
    Box::new(|method, params| match method {
        // One `null` per item: use the server's defaults.
        "workspace/configuration" => {
            let count = params
                .get("items")
                .and_then(Value::as_array)
                .map_or(0, Vec::len);
            Ok(Value::Array(vec![Value::Null; count]))
        }
        "window/workDoneProgress/create"
        | "client/registerCapability"
        | "client/unregisterCapability"
        | "workspace/diagnostic/refresh"
        | "workspace/semanticTokens/refresh"
        | "workspace/inlayHint/refresh"
        | "workspace/codeLens/refresh"
        | "window/showMessageRequest" => Ok(Value::Null),
        "workspace/workspaceFolders" => Ok(Value::Null),
        "workspace/applyEdit" => {
            Ok(json!({ "applied": false, "failureReason": "not supported yet" }))
        }
        _ => Err((codes::METHOD_NOT_FOUND, format!("unsupported: {method}"))),
    })
}

fn client_capabilities() -> Value {
    json!({
        "general": { "positionEncodings": ["utf-8", "utf-16"] },
        "window": { "workDoneProgress": true, "showMessage": {} },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "diagnostics": { "refreshSupport": true },
        },
        "textDocument": {
            "synchronization": { "didSave": true, "willSave": false, "dynamicRegistration": false },
            "publishDiagnostics": { "relatedInformation": false, "versionSupport": true },
            "diagnostic": { "dynamicRegistration": false, "relatedDocumentSupport": false },
            "completion": {
                "completionItem": {
                    "snippetSupport": false,
                    "insertReplaceSupport": true,
                    "labelDetailsSupport": true,
                    "documentationFormat": ["plaintext", "markdown"],
                },
                "contextSupport": true,
            },
            "definition": { "linkSupport": true },
        },
    })
}

fn sync_kind(capabilities: Option<&ServerCapabilities>) -> lsp_types::TextDocumentSyncKind {
    match capabilities.and_then(|c| c.text_document_sync.as_ref()) {
        Some(lsp_types::TextDocumentSyncCapability::Kind(kind)) => *kind,
        Some(lsp_types::TextDocumentSyncCapability::Options(options)) => options
            .change
            .unwrap_or(lsp_types::TextDocumentSyncKind::FULL),
        None => lsp_types::TextDocumentSyncKind::FULL,
    }
}

/// Remove snippet syntax (`$1`, `${2:name}`, `$0`) and keep placeholder text.
fn strip_snippet(snippet: &str) -> String {
    let mut out = String::with_capacity(snippet.len());
    let mut chars = snippet.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '$' if chars.peek().is_some_and(|c| c.is_ascii_digit()) => {
                while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                    chars.next();
                }
            }
            '$' if chars.peek() == Some(&'{') => {
                chars.next();
                while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
                    chars.next();
                }
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                let mut depth = 1;
                let mut inner = String::new();
                for c in chars.by_ref() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    inner.push(c);
                }
                out.push_str(&strip_snippet(&inner));
            }
            _ => out.push(c),
        }
    }
    out
}

/// The map key for a path. Windows paths compare case-insensitively.
fn key(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    if cfg!(windows) {
        PathBuf::from(absolute.to_string_lossy().to_lowercase())
    } else {
        absolute
    }
}

pub fn path_to_uri(path: &Path) -> Option<Uri> {
    let absolute = std::path::absolute(path).ok()?;
    let url = url::Url::from_file_path(absolute).ok()?;
    url.as_str().parse().ok()
}

fn uri_string(path: &Path) -> String {
    path_to_uri(path)
        .map(|u| u.as_str().to_owned())
        .unwrap_or_default()
}

pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let url = url::Url::parse(uri.as_str()).ok()?;
    if let Ok(path) = url.to_file_path() {
        return Some(path);
    }
    // Godot encodes the drive colon: `file:///E%3A/p/a.gd`. The URI is valid,
    // but `to_file_path` expects `E:`.
    let text = uri.as_str();
    let rest = text.strip_prefix("file:///")?;
    let drive = rest.get(..1)?;
    let encoded = rest.get(1..4)?;
    if drive.chars().all(|c| c.is_ascii_alphabetic()) && encoded.eq_ignore_ascii_case("%3A") {
        let fixed = format!("file:///{drive}:{}", &rest[4..]);
        return url::Url::parse(&fixed).ok()?.to_file_path().ok();
    }
    None
}

/// How a server delivered diagnostics.
#[derive(Debug, Clone, Copy)]
enum Channel {
    /// `textDocument/publishDiagnostics`.
    Push,
    /// An answer to `textDocument/diagnostic`.
    Pull,
}

/// A file's diagnostics, per channel, and both together.
#[derive(Debug, Default)]
struct Reported {
    push: Vec<FileDiagnostic>,
    pull: Vec<FileDiagnostic>,
    all: Vec<FileDiagnostic>,
}

impl Reported {
    /// Replace one channel's diagnostics, keeping the other's.
    fn set(&mut self, channel: Channel, diagnostics: Vec<FileDiagnostic>) {
        match channel {
            Channel::Push => self.push = diagnostics,
            Channel::Pull => self.pull = diagnostics,
        }
        self.all = self.push.iter().chain(&self.pull).cloned().collect();
    }

    /// Move ranges for an edit that replaced `old` with `new_len` bytes. A
    /// range end inside the edit moves to the end of the new text.
    fn shift(&mut self, old: Range<usize>, new_len: usize) {
        let new_end = old.start + new_len;
        let map = |offset: usize| {
            if offset <= old.start {
                offset
            } else if offset >= old.end {
                offset - old.end + new_end
            } else {
                new_end
            }
        };
        for diagnostic in self
            .push
            .iter_mut()
            .chain(&mut self.pull)
            .chain(&mut self.all)
        {
            let start = map(diagnostic.range.start);
            diagnostic.range = start..map(diagnostic.range.end).max(start);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippets_become_plain_text() {
        assert_eq!(strip_snippet("push(${1:value})$0"), "push(value)");
        assert_eq!(strip_snippet("foo($1, $2)"), "foo(, )");
        assert_eq!(strip_snippet("a\\$b"), "a$b");
        assert_eq!(strip_snippet("${1:Vec<${2:T}>}"), "Vec<T>");
    }

    #[test]
    fn an_empty_pull_keeps_pushed_diagnostics() {
        let diagnostic = |message: &str| FileDiagnostic {
            range: 0..1,
            severity: Severity::Error,
            message: message.to_owned(),
            source: None,
            code: None,
        };
        let mut reported = Reported::default();
        reported.set(Channel::Push, vec![diagnostic("cargo check")]);
        reported.set(Channel::Pull, Vec::new());
        assert_eq!(reported.all.len(), 1);
        reported.set(Channel::Pull, vec![diagnostic("native")]);
        assert_eq!(reported.all.len(), 2);
        reported.set(Channel::Push, Vec::new());
        assert_eq!(reported.all[0].message, "native");
    }

    #[test]
    fn stored_diagnostics_follow_edits() {
        let mut reported = Reported::default();
        let at = |range: Range<usize>| FileDiagnostic {
            range,
            severity: Severity::Error,
            message: String::new(),
            source: None,
            code: None,
        };
        reported.set(Channel::Push, vec![at(10..14), at(2..3)]);
        // Insert 5 bytes at 4: the first moves, the second stays.
        reported.shift(4..4, 5);
        let ranges: Vec<_> = reported.all.iter().map(|d| d.range.clone()).collect();
        assert_eq!(ranges, vec![15..19, 2..3]);
        // Delete 12..17, which cuts into the first.
        reported.shift(12..17, 0);
        assert_eq!(reported.push[0].range, 12..14);
    }

    #[test]
    fn uri_round_trip() {
        let path = std::env::temp_dir().join("dir with space").join("a#b.rs");
        let uri = path_to_uri(&path).expect("uri");
        assert!(uri.as_str().starts_with("file:///"));
        assert_eq!(key(&uri_to_path(&uri).expect("path")), key(&path));
    }

    #[cfg(windows)]
    #[test]
    fn encoded_drive_colon() {
        // As Godot writes it.
        let uri: Uri = "file:///E%3A/Dev/game/scripts/a%20b.gd"
            .parse()
            .expect("uri");
        assert_eq!(
            uri_to_path(&uri),
            Some(PathBuf::from(r"E:\Dev\game\scripts\a b.gd"))
        );
    }
}
