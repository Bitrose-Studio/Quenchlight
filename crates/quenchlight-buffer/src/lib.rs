//! Text buffer (rope) and undo/redo history.
//!
//! All positions are UTF-8 byte offsets unless a type says otherwise. Line
//! breaks are LF, CR and CRLF, matching the Language Server Protocol. The rope
//! implementation (`ropey` 2) is an internal detail; see ADR 0005.

mod buffer;
mod history;
mod point;

pub use buffer::{Buffer, Change, EditError, Merge};
pub use history::TransactionId;
pub use point::{Point, Utf16Point};
