//! Editor model: cursors, selections, editing operations and view state.
//!
//! The model is independent of the UI framework. A view sends it commands
//! (typing, movement, undo) and reads back the text, the selections and the
//! list of buffer changes to forward to syntax highlighting and language
//! servers.

mod editor;
mod selection;

pub use editor::Editor;
pub use quenchlight_buffer::{Buffer, Change, Point, Utf16Point};
pub use selection::Selection;
