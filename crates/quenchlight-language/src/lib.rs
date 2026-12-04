//! Language services for the UI: one interface over every language server.
//!
//! The UI talks to [`LanguageService`] only. It picks the server for each
//! file ([`ServerKind::for_path`](quenchlight_lsp::ServerKind::for_path)),
//! finds the workspace root ([`find_root`]), starts one session per server and
//! root, and converts everything to byte offsets in the editor's text.

mod edits;
mod roots;
mod service;

pub use edits::{Coalesced, coalesce};

/// Whether two paths name the same file (case-insensitively on Windows).
pub fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    service::file_key(a) == service::file_key(b)
}
pub use quenchlight_lsp::{CompletionEntry, FileDiagnostic, ServerKind, Severity};
pub use roots::find_root;
pub use service::{
    CompletionRequest, DefinitionRequest, LanguageService, ServerStatus, ServiceEvent, StatusState,
    Target,
};
