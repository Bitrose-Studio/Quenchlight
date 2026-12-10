//! Common debug model and DAP client.
//!
//! - [`client`]: one Debug Adapter Protocol connection: requests, responses,
//!   events and the adapter's own requests.
//! - [`model`]: the DAP types the session reads.
//! - [`session`]: an adapter process with its connection, the start-up
//!   sequence, and the stepping and inspection requests.
//! - [`adapter`]: the adapters Quenchlight knows how to find and start.
//!
//! Adapters stay separate processes (ADR 0010).

pub mod adapter;
pub mod client;
pub mod model;
pub mod session;

pub use adapter::{AdapterKind, LocateError};
pub use client::{Connection, Incoming, PendingRequest, RequestError};
pub use model::{
    Breakpoint, Capabilities, Scope, Source, SourceBreakpoint, StackFrame, Stopped, Thread,
    Variable,
};
pub use session::{AdapterConfig, FileBreakpoints, Halt, LaunchConfig, Session, SessionError};
