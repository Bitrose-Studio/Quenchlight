//! LSP base protocol: `Content-Length` framed JSON messages.
//!
//! The framing lives in `quenchlight-process`, because the debug adapter
//! client uses the same base protocol.

pub use quenchlight_process::framing::{read_message, write_message};
