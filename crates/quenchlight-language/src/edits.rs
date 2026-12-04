//! Turning the editor's change list into edits a language server can replay.

use std::ops::Range;

use quenchlight_buffer::Change;

/// One replacement covering every change in a batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coalesced {
    /// The replaced range, in the text before the batch.
    pub old: Range<usize>,
    /// Where the replacement text is, in the text after the batch.
    pub new: Range<usize>,
}

/// Merge a batch of changes (as `Buffer::edit`, undo and redo report them:
/// each in the coordinates left by the one before) into a single
/// replacement. The replacement text is `new` in the buffer after the batch.
///
/// Edits at far-apart cursors produce one replacement spanning the text
/// between them. That is more text than strictly needed, but it is always
/// correct, and the text in between is unchanged so servers handle it cheaply.
pub fn coalesce(changes: &[Change]) -> Option<Coalesced> {
    let mut envelope: Option<(usize, usize, usize)> = None; // start, old_end, new_end
    for change in changes {
        envelope = Some(match envelope {
            None => (change.start, change.old_end, change.new_end),
            Some((start, old_end, new_end)) => {
                // Before `start`, the old and current texts agree; after
                // `new_end` they differ by the envelope's length change.
                let first = start.min(change.start);
                let end_before = new_end.max(change.old_end);
                let end_after = end_before + change.new_end - change.old_end;
                let old_end = end_before + old_end - new_end;
                (first, old_end, end_after)
            }
        });
    }
    envelope.map(|(start, old_end, new_end)| Coalesced {
        old: start..old_end,
        new: start..new_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use quenchlight_buffer::{Buffer, Merge};

    fn replay(original: &str, buffer: &Buffer, changes: &[Change]) -> String {
        let Some(c) = coalesce(changes) else {
            return original.to_owned();
        };
        let mut text = original.to_owned();
        text.replace_range(c.old, &buffer.text_in(c.new));
        text
    }

    #[test]
    fn two_changes_in_sequence() {
        let original = "abcdef";
        let mut buffer = Buffer::from_text(original);
        let mut changes = buffer.edit([(4..4, "X")], Merge::No).expect("edit");
        changes.extend(buffer.edit([(1..2, "")], Merge::No).expect("edit"));
        assert_eq!(buffer.text(), "acdXef");
        assert_eq!(
            coalesce(&changes),
            Some(Coalesced {
                old: 1..4,
                new: 1..4
            })
        );
        assert_eq!(replay(original, &buffer, &changes), "acdXef");
    }

    #[test]
    fn random_batches_replay_exactly() {
        // A small deterministic generator, so failures reproduce.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound.max(1) as u64) as usize
        };
        let words = ["", "a", "é", "\n", "foo", "\r\n", "𝄞x"];
        for _ in 0..300 {
            let mut buffer = Buffer::from_text("let x = 1;\nfn main() {}\n// é\n");
            let original = buffer.text();
            let mut changes = Vec::new();
            for _ in 0..1 + next(4) {
                // Several sorted, non-overlapping edits per call, like
                // multiple cursors.
                let mut points: Vec<usize> = (0..2 * (1 + next(3)))
                    .map(|_| buffer.floor_char_boundary(next(buffer.len() + 1)))
                    .collect();
                points.sort_unstable();
                points.dedup();
                let edits: Vec<(Range<usize>, &str)> = points
                    .chunks(2)
                    .filter(|pair| pair.len() == 2)
                    .map(|pair| (pair[0]..pair[1], words[next(words.len())]))
                    .collect();
                changes.extend(buffer.edit(edits, Merge::No).expect("edit"));
                if next(3) == 0
                    && let Some((_, undone)) = buffer.undo()
                {
                    changes.extend(undone);
                }
            }
            assert_eq!(replay(&original, &buffer, &changes), buffer.text());
        }
    }
}
