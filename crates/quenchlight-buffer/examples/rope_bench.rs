//! POC 2 rope benchmark: compares candidate rope crates on the same workload.
//!
//! Run with: `cargo run --release -p quenchlight-buffer --example rope_bench -- [size_mb]`
//!
//! Every candidate gets the same seeded workload: load a synthetic source file,
//! apply random edits, simulate typing, and answer line and UTF-16 queries, which
//! the editor, Tree-sitter and LSP need. Memory is measured with a counting
//! global allocator.

#![allow(unsafe_code, clippy::unwrap_used)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::{Duration, Instant};

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: forwards to the system allocator and only counts sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(
            new_size as isize - layout.size() as isize,
            Ordering::Relaxed,
        );
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

/// The operations the editor needs, in byte offsets.
trait Candidate: Sized {
    const NAME: &'static str;
    fn load(text: &str) -> Self;
    fn len(&self) -> usize;
    fn byte(&self, at: usize) -> u8;
    fn insert(&mut self, at: usize, text: &str);
    fn delete(&mut self, start: usize, end: usize);
    fn line_of_byte(&self, at: usize) -> usize;
    fn byte_of_line(&self, line: usize) -> usize;
    fn line_count(&self) -> usize;
    fn utf16_of_byte(&self, at: usize) -> usize;
}

struct Ropey1(ropey1::Rope);
impl Candidate for Ropey1 {
    const NAME: &'static str = "ropey 1.6.1";
    fn load(text: &str) -> Self {
        Self(ropey1::Rope::from_str(text))
    }
    fn len(&self) -> usize {
        self.0.len_bytes()
    }
    fn byte(&self, at: usize) -> u8 {
        self.0.byte(at)
    }
    fn insert(&mut self, at: usize, text: &str) {
        let c = self.0.byte_to_char(at);
        self.0.insert(c, text);
    }
    fn delete(&mut self, start: usize, end: usize) {
        let (s, e) = (self.0.byte_to_char(start), self.0.byte_to_char(end));
        self.0.remove(s..e);
    }
    fn line_of_byte(&self, at: usize) -> usize {
        self.0.byte_to_line(at)
    }
    fn byte_of_line(&self, line: usize) -> usize {
        self.0.line_to_byte(line)
    }
    fn line_count(&self) -> usize {
        self.0.len_lines()
    }
    fn utf16_of_byte(&self, at: usize) -> usize {
        self.0.char_to_utf16_cu(self.0.byte_to_char(at))
    }
}

struct Ropey2(ropey::Rope);
const LT: ropey::LineType = ropey::LineType::LF_CR;
impl Candidate for Ropey2 {
    const NAME: &'static str = "ropey 2.0.0-beta.1";
    fn load(text: &str) -> Self {
        Self(ropey::Rope::from_str(text))
    }
    fn len(&self) -> usize {
        self.0.len()
    }
    fn byte(&self, at: usize) -> u8 {
        self.0.byte(at)
    }
    fn insert(&mut self, at: usize, text: &str) {
        self.0.insert(at, text);
    }
    fn delete(&mut self, start: usize, end: usize) {
        self.0.remove(start..end);
    }
    fn line_of_byte(&self, at: usize) -> usize {
        self.0.byte_to_line_idx(at, LT)
    }
    fn byte_of_line(&self, line: usize) -> usize {
        self.0.line_to_byte_idx(line, LT)
    }
    fn line_count(&self) -> usize {
        self.0.len_lines(LT)
    }
    fn utf16_of_byte(&self, at: usize) -> usize {
        self.0.byte_to_utf16_idx(at)
    }
}

struct Crop(crop::Rope);
impl Candidate for Crop {
    const NAME: &'static str = "crop 0.4.3";
    fn load(text: &str) -> Self {
        Self(crop::Rope::from(text))
    }
    fn len(&self) -> usize {
        self.0.byte_len()
    }
    fn byte(&self, at: usize) -> u8 {
        self.0.byte(at)
    }
    fn insert(&mut self, at: usize, text: &str) {
        self.0.insert(at, text);
    }
    fn delete(&mut self, start: usize, end: usize) {
        self.0.delete(start..end);
    }
    fn line_of_byte(&self, at: usize) -> usize {
        self.0.line_of_byte(at)
    }
    fn byte_of_line(&self, line: usize) -> usize {
        self.0.byte_of_line(line)
    }
    fn line_count(&self) -> usize {
        self.0.line_len()
    }
    fn utf16_of_byte(&self, at: usize) -> usize {
        self.0.utf16_code_unit_of_byte(at)
    }
}

/// Synthetic C++/Rust-like source with some non-ASCII text, so UTF-16 and
/// char-boundary handling are exercised.
fn source(size: usize) -> String {
    const LINES: [&str; 8] = [
        "    let player_health = compute_health(&state, delta_time);\n",
        "    // Ütközés kezelése: ellenőrizzük a sebességet.\n",
        "void APlayerCharacter::Tick(float DeltaTime) { Super::Tick(DeltaTime); }\n",
        "    if (Stamina <= 0.0f) { bIsExhausted = true; } // スタミナ切れ\n",
        "\n",
        "    for (int32 Index = 0; Index < Items.Num(); ++Index) { Process(Items[Index]); }\n",
        "    /* emoji in comments 🎮 still count as two UTF-16 units */\n",
        "}\n",
    ];
    let mut s = String::with_capacity(size + 128);
    let mut i = 0;
    while s.len() < size {
        s.push_str(LINES[i % LINES.len()]);
        i += 1;
    }
    s
}

/// Move `at` back to the start of a UTF-8 character.
fn snap<C: Candidate>(rope: &C, mut at: usize) -> usize {
    while at > 0 && at < rope.len() && rope.byte(at) & 0xC0 == 0x80 {
        at -= 1;
    }
    at
}

struct Report {
    load: Duration,
    memory_mb: f64,
    random_edits: Duration,
    typing_avg: Duration,
    typing_max: Duration,
    line_queries: Duration,
    utf16_queries: Duration,
}

const RANDOM_EDITS: usize = 100_000;
const KEYSTROKES: usize = 20_000;
const QUERIES: usize = 1_000_000;
const INSERTS: [&str; 6] = ["x", "foo", "Ütközés", "\n", "    ", "ハ🎮"];

fn run<C: Candidate>(text: &str) -> Report {
    let mut rng = fastrand::Rng::with_seed(0x51_7E_57);

    let before = live();
    let start = Instant::now();
    let mut rope = C::load(text);
    let load = start.elapsed();
    let memory_mb = (live() - before) as f64 / (1024.0 * 1024.0);

    // Random inserts and deletes anywhere in the file.
    let start = Instant::now();
    for _ in 0..RANDOM_EDITS {
        let at = snap(&rope, rng.usize(..rope.len()));
        if rng.bool() {
            rope.insert(at, INSERTS[rng.usize(..INSERTS.len())]);
        } else {
            let end = snap(&rope, (at + rng.usize(1..20)).min(rope.len()));
            if end > at {
                rope.delete(at, end);
            }
        }
    }
    let random_edits = start.elapsed();

    // Typing: one character at a time at a cursor in the middle of the file,
    // with a line lookup per keystroke as a renderer would do.
    let mut cursor = snap(&rope, rope.len() / 2);
    let mut typing_max = Duration::ZERO;
    let start = Instant::now();
    for i in 0..KEYSTROKES {
        let t = Instant::now();
        let ch = if i % 40 == 39 { "\n" } else { "a" };
        rope.insert(cursor, ch);
        cursor += ch.len();
        black_box(rope.line_of_byte(cursor));
        typing_max = typing_max.max(t.elapsed());
    }
    let typing_avg = start.elapsed() / KEYSTROKES as u32;

    // Line lookups both ways (rendering, Tree-sitter points, LSP positions).
    let lines = rope.line_count();
    let start = Instant::now();
    for _ in 0..QUERIES {
        let line = rope.line_of_byte(snap(&rope, rng.usize(..rope.len())));
        black_box(rope.byte_of_line(line.min(lines - 1)));
    }
    let line_queries = start.elapsed();

    // Byte to UTF-16 offset (LSP positions count UTF-16 code units).
    let start = Instant::now();
    for _ in 0..QUERIES {
        let at = snap(&rope, rng.usize(..rope.len()));
        black_box(rope.utf16_of_byte(at));
    }
    let utf16_queries = start.elapsed();

    drop(rope);
    Report {
        load,
        memory_mb,
        random_edits,
        typing_avg,
        typing_max,
        line_queries,
        utf16_queries,
    }
}

fn best<C: Candidate>(text: &str) -> Report {
    // Three runs; report the fastest of each measurement.
    let runs: Vec<Report> = (0..3).map(|_| run::<C>(text)).collect();
    let min = |f: fn(&Report) -> Duration| runs.iter().map(f).min().unwrap();
    Report {
        load: min(|r| r.load),
        memory_mb: runs[0].memory_mb,
        random_edits: min(|r| r.random_edits),
        typing_avg: min(|r| r.typing_avg),
        typing_max: min(|r| r.typing_max),
        line_queries: min(|r| r.line_queries),
        utf16_queries: min(|r| r.utf16_queries),
    }
}

fn main() {
    let size_mb: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(100);
    let text = source(size_mb * 1024 * 1024);
    println!(
        "Workload: {size_mb} MB synthetic source, {RANDOM_EDITS} random edits, \
         {KEYSTROKES} keystrokes, {QUERIES} line and UTF-16 queries each.\n"
    );
    println!(
        "| Rope | Load | Memory | {RANDOM_EDITS} random edits | Keystroke avg / max | {QUERIES} line queries | {QUERIES} UTF-16 queries |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|");
    for (name, r) in [
        (Ropey1::NAME, best::<Ropey1>(&text)),
        (Ropey2::NAME, best::<Ropey2>(&text)),
        (Crop::NAME, best::<Crop>(&text)),
    ] {
        println!(
            "| {name} | {:.0} ms | {:.0} MB | {:.0} ms | {:.2} µs / {:.0} µs | {:.0} ms | {:.0} ms |",
            r.load.as_secs_f64() * 1e3,
            r.memory_mb,
            r.random_edits.as_secs_f64() * 1e3,
            r.typing_avg.as_secs_f64() * 1e6,
            r.typing_max.as_secs_f64() * 1e6,
            r.line_queries.as_secs_f64() * 1e3,
            r.utf16_queries.as_secs_f64() * 1e3,
        );
    }
}
