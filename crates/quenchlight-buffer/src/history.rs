//! Undo and redo.

/// Identifies one undoable step. Editors use it to remember which selections
/// belong to which step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TransactionId(pub(crate) u64);

/// One replacement as it was applied: `old` was at `start` and became `new`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Applied {
    pub start: usize,
    pub old: String,
    pub new: String,
}

/// One undoable step: the replacements in the order they were applied.
#[derive(Debug, Clone)]
pub(crate) struct Transaction {
    pub id: TransactionId,
    pub applied: Vec<Applied>,
}

#[derive(Debug, Default)]
pub(crate) struct History {
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    next_id: u64,
}

impl History {
    /// Record replacements as a new step, or append them to the last step.
    pub fn record(&mut self, applied: Vec<Applied>, merge: bool) -> TransactionId {
        self.redo.clear();
        if merge && let Some(last) = self.undo.last_mut() {
            last.applied.extend(applied);
            return last.id;
        }
        let id = TransactionId(self.next_id);
        self.next_id += 1;
        self.undo.push(Transaction { id, applied });
        id
    }

    pub fn last_id(&self) -> Option<TransactionId> {
        self.undo.last().map(|t| t.id)
    }

    pub fn pop_undo(&mut self) -> Option<Transaction> {
        self.undo.pop()
    }

    pub fn push_redo(&mut self, transaction: Transaction) {
        self.redo.push(transaction);
    }

    pub fn pop_redo(&mut self) -> Option<Transaction> {
        self.redo.pop()
    }

    pub fn push_undo(&mut self, transaction: Transaction) {
        self.undo.push(transaction);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
