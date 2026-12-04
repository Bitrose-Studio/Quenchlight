//! The language server's view of an open file, and position conversion.

use std::ops::Range;

use lsp_types::{Position, TextDocumentContentChangeEvent};
use quenchlight_buffer::{Buffer, Merge, Utf16Point};

/// How a server counts characters within a line, as negotiated at
/// initialisation. UTF-16 is the protocol default; clangd and rust-analyzer
/// also offer UTF-8, which needs no conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionEncoding {
    Utf8,
    Utf16,
}

impl PositionEncoding {
    pub fn from_kind(kind: Option<&lsp_types::PositionEncodingKind>) -> Self {
        match kind.map(|kind| kind.as_str()) {
            Some("utf-8") => PositionEncoding::Utf8,
            _ => PositionEncoding::Utf16,
        }
    }
}

/// A copy of a document's text as the server last saw it.
///
/// The session keeps this mirror so that it can convert the editor's byte
/// offsets into the server's positions against exactly the text the server
/// has, and reopen every document after a server restart.
#[derive(Debug)]
pub struct Document {
    pub language_id: String,
    pub version: i32,
    text: Buffer,
}

impl Document {
    pub fn new(language_id: impl Into<String>, text: &str) -> Self {
        Self {
            language_id: language_id.into(),
            version: 1,
            text: Buffer::from_text(text),
        }
    }

    pub fn text(&self) -> String {
        self.text.text()
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn position(&self, offset: usize, encoding: PositionEncoding) -> Position {
        let offset = offset.min(self.text.len());
        match encoding {
            PositionEncoding::Utf8 => {
                let point = self.text.offset_to_point(offset);
                Position::new(point.row as u32, point.column as u32)
            }
            PositionEncoding::Utf16 => {
                let point = self.text.offset_to_utf16(offset);
                Position::new(point.line as u32, point.character as u32)
            }
        }
    }

    pub fn offset(&self, position: Position, encoding: PositionEncoding) -> usize {
        let row = (position.line as usize).min(self.text.line_count().saturating_sub(1));
        if position.line as usize > row {
            return self.text.len();
        }
        match encoding {
            PositionEncoding::Utf8 => self.text.point_to_offset(quenchlight_buffer::Point::new(
                row,
                position.character as usize,
            )),
            PositionEncoding::Utf16 => self
                .text
                .utf16_to_offset(Utf16Point::new(row, position.character as usize)),
        }
    }

    pub fn range(&self, range: Range<usize>, encoding: PositionEncoding) -> lsp_types::Range {
        lsp_types::Range::new(
            self.position(range.start, encoding),
            self.position(range.end, encoding),
        )
    }

    pub fn offset_range(
        &self,
        range: lsp_types::Range,
        encoding: PositionEncoding,
    ) -> Range<usize> {
        let start = self.offset(range.start, encoding);
        let end = self.offset(range.end, encoding).max(start);
        start..end
    }

    /// Apply edits (in the document's current coordinates, sorted, not
    /// overlapping) and return the matching incremental change events.
    ///
    /// Edits are applied from last to first, so each event's range is valid in
    /// the text the server has when it reaches that event.
    pub fn apply(
        &mut self,
        edits: &[(Range<usize>, String)],
        encoding: PositionEncoding,
    ) -> Vec<TextDocumentContentChangeEvent> {
        let mut events = Vec::with_capacity(edits.len());
        for (range, text) in edits.iter().rev() {
            let start = self
                .text
                .floor_char_boundary(range.start.min(self.text.len()));
            let end = self
                .text
                .floor_char_boundary(range.end.min(self.text.len()))
                .max(start);
            events.push(TextDocumentContentChangeEvent {
                range: Some(self.range(start..end, encoding)),
                range_length: None,
                text: text.clone(),
            });
            if let Err(error) = self.text.edit([(start..end, text.as_str())], Merge::No) {
                tracing::error!(target: "quenchlight::lsp", "document mirror edit failed: {error}");
            }
        }
        self.version += 1;
        events
    }

    /// Replace the whole text.
    pub fn replace(&mut self, text: &str) {
        self.text = Buffer::from_text(text);
        self.version += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_in_both_encodings() {
        // "é" is 2 UTF-8 bytes and 1 UTF-16 unit; "𝄞" is 4 bytes and 2 units.
        let doc = Document::new("rust", "aé𝄞b\r\nx");
        let b = "aé𝄞".len();
        assert_eq!(doc.position(b, PositionEncoding::Utf8), Position::new(0, 7));
        assert_eq!(
            doc.position(b, PositionEncoding::Utf16),
            Position::new(0, 4)
        );
        assert_eq!(doc.offset(Position::new(0, 4), PositionEncoding::Utf16), b);
        assert_eq!(doc.offset(Position::new(0, 7), PositionEncoding::Utf8), b);
        // Past the end of a line clamps to the line end; past the last line to
        // the end of the text.
        assert_eq!(
            doc.offset(Position::new(0, 99), PositionEncoding::Utf16),
            b + 1
        );
        assert_eq!(
            doc.offset(Position::new(1, 0), PositionEncoding::Utf8),
            b + 3
        );
        assert_eq!(
            doc.offset(Position::new(9, 0), PositionEncoding::Utf8),
            doc.len()
        );
    }

    #[test]
    fn incremental_changes_replay_to_the_same_text() {
        let mut doc = Document::new("cpp", "int a;\nint b;\n");
        let events = doc.apply(
            &[(0..3, "long".to_owned()), (11..12, "c".to_owned())],
            PositionEncoding::Utf16,
        );
        assert_eq!(doc.text(), "long a;\nint c;\n");
        assert_eq!(doc.version, 2);
        // The later edit comes first.
        assert_eq!(
            events[0].range,
            Some(lsp_types::Range::new(
                Position::new(1, 4),
                Position::new(1, 5)
            ))
        );
        assert_eq!(
            events[1].range,
            Some(lsp_types::Range::new(
                Position::new(0, 0),
                Position::new(0, 3)
            ))
        );
    }
}
