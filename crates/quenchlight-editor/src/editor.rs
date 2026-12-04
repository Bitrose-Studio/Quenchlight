//! Editing commands over a buffer and a set of selections.

use std::collections::HashMap;
use std::ops::Range;

use quenchlight_buffer::{Buffer, Change, Merge, Point, TransactionId};

use crate::selection::{Selection, normalize};

/// What the previous command was, to decide whether typing joins its undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LastCommand {
    Typing,
    Other,
}

/// An editable document with one or more selections.
#[derive(Debug)]
pub struct Editor {
    buffer: Buffer,
    selections: Vec<Selection>,
    /// Selections before and after each undo step, to restore on undo and redo.
    step_selections: HashMap<TransactionId, (Vec<Selection>, Vec<Selection>)>,
    last_command: LastCommand,
    changes: Vec<Change>,
    line_ending: &'static str,
}

impl Editor {
    pub fn new(text: &str) -> Self {
        Self {
            buffer: Buffer::from_text(text),
            selections: vec![Selection::cursor(0)],
            step_selections: HashMap::new(),
            last_command: LastCommand::Other,
            changes: Vec::new(),
            line_ending: detect_line_ending(text),
        }
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn text(&self) -> String {
        self.buffer.text()
    }

    /// Selections, sorted and non-overlapping.
    pub fn selections(&self) -> &[Selection] {
        &self.selections
    }

    /// The line break inserted by [`Self::newline`]: the file's own, or LF.
    pub fn line_ending(&self) -> &'static str {
        self.line_ending
    }

    /// Changes made since the last call, in application order, for syntax
    /// highlighting and language-server sync.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Replace the selections. They are clamped, snapped to character
    /// boundaries, sorted and merged.
    pub fn set_selections(&mut self, selections: impl IntoIterator<Item = Selection>) {
        let buffer = &self.buffer;
        let mut selections: Vec<Selection> = selections
            .into_iter()
            .map(|s| Selection {
                anchor: buffer.floor_char_boundary(s.anchor),
                head: buffer.floor_char_boundary(s.head),
                goal_column: s.goal_column,
            })
            .collect();
        if selections.is_empty() {
            selections.push(Selection::cursor(0));
        }
        normalize(&mut selections);
        self.selections = selections;
        self.last_command = LastCommand::Other;
    }

    // ----- Editing -----

    /// Type `text` at every selection, replacing selected text. Consecutive
    /// typing is undone as one step; a line break ends the step.
    pub fn insert(&mut self, text: &str) {
        let merge = self.last_command == LastCommand::Typing
            && !text.contains(['\n', '\r'])
            && self.selections.iter().all(Selection::is_empty);
        let edits = self
            .selections
            .iter()
            .map(|s| (s.range(), text.to_owned()))
            .collect();
        self.apply(
            edits,
            if merge {
                Merge::WithPrevious
            } else {
                Merge::No
            },
        );
        self.last_command = if text.contains(['\n', '\r']) {
            LastCommand::Other
        } else {
            LastCommand::Typing
        };
    }

    /// The selected text of every non-empty selection, one per line.
    pub fn selected_text(&self) -> String {
        self.selections
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| self.buffer.text_in(s.range()))
            .collect::<Vec<_>>()
            .join(self.line_ending)
    }

    /// Paste `text`. When it has exactly one line per selection, each
    /// selection gets its own line, so copying from several cursors and
    /// pasting at as many puts every piece back in place.
    pub fn paste(&mut self, text: &str) {
        let lines: Vec<&str> = text.lines().collect();
        if self.selections.len() > 1 && lines.len() == self.selections.len() {
            let edits = self
                .selections
                .iter()
                .zip(lines)
                .map(|(s, line)| (s.range(), line.to_owned()))
                .collect();
            self.apply(edits, Merge::No);
        } else {
            let edits = self
                .selections
                .iter()
                .map(|s| (s.range(), text.to_owned()))
                .collect();
            self.apply(edits, Merge::No);
        }
        self.last_command = LastCommand::Other;
    }

    /// Insert a line break at every selection, keeping each line's indentation.
    pub fn newline(&mut self) {
        let edits = self
            .selections
            .iter()
            .map(|s| {
                let row = self.buffer.offset_to_point(s.start()).row;
                let line = self.buffer.line_text(row);
                let indent: String = line
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();
                (s.range(), format!("{}{indent}", self.line_ending))
            })
            .collect();
        self.apply(edits, Merge::No);
        self.last_command = LastCommand::Other;
    }

    /// Delete each selection, or the character before each cursor.
    pub fn backspace(&mut self) {
        let edits = self
            .selections
            .iter()
            .map(|s| {
                let range = if s.is_empty() {
                    self.previous_char(s.head)..s.head
                } else {
                    s.range()
                };
                (range, String::new())
            })
            .collect();
        self.apply(edits, Merge::No);
        self.last_command = LastCommand::Other;
    }

    /// Delete each selection, or the character after each cursor.
    pub fn delete(&mut self) {
        let edits = self
            .selections
            .iter()
            .map(|s| {
                let range = if s.is_empty() {
                    s.head..self.next_char(s.head)
                } else {
                    s.range()
                };
                (range, String::new())
            })
            .collect();
        self.apply(edits, Merge::No);
        self.last_command = LastCommand::Other;
    }

    pub fn undo(&mut self) -> bool {
        let Some((id, changes)) = self.buffer.undo() else {
            return false;
        };
        self.changes.extend(changes);
        let restored = self
            .step_selections
            .get(&id)
            .map(|(before, _)| before.clone());
        self.restore_selections(restored);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((id, changes)) = self.buffer.redo() else {
            return false;
        };
        self.changes.extend(changes);
        let restored = self
            .step_selections
            .get(&id)
            .map(|(_, after)| after.clone());
        self.restore_selections(restored);
        true
    }

    // ----- Movement -----

    pub fn move_left(&mut self, extend: bool) {
        self.move_each(extend, |editor, s| {
            if !extend && !s.is_empty() {
                s.start()
            } else {
                editor.previous_char(s.head)
            }
        });
    }

    pub fn move_right(&mut self, extend: bool) {
        self.move_each(extend, |editor, s| {
            if !extend && !s.is_empty() {
                s.end()
            } else {
                editor.next_char(s.head)
            }
        });
    }

    pub fn move_up(&mut self, extend: bool) {
        self.move_vertically(-1, extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        self.move_vertically(1, extend);
    }

    /// Go to the first non-blank character of the line, or to the line start
    /// if already there.
    pub fn move_home(&mut self, extend: bool) {
        self.move_each(extend, |editor, s| {
            let row = editor.buffer.offset_to_point(s.head).row;
            let start = editor.buffer.line_start(row);
            let line = editor.buffer.line_text(row);
            let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
            if s.head == start + indent {
                start
            } else {
                start + indent
            }
        });
    }

    pub fn move_end(&mut self, extend: bool) {
        self.move_each(extend, |editor, s| {
            let row = editor.buffer.offset_to_point(s.head).row;
            editor.buffer.line_end(row)
        });
    }

    pub fn select_all(&mut self) {
        self.set_selections([Selection::new(0, self.buffer.len())]);
    }

    /// Drop every selection but the first, and collapse it to a cursor.
    pub fn collapse_selections(&mut self) {
        let head = self.selections.first().map_or(0, |s| s.head);
        self.set_selections([Selection::cursor(head)]);
    }

    /// Add a cursor on the line above the topmost cursor.
    pub fn add_cursor_above(&mut self) {
        self.add_cursor_vertically(-1);
    }

    /// Add a cursor on the line below the bottom cursor.
    pub fn add_cursor_below(&mut self) {
        self.add_cursor_vertically(1);
    }

    // ----- Internals -----

    fn previous_char(&self, offset: usize) -> usize {
        if offset == 0 {
            return 0;
        }
        // A CRLF line break counts as one character.
        if offset >= 2
            && self.buffer.byte(offset - 2) == Some(b'\r')
            && self.buffer.byte(offset - 1) == Some(b'\n')
        {
            return offset - 2;
        }
        self.buffer.floor_char_boundary(offset - 1)
    }

    fn next_char(&self, offset: usize) -> usize {
        if offset >= self.buffer.len() {
            return self.buffer.len();
        }
        if self.buffer.byte(offset) == Some(b'\r') && self.buffer.byte(offset + 1) == Some(b'\n') {
            return offset + 2;
        }
        self.buffer.ceil_char_boundary(offset + 1)
    }

    /// The cursor's column in characters, for vertical movement.
    fn char_column(&self, offset: usize) -> usize {
        let row = self.buffer.offset_to_point(offset).row;
        self.buffer
            .text_in(self.buffer.line_start(row)..offset)
            .chars()
            .count()
    }

    /// The offset of character `column` in `row`, clamped to the line end.
    fn offset_at_column(&self, row: usize, column: usize) -> usize {
        let start = self.buffer.line_start(row);
        let line = self.buffer.line_text(row);
        let bytes: usize = line.chars().take(column).map(char::len_utf8).sum();
        start + bytes
    }

    fn move_each(&mut self, extend: bool, target: impl Fn(&Self, &Selection) -> usize) {
        let mut selections = self.selections.clone();
        for s in &mut selections {
            let head = target(self, s);
            s.move_to(head, extend);
            s.goal_column = None;
        }
        normalize(&mut selections);
        self.selections = selections;
        self.last_command = LastCommand::Other;
    }

    fn move_vertically(&mut self, delta: isize, extend: bool) {
        let last_row = self.buffer.line_count() - 1;
        let mut selections = self.selections.clone();
        for s in &mut selections {
            let Point { row, .. } = self.buffer.offset_to_point(s.head);
            let goal = s.goal_column.unwrap_or_else(|| self.char_column(s.head));
            let head = match row.checked_add_signed(delta) {
                Some(target) if target <= last_row => self.offset_at_column(target, goal),
                // Past the first or last line: go to the start or end.
                _ if delta < 0 => 0,
                _ => self.buffer.len(),
            };
            s.move_to(head, extend);
            s.goal_column = Some(goal);
        }
        normalize(&mut selections);
        self.selections = selections;
        self.last_command = LastCommand::Other;
    }

    fn add_cursor_vertically(&mut self, delta: isize) {
        let edge = if delta < 0 {
            self.selections.first()
        } else {
            self.selections.last()
        };
        let Some(edge) = edge.copied() else { return };
        let row = self.buffer.offset_to_point(edge.head).row;
        let Some(target) = row.checked_add_signed(delta) else {
            return;
        };
        if target >= self.buffer.line_count() {
            return;
        }
        let goal = edge
            .goal_column
            .unwrap_or_else(|| self.char_column(edge.head));
        let mut cursor = Selection::cursor(self.offset_at_column(target, goal));
        cursor.goal_column = Some(goal);
        let mut selections = self.selections.clone();
        selections.push(cursor);
        normalize(&mut selections);
        self.selections = selections;
        self.last_command = LastCommand::Other;
    }

    /// Apply one replacement per selection and move each cursor to the end of
    /// its inserted text.
    fn apply(&mut self, edits: Vec<(Range<usize>, String)>, merge: Merge) {
        let edits = merge_overlapping(edits);
        let before = self.selections.clone();
        let changes = match self.buffer.edit(edits.iter().cloned(), merge) {
            Ok(changes) => changes,
            Err(err) => {
                // Edits are built from valid selections, so this is a bug.
                debug_assert!(false, "editor produced an invalid edit: {err}");
                return;
            }
        };
        if changes.is_empty() {
            return;
        }
        self.changes.extend(changes);

        let mut shift: isize = 0;
        let mut after = Vec::with_capacity(edits.len());
        for (range, text) in &edits {
            let start = range.start.saturating_add_signed(shift);
            after.push(Selection::cursor(start + text.len()));
            shift += text.len() as isize - range.len() as isize;
        }
        normalize(&mut after);
        self.selections = after.clone();

        if let Some(id) = self.buffer.last_transaction() {
            self.step_selections
                .entry(id)
                .and_modify(|(_, end)| *end = after.clone())
                .or_insert((before, after));
        }
    }

    fn restore_selections(&mut self, selections: Option<Vec<Selection>>) {
        match selections {
            Some(selections) => self.set_selections(selections),
            None => {
                let len = self.buffer.len();
                self.set_selections([Selection::cursor(len)]);
            }
        }
    }
}

/// Join edits whose ranges overlap, so the buffer accepts them. Inserted text
/// of joined edits is concatenated in order.
fn merge_overlapping(mut edits: Vec<(Range<usize>, String)>) -> Vec<(Range<usize>, String)> {
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    let mut merged: Vec<(Range<usize>, String)> = Vec::with_capacity(edits.len());
    for (range, text) in edits {
        match merged.last_mut() {
            Some((last, last_text)) if range.start < last.end => {
                last.end = last.end.max(range.end);
                last_text.push_str(&text);
            }
            _ => merged.push((range, text)),
        }
    }
    merged
}

fn detect_line_ending(text: &str) -> &'static str {
    match text.find(['\n', '\r']) {
        Some(i) if text[i..].starts_with("\r\n") => "\r\n",
        Some(i) if text.as_bytes()[i] == b'\r' => "\r",
        _ => "\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cursors(editor: &Editor) -> Vec<usize> {
        editor.selections().iter().map(|s| s.head).collect()
    }

    #[test]
    fn typing_at_several_cursors() {
        let mut e = Editor::new("a\nb\nc");
        e.set_selections([0, 2, 4].map(Selection::cursor));
        e.insert("x");
        assert_eq!(e.text(), "xa\nxb\nxc");
        assert_eq!(cursors(&e), [1, 4, 7]);
    }

    #[test]
    fn typing_replaces_selections() {
        let mut e = Editor::new("one two");
        e.set_selections([Selection::new(0, 3), Selection::new(4, 7)]);
        e.insert("1");
        assert_eq!(e.text(), "1 1");
        assert_eq!(cursors(&e), [1, 3]);
    }

    #[test]
    fn backspace_removes_whole_characters() {
        let mut e = Editor::new("é🎮\r\nx");
        e.set_selections([Selection::cursor(e.buffer().len())]);
        e.backspace(); // x
        e.backspace(); // CRLF as one
        assert_eq!(e.text(), "é🎮");
        e.backspace(); // 4-byte emoji
        e.backspace(); // 2-byte é
        assert_eq!(e.text(), "");
        e.backspace(); // nothing left: no-op
        assert_eq!(e.text(), "");
    }

    #[test]
    fn delete_forward_at_several_cursors() {
        let mut e = Editor::new("ab\ncd");
        e.set_selections([0, 3].map(Selection::cursor));
        e.delete();
        assert_eq!(e.text(), "b\nd");
        assert_eq!(cursors(&e), [0, 2]);
    }

    #[test]
    fn adjacent_cursors_backspacing_merge() {
        let mut e = Editor::new("abc");
        e.set_selections([2, 3].map(Selection::cursor));
        e.backspace();
        assert_eq!(e.text(), "a");
        assert_eq!(cursors(&e), [1]);
    }

    #[test]
    fn newline_keeps_indentation_and_line_ending() {
        let mut e = Editor::new("fn main() {\r\n    let x = 1;");
        e.set_selections([Selection::cursor(e.buffer().len())]);
        e.newline();
        assert_eq!(e.text(), "fn main() {\r\n    let x = 1;\r\n    ");
        assert_eq!(e.line_ending(), "\r\n");
    }

    #[test]
    fn consecutive_typing_is_one_undo_step() {
        let mut e = Editor::new("");
        for ch in ["h", "e", "y"] {
            e.insert(ch);
        }
        e.newline();
        e.insert("x");
        assert_eq!(e.text(), "hey\nx");
        e.undo();
        assert_eq!(e.text(), "hey\n");
        e.undo();
        assert_eq!(e.text(), "hey");
        e.undo();
        assert_eq!(e.text(), "");
    }

    #[test]
    fn moving_ends_the_typing_step() {
        let mut e = Editor::new("");
        e.insert("a");
        e.move_left(false);
        e.insert("b");
        e.undo();
        assert_eq!(e.text(), "a");
    }

    #[test]
    fn undo_and_redo_restore_selections() {
        let mut e = Editor::new("one two");
        let before = vec![Selection::new(0, 3), Selection::new(4, 7)];
        e.set_selections(before.clone());
        e.insert("X");
        let after = e.selections().to_vec();
        e.undo();
        assert_eq!(e.text(), "one two");
        assert_eq!(e.selections(), before.as_slice());
        e.redo();
        assert_eq!(e.text(), "X X");
        assert_eq!(e.selections(), after.as_slice());
    }

    #[test]
    fn vertical_movement_keeps_the_goal_column() {
        let mut e = Editor::new("abcdef\nab\nabcdef");
        e.set_selections([Selection::cursor(5)]);
        e.move_down(false);
        assert_eq!(cursors(&e), [9]); // end of "ab"
        e.move_down(false);
        assert_eq!(cursors(&e), [15]); // column 5 again
        e.move_down(false);
        assert_eq!(cursors(&e), [e.buffer().len()]);
    }

    #[test]
    fn vertical_movement_counts_characters_not_bytes() {
        let mut e = Editor::new("ééé\nabc");
        e.set_selections([Selection::cursor(4)]); // after two é
        e.move_down(false);
        assert_eq!(cursors(&e), [9]); // "ééé\n" is 7 bytes, plus 2
    }

    #[test]
    fn home_toggles_between_indent_and_line_start() {
        let mut e = Editor::new("    code");
        e.set_selections([Selection::cursor(8)]);
        e.move_home(false);
        assert_eq!(cursors(&e), [4]);
        e.move_home(false);
        assert_eq!(cursors(&e), [0]);
        e.move_end(true);
        assert_eq!(e.selections()[0].range(), 0..8);
    }

    #[test]
    fn left_and_right_collapse_selections() {
        let mut e = Editor::new("abcd");
        e.set_selections([Selection::new(1, 3)]);
        e.move_left(false);
        assert_eq!(cursors(&e), [1]);
        e.set_selections([Selection::new(1, 3)]);
        e.move_right(false);
        assert_eq!(cursors(&e), [3]);
    }

    #[test]
    fn add_cursor_below_then_type() {
        let mut e = Editor::new("let a;\nlet b;\nlet c;");
        e.set_selections([Selection::cursor(4)]);
        e.add_cursor_below();
        e.add_cursor_below();
        e.add_cursor_below(); // no line below: ignored
        e.insert("mut ");
        assert_eq!(e.text(), "let mut a;\nlet mut b;\nlet mut c;");
    }

    #[test]
    fn changes_are_reported_for_syntax_and_lsp() {
        let mut e = Editor::new("ab");
        e.set_selections([0, 2].map(Selection::cursor));
        e.insert("x");
        let changes = e.take_changes();
        assert_eq!(changes.len(), 2);
        assert!(e.take_changes().is_empty());
        e.undo();
        assert_eq!(e.take_changes().len(), 2);
    }

    #[test]
    fn copy_and_paste_with_several_cursors() {
        let mut e = Editor::new("ab\ncd");
        e.set_selections([Selection::new(0, 1), Selection::new(3, 4)]);
        let copied = e.selected_text();
        assert_eq!(copied, "a\nc");
        e.set_selections([2, 5].map(Selection::cursor));
        e.paste(&copied);
        assert_eq!(e.text(), "aba\ncdc");
        e.set_selections([Selection::cursor(0)]);
        e.paste(&copied);
        assert_eq!(e.text(), "a\ncaba\ncdc");
    }

    #[test]
    fn selection_inside_a_character_snaps_to_its_start() {
        let mut e = Editor::new("é");
        e.set_selections([Selection::cursor(1)]);
        assert_eq!(cursors(&e), [0]);
    }
}
