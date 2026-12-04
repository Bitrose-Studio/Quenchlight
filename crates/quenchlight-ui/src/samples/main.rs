// Sample buffer: open a real file with `quenchlight <path>`.
//
// Try multiple cursors (Alt+click, Ctrl+Alt+Up/Down), undo and redo,
// IME composition, and scrolling. Timings show in the bottom-right corner.

use std::collections::HashMap;

/// Counts how often each word appears.
#[derive(Debug, Default)]
pub struct WordCount {
    counts: HashMap<String, usize>,
}

impl WordCount {
    pub fn add(&mut self, text: &str) {
        for word in text.split_whitespace() {
            *self.counts.entry(word.to_lowercase()).or_insert(0) += 1;
        }
    }

    pub fn top(&self, n: usize) -> Vec<(&str, usize)> {
        let mut all: Vec<_> = self.counts.iter().map(|(w, c)| (w.as_str(), *c)).collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        all.truncate(n);
        all
    }
}

fn main() {
    let mut words = WordCount::default();
    words.add("the quick brown fox jumps over the lazy dog — 日本語 ✓");
    for (word, count) in words.top(3) {
        println!("{word}: {count}");
    }
}
