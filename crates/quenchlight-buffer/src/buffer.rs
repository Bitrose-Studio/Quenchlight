//! The buffer: text, edits and position conversions.

use std::fmt;
use std::ops::Range;

use ropey::{LineType, Rope};

use crate::history::{Applied, History, Transaction, TransactionId};
use crate::point::{Point, Utf16Point};

/// LF, CR and CRLF: the line breaks the Language Server Protocol recognises.
const LINES: LineType = LineType::LF_CR;

/// Whether an edit starts a new undo step or joins the previous one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Merge {
    /// The edit is its own undo step.
    No,
    /// The edit joins the previous undo step (for example, consecutive typing).
    WithPrevious,
}

/// One replacement, described the way Tree-sitter's `InputEdit` and LSP
/// incremental sync need it. Coordinates are those of the buffer at the moment
/// the replacement was applied, so a list of changes must be replayed in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Change {
    pub start: usize,
    pub old_end: usize,
    pub new_end: usize,
    pub start_point: Point,
    pub old_end_point: Point,
    pub new_end_point: Point,
}

/// Why an edit was rejected. A rejected edit changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditError {
    /// A range ends past the end of the buffer.
    OutOfBounds { range: Range<usize>, len: usize },
    /// A range starts or ends inside a UTF-8 character.
    NotCharBoundary { offset: usize },
    /// A range starts after it ends.
    Reversed { range: Range<usize> },
    /// Ranges are not sorted, or overlap.
    Overlapping,
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfBounds { range, len } => {
                write!(f, "range {range:?} is outside the buffer (length {len})")
            }
            Self::NotCharBoundary { offset } => {
                write!(f, "offset {offset} is inside a UTF-8 character")
            }
            Self::Reversed { range } => write!(f, "range {range:?} starts after it ends"),
            Self::Overlapping => write!(f, "edit ranges must be sorted and must not overlap"),
        }
    }
}

impl std::error::Error for EditError {}

/// A text buffer with undo history.
#[derive(Debug, Default)]
pub struct Buffer {
    rope: Rope,
    history: History,
    version: u64,
}

impl Buffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            ..Self::default()
        }
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.rope.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rope.len() == 0
    }

    /// Increases by one with every change, including undo and redo. Language
    /// servers use it to order document versions.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The whole text. Copies; prefer [`Self::chunk_at`] for large buffers.
    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// The byte at `offset`, or `None` past the end.
    pub fn byte(&self, offset: usize) -> Option<u8> {
        (offset < self.len()).then(|| self.rope.byte(offset))
    }

    /// The text in `range`, which must lie on character boundaries.
    pub fn text_in(&self, range: Range<usize>) -> String {
        self.rope.slice(range).to_string()
    }

    /// The contiguous chunk of text containing `offset`, and the offset where
    /// that chunk starts. Lets a parser read the rope without copying it.
    pub fn chunk_at(&self, offset: usize) -> (&str, usize) {
        self.rope.chunk(offset.min(self.len()))
    }

    pub fn is_char_boundary(&self, offset: usize) -> bool {
        offset <= self.len() && self.rope.is_char_boundary(offset)
    }

    /// The nearest character boundary at or before `offset`, clamped to the buffer.
    pub fn floor_char_boundary(&self, offset: usize) -> usize {
        self.rope.floor_char_boundary(offset.min(self.len()))
    }

    /// The nearest character boundary at or after `offset`, clamped to the buffer.
    pub fn ceil_char_boundary(&self, offset: usize) -> usize {
        self.rope.ceil_char_boundary(offset.min(self.len()))
    }

    /// Number of lines. An empty buffer, and a buffer ending in a line break,
    /// have a final empty line.
    pub fn line_count(&self) -> usize {
        self.rope.len_lines(LINES)
    }

    /// Byte offset where `row` starts. Rows past the end clamp to the last row.
    pub fn line_start(&self, row: usize) -> usize {
        self.rope
            .line_to_byte_idx(row.min(self.line_count() - 1), LINES)
    }

    /// Byte offset where `row`'s text ends, before its line break.
    pub fn line_end(&self, row: usize) -> usize {
        let row = row.min(self.line_count() - 1);
        if row + 1 == self.line_count() {
            return self.len();
        }
        let next = self.rope.line_to_byte_idx(row + 1, LINES);
        let mut end = next;
        if end > 0 && self.rope.byte(end - 1) == b'\n' {
            end -= 1;
        }
        if end > 0 && self.rope.byte(end - 1) == b'\r' {
            end -= 1;
        }
        end
    }

    /// The text of `row`, without its line break.
    pub fn line_text(&self, row: usize) -> String {
        self.text_in(self.line_start(row)..self.line_end(row))
    }

    pub fn offset_to_point(&self, offset: usize) -> Point {
        let offset = self.floor_char_boundary(offset);
        let row = self.rope.byte_to_line_idx(offset, LINES);
        Point::new(row, offset - self.line_start(row))
    }

    /// The offset of `point`, clamped to the end of its line and to a
    /// character boundary.
    pub fn point_to_offset(&self, point: Point) -> usize {
        let start = self.line_start(point.row);
        let end = self.line_end(point.row);
        self.floor_char_boundary((start + point.column).min(end))
    }

    /// The LSP position of `offset`.
    pub fn offset_to_utf16(&self, offset: usize) -> Utf16Point {
        let offset = self.floor_char_boundary(offset);
        let line = self.rope.byte_to_line_idx(offset, LINES);
        let start = self.line_start(line);
        let character = self.rope.byte_to_utf16_idx(offset) - self.rope.byte_to_utf16_idx(start);
        Utf16Point::new(line, character)
    }

    /// The number of UTF-16 code units before `offset` in the whole buffer, as
    /// platform text-input (IME) APIs count positions.
    pub fn offset_to_utf16_index(&self, offset: usize) -> usize {
        self.rope
            .byte_to_utf16_idx(self.floor_char_boundary(offset))
    }

    /// The offset of a whole-buffer UTF-16 index, clamped to the buffer and
    /// snapped to the start of a character.
    pub fn utf16_index_to_offset(&self, index: usize) -> usize {
        let index = index.min(self.rope.len_utf16());
        self.floor_char_boundary(self.rope.utf16_to_byte_idx(index))
    }

    /// The buffer's length in UTF-16 code units.
    pub fn len_utf16(&self) -> usize {
        self.rope.len_utf16()
    }

    /// The offset of an LSP position. As the LSP specifies, a character past
    /// the end of the line means the end of the line. A position inside a
    /// surrogate pair resolves to the start of that character.
    pub fn utf16_to_offset(&self, point: Utf16Point) -> usize {
        let start = self.line_start(point.line);
        let end = self.line_end(point.line);
        let start_units = self.rope.byte_to_utf16_idx(start);
        let end_units = self.rope.byte_to_utf16_idx(end);
        let units = (start_units + point.character).min(end_units);
        self.floor_char_boundary(self.rope.utf16_to_byte_idx(units))
    }

    /// Replace each range with its text, as one atomic step. Ranges are in the
    /// buffer's current coordinates, sorted and non-overlapping; inserting is
    /// an empty range. Returns the changes in the order they were applied.
    pub fn edit<I, S>(&mut self, edits: I, merge: Merge) -> Result<Vec<Change>, EditError>
    where
        I: IntoIterator<Item = (Range<usize>, S)>,
        S: AsRef<str>,
    {
        let edits: Vec<(Range<usize>, S)> = edits.into_iter().collect();
        self.validate(edits.iter().map(|(range, _)| range))?;

        // Apply from the end backwards so earlier ranges stay valid.
        let mut applied = Vec::with_capacity(edits.len());
        let mut changes = Vec::with_capacity(edits.len());
        for (range, text) in edits.iter().rev() {
            let text = text.as_ref();
            if range.is_empty() && text.is_empty() {
                continue;
            }
            let old = self.text_in(range.clone());
            changes.push(self.replace(range.start, &old, text));
            applied.push(Applied {
                start: range.start,
                old,
                new: text.to_owned(),
            });
        }
        if !applied.is_empty() {
            self.history.record(applied, merge == Merge::WithPrevious);
            self.version += 1;
        }
        Ok(changes)
    }

    /// The undo step the last edit belongs to.
    pub fn last_transaction(&self) -> Option<TransactionId> {
        self.history.last_id()
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Undo the last step. Returns its id and the changes made to the text.
    pub fn undo(&mut self) -> Option<(TransactionId, Vec<Change>)> {
        let transaction = self.history.pop_undo()?;
        let changes = transaction
            .applied
            .iter()
            .rev()
            .map(|a| self.replace(a.start, &a.new, &a.old))
            .collect();
        let id = transaction.id;
        self.history.push_redo(transaction);
        self.version += 1;
        Some((id, changes))
    }

    /// Redo the last undone step.
    pub fn redo(&mut self) -> Option<(TransactionId, Vec<Change>)> {
        let transaction: Transaction = self.history.pop_redo()?;
        let changes = transaction
            .applied
            .iter()
            .map(|a| self.replace(a.start, &a.old, &a.new))
            .collect();
        let id = transaction.id;
        self.history.push_undo(transaction);
        self.version += 1;
        Some((id, changes))
    }

    fn validate<'a>(
        &self,
        ranges: impl Iterator<Item = &'a Range<usize>>,
    ) -> Result<(), EditError> {
        let mut previous_end = 0;
        for (i, range) in ranges.enumerate() {
            if range.start > range.end {
                return Err(EditError::Reversed {
                    range: range.clone(),
                });
            }
            if range.end > self.len() {
                return Err(EditError::OutOfBounds {
                    range: range.clone(),
                    len: self.len(),
                });
            }
            if i > 0 && range.start < previous_end {
                return Err(EditError::Overlapping);
            }
            for offset in [range.start, range.end] {
                if !self.rope.is_char_boundary(offset) {
                    return Err(EditError::NotCharBoundary { offset });
                }
            }
            previous_end = range.end;
        }
        Ok(())
    }

    /// Replace `old` (known to be at `start`) with `new`, and describe it.
    fn replace(&mut self, start: usize, old: &str, new: &str) -> Change {
        let old_end = start + old.len();
        let start_point = self.offset_to_point(start);
        let old_end_point = self.offset_to_point(old_end);
        if !old.is_empty() {
            self.rope.remove(start..old_end);
        }
        if !new.is_empty() {
            self.rope.insert(start, new);
        }
        let new_end = start + new.len();
        Change {
            start,
            old_end,
            new_end,
            start_point,
            old_end_point,
            new_end_point: self.offset_to_point(new_end),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(buffer: &mut Buffer, edits: &[(Range<usize>, &str)]) -> Vec<Change> {
        match buffer.edit(edits.iter().cloned(), Merge::No) {
            Ok(changes) => changes,
            Err(err) => panic!("edit failed: {err}"),
        }
    }

    #[test]
    fn empty_buffer_has_one_line() {
        let buffer = Buffer::new();
        assert_eq!(buffer.line_count(), 1);
        assert_eq!(buffer.line_text(0), "");
        assert_eq!(buffer.offset_to_point(0), Point::new(0, 0));
    }

    #[test]
    fn lines_split_on_lf_cr_and_crlf() {
        let buffer = Buffer::from_text("a\nbb\r\nccc\rd");
        assert_eq!(buffer.line_count(), 4);
        let lines: Vec<String> = (0..4).map(|row| buffer.line_text(row)).collect();
        assert_eq!(lines, ["a", "bb", "ccc", "d"]);
        assert_eq!(buffer.line_end(1), 4);
        assert_eq!(buffer.line_start(2), 6);
    }

    #[test]
    fn trailing_line_break_adds_an_empty_line() {
        let buffer = Buffer::from_text("a\n");
        assert_eq!(buffer.line_count(), 2);
        assert_eq!(buffer.line_text(1), "");
        assert_eq!(buffer.offset_to_point(2), Point::new(1, 0));
    }

    #[test]
    fn points_count_bytes_and_utf16_counts_code_units() {
        // "é" is 2 bytes / 1 unit, "🎮" is 4 bytes / 2 units.
        let buffer = Buffer::from_text("x\né🎮z");
        let z = "x\né🎮".len();
        assert_eq!(buffer.offset_to_point(z), Point::new(1, 6));
        assert_eq!(buffer.offset_to_utf16(z), Utf16Point::new(1, 3));
        assert_eq!(buffer.utf16_to_offset(Utf16Point::new(1, 3)), z);
        assert_eq!(buffer.point_to_offset(Point::new(1, 6)), z);
    }

    #[test]
    fn utf16_inside_surrogate_pair_resolves_to_char_start() {
        let buffer = Buffer::from_text("🎮a");
        assert_eq!(buffer.utf16_to_offset(Utf16Point::new(0, 1)), 0);
        assert_eq!(buffer.utf16_to_offset(Utf16Point::new(0, 2)), 4);
    }

    #[test]
    fn positions_past_line_end_clamp_to_line_end() {
        let buffer = Buffer::from_text("ab\r\ncd");
        assert_eq!(buffer.point_to_offset(Point::new(0, 99)), 2);
        assert_eq!(buffer.utf16_to_offset(Utf16Point::new(0, 99)), 2);
        assert_eq!(buffer.point_to_offset(Point::new(9, 0)), 4);
    }

    #[test]
    fn multi_range_edit_is_one_undo_step() {
        let mut buffer = Buffer::from_text("one two three");
        edit(&mut buffer, &[(0..3, "1"), (4..7, "2"), (8..13, "3")]);
        assert_eq!(buffer.text(), "1 2 3");
        assert!(buffer.undo().is_some());
        assert_eq!(buffer.text(), "one two three");
        assert!(buffer.redo().is_some());
        assert_eq!(buffer.text(), "1 2 3");
    }

    #[test]
    fn changes_replay_in_order_with_tree_sitter_coordinates() {
        let mut buffer = Buffer::from_text("ab\ncd");
        let changes = edit(&mut buffer, &[(0..0, "X"), (3..5, "yy\nz")]);
        // Applied back to front: the later range first.
        assert_eq!(changes[0].start, 3);
        assert_eq!(changes[0].old_end_point, Point::new(1, 2));
        assert_eq!(changes[0].new_end_point, Point::new(2, 1));
        assert_eq!(changes[1].start, 0);
        assert_eq!(changes[1].new_end, 1);
        assert_eq!(buffer.text(), "Xab\nyy\nz");
    }

    #[test]
    fn merged_edits_undo_together() {
        let mut buffer = Buffer::new();
        for (i, ch) in ["a", "b", "c"].iter().enumerate() {
            let merge = if i == 0 {
                Merge::No
            } else {
                Merge::WithPrevious
            };
            assert!(buffer.edit([(i..i, *ch)], merge).is_ok());
        }
        assert_eq!(buffer.text(), "abc");
        buffer.undo();
        assert_eq!(buffer.text(), "");
        assert!(!buffer.can_undo());
    }

    #[test]
    fn new_edit_clears_redo() {
        let mut buffer = Buffer::from_text("a");
        edit(&mut buffer, &[(1..1, "b")]);
        buffer.undo();
        assert!(buffer.can_redo());
        edit(&mut buffer, &[(1..1, "c")]);
        assert!(!buffer.can_redo());
    }

    #[test]
    #[allow(clippy::reversed_empty_ranges)] // A reversed range is one of the cases under test.
    fn invalid_edits_change_nothing() {
        let mut buffer = Buffer::from_text("héllo");
        let bad: [&[(Range<usize>, &str)]; 4] = [
            &[(0..99, "")],
            &[(2..3, "")],
            &[(3..1, "")],
            &[(2..4, ""), (0..1, "")],
        ];
        for edits in bad {
            assert!(buffer.edit(edits.iter().cloned(), Merge::No).is_err());
        }
        assert_eq!(buffer.text(), "héllo");
        assert_eq!(buffer.version(), 0);
        assert!(!buffer.can_undo());
    }

    #[test]
    fn version_counts_every_change() {
        let mut buffer = Buffer::new();
        edit(&mut buffer, &[(0..0, "a")]);
        buffer.undo();
        buffer.redo();
        assert_eq!(buffer.version(), 3);
    }

    /// Random edits, undo and redo must agree with a plain `String`.
    #[test]
    fn random_edits_match_a_string_model() {
        const PIECES: [&str; 7] = ["", "x", "é", "🎮", "\n", "\r\n", "ab\rc"];
        let mut rng = Rng(0x5EED);
        let mut buffer = Buffer::from_text("start\r\nmiddle é\nend 🎮");
        let mut snapshots = vec![buffer.text()];
        for _ in 0..3000 {
            match rng.below(10) {
                0 if buffer.can_undo() => {
                    buffer.undo();
                    snapshots.pop();
                }
                _ => {
                    let model = snapshots.last().cloned().unwrap_or_default();
                    let mut a = rng.below(model.len() + 1);
                    let mut b = (a + rng.below(6)).min(model.len());
                    while !model.is_char_boundary(a) {
                        a -= 1;
                    }
                    while !model.is_char_boundary(b) {
                        b -= 1;
                    }
                    let text = PIECES[rng.below(PIECES.len())];
                    let mut next = model.clone();
                    next.replace_range(a..b, text);
                    let changes = edit(&mut buffer, &[(a..b, text)]);
                    if !changes.is_empty() {
                        snapshots.push(next);
                    }
                }
            }
            let model = snapshots.last().cloned().unwrap_or_default();
            assert_eq!(buffer.text(), model);
            assert_eq!(buffer.line_count(), model_lines(&model).len());
        }
        // Undo everything back to the start.
        while buffer.undo().is_some() {}
        assert_eq!(buffer.text(), "start\r\nmiddle é\nend 🎮");
    }

    #[test]
    fn line_queries_match_a_string_model() {
        let text = "a\r\nbé\rc🎮\n\nend";
        let buffer = Buffer::from_text(text);
        let lines = model_lines(text);
        assert_eq!(buffer.line_count(), lines.len());
        for (row, line) in lines.iter().enumerate() {
            assert_eq!(&buffer.line_text(row), line);
        }
    }

    /// Split on LF, CR and CRLF like the LSP.
    fn model_lines(text: &str) -> Vec<String> {
        let mut lines = vec![String::new()];
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    lines.push(String::new());
                }
                '\n' => lines.push(String::new()),
                c => {
                    if let Some(last) = lines.last_mut() {
                        last.push(c);
                    }
                }
            }
        }
        lines
    }

    /// Small deterministic generator, so tests need no extra dependency.
    struct Rng(u64);
    impl Rng {
        fn below(&mut self, n: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % n.max(1) as u64) as usize
        }
    }
}
