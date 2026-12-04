//! POC 2 syntax benchmark on real source files.
//!
//! Run with: `cargo run --release -p quenchlight-syntax --example syntax_bench -- <file>...`
//!
//! For each file: a full parse, then simulated typing in the middle of the
//! file (one character per keystroke, each followed by an incremental
//! re-parse), then highlighting a 60-line viewport. Pass `--repeat N` before
//! the files to also test the file concatenated N times.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::time::{Duration, Instant};

use quenchlight_buffer::{Buffer, Merge};
use quenchlight_syntax::{Language, SyntaxTree};

const KEYSTROKES: usize = 200;
const VIEWPORT_LINES: usize = 60;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn bench(label: &str, language: Language, text: &str) {
    let mut buffer = Buffer::from_text(text);

    let start = Instant::now();
    let mut tree = SyntaxTree::parse(language, &buffer).unwrap();
    let parse = start.elapsed();

    // Type inside a line in the middle of the file.
    let middle_row = buffer.line_count() / 2;
    let line_end = buffer.line_end(middle_row);
    let mut keystroke_total = Duration::ZERO;
    let mut keystroke_max = Duration::ZERO;
    for i in 0..KEYSTROKES {
        let ch = if i % 2 == 0 { " " } else { "x" };
        let cursor = line_end + i;
        let t = Instant::now();
        let changes = buffer
            .edit([(cursor..cursor, ch)], Merge::WithPrevious)
            .unwrap();
        tree.update(&buffer, &changes).unwrap();
        let elapsed = t.elapsed();
        keystroke_total += elapsed;
        keystroke_max = keystroke_max.max(elapsed);
    }

    // Highlight the viewport around the edit.
    let first = middle_row.saturating_sub(VIEWPORT_LINES / 2);
    let range = buffer.line_start(first)..buffer.line_end(first + VIEWPORT_LINES);
    let mut spans = 0;
    let start = Instant::now();
    for _ in 0..20 {
        spans = tree.highlights(&buffer, range.clone()).unwrap().len();
    }
    let highlight = start.elapsed() / 20;

    println!(
        "| {label} | {} | {:.1} MB | {} | {:.1} ms | {:.2} / {:.2} ms | {:.2} ms ({spans} spans) |",
        language.name(),
        text.len() as f64 / 1e6,
        buffer.line_count(),
        ms(parse),
        ms(keystroke_total / KEYSTROKES as u32),
        ms(keystroke_max),
        ms(highlight),
    );
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut repeat = 1;
    if args.first().map(String::as_str) == Some("--repeat") {
        repeat = args[1].parse().unwrap();
        args.drain(..2);
    }
    println!(
        "| File | Language | Size | Lines | Full parse | Keystroke + reparse avg / max | Highlight {VIEWPORT_LINES} lines |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|");
    for path in &args {
        let path = Path::new(path);
        let language = Language::from_path(path).unwrap();
        let text = std::fs::read_to_string(path).unwrap();
        let name = path.file_name().unwrap().to_string_lossy();
        bench(&name, language, &text);
        if repeat > 1 {
            bench(&format!("{name} ×{repeat}"), language, &text.repeat(repeat));
        }
    }
}
