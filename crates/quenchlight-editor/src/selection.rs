//! Selections and cursors.

use std::ops::Range;

/// A selection from `anchor` (where it started) to `head` (where the cursor
/// is). An empty selection is a plain cursor. Offsets are UTF-8 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
    /// The column, in characters, that vertical movement tries to return to.
    pub goal_column: Option<usize>,
}

impl Selection {
    pub fn cursor(at: usize) -> Self {
        Self {
            anchor: at,
            head: at,
            goal_column: None,
        }
    }

    pub fn new(anchor: usize, head: usize) -> Self {
        Self {
            anchor,
            head,
            goal_column: None,
        }
    }

    pub fn start(&self) -> usize {
        self.anchor.min(self.head)
    }

    pub fn end(&self) -> usize {
        self.anchor.max(self.head)
    }

    pub fn range(&self) -> Range<usize> {
        self.start()..self.end()
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn is_reversed(&self) -> bool {
        self.head < self.anchor
    }

    /// Move the cursor; keep the anchor only when extending the selection.
    pub(crate) fn move_to(&mut self, head: usize, extend: bool) {
        self.head = head;
        if !extend {
            self.anchor = head;
        }
    }
}

/// Sort selections and merge any that overlap or share a cursor position.
/// Merged selections keep the direction of the first one.
pub(crate) fn normalize(selections: &mut Vec<Selection>) {
    selections.sort_by_key(|s| (s.start(), s.end()));
    let mut merged: Vec<Selection> = Vec::with_capacity(selections.len());
    for selection in selections.drain(..) {
        match merged.last_mut() {
            Some(last)
                if selection.start() < last.end()
                    || (selection.start() == last.end()
                        && (selection.is_empty() || last.is_empty())) =>
            {
                let (start, end) = (last.start(), last.end().max(selection.end()));
                *last = if last.is_reversed() {
                    Selection::new(end, start)
                } else {
                    Selection::new(start, end)
                };
            }
            _ => merged.push(selection),
        }
    }
    *selections = merged;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_selections_merge() {
        let mut s = vec![
            Selection::new(5, 9),
            Selection::new(0, 3),
            Selection::new(2, 6),
        ];
        normalize(&mut s);
        assert_eq!(s, vec![Selection::new(0, 9)]);
    }

    #[test]
    fn cursors_at_the_same_place_merge() {
        let mut s = vec![Selection::cursor(4), Selection::cursor(4)];
        normalize(&mut s);
        assert_eq!(s, vec![Selection::cursor(4)]);
    }

    #[test]
    fn adjacent_non_empty_selections_stay_separate() {
        let mut s = vec![Selection::new(0, 2), Selection::new(2, 4)];
        normalize(&mut s);
        assert_eq!(s.len(), 2);
    }
}
