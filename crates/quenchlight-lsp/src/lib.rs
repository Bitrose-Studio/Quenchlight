//! LSP transport, client and server session management.
//!
//! - [`transport`]: `Content-Length` framing.
//! - [`client`]: one JSON-RPC connection with request cancellation.
//! - [`document`]: the server's copy of an open file and position encodings.
//! - [`server`]: the supported servers, how to find and start them.
//! - [`tcp`]: a socket that connects in the background, for servers that
//!   listen on a port (Godot).
//! - [`session`]: one running server: documents, diagnostics, requests,
//!   crash detection and restart.

pub mod client;
pub mod document;
pub mod server;
pub mod session;
pub mod tcp;
pub mod transport;

pub use client::{Connection, Incoming, PendingRequest, RequestError};
pub use document::{Document, PositionEncoding};
pub use server::{GODOT_DEFAULT_PORT, LocateError, ServerKind, Transport};
pub use session::{
    CompletionEntry, FileDiagnostic, FileLocation, Session, SessionConfig, SessionEvent,
    SessionState, Severity,
};

pub use lsp_types;
