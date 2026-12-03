//! List the largest syntax-error regions Tree-sitter finds in a file.
//!
//! Run with: `cargo run --release -p quenchlight-syntax --example error_scan -- <file>`

#![allow(clippy::unwrap_used)]

use quenchlight_buffer::Buffer;
use quenchlight_syntax::{Language, SyntaxTree};

fn main() {
    let path = std::env::args().nth(1).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    let buffer = Buffer::from_text(&text);
    let language = Language::from_path(path.as_ref()).unwrap();
    let tree = SyntaxTree::parse(language, &buffer).unwrap();
    let mut errors = tree.error_ranges();
    errors.sort_by_key(|r| std::cmp::Reverse(r.len()));
    let total: usize = errors.iter().map(|r| r.len()).sum();
    println!(
        "{} error regions, {total} of {} bytes",
        errors.len(),
        text.len()
    );
    for r in errors.iter().take(10) {
        let line = buffer.offset_to_point(r.start).row + 1;
        let snippet: String = buffer
            .text_in(r.start..buffer.len())
            .chars()
            .take(70)
            .collect::<String>()
            .replace(['\r', '\n'], " ");
        println!("  {} bytes at line {line}: {snippet}", r.len());
    }
}
