# 0005 — Text buffer: ropey 2

- **Status:** accepted for POC 2 (#3); review before 0.1 if `ropey` 2.0 is still in beta.
- **Date:** 2026-12-03

## Context

The editor needs a text buffer that stays fast on very large files, edits cheaply anywhere,
and converts positions between the coordinate systems the IDE uses:

- **byte offsets**, used by Tree-sitter and by the buffer API itself
- **row and byte column**, used by Tree-sitter `Point`s
- **line and UTF-16 code unit**, the default for LSP `Position`s

DEVELOPMENT_PLAN.md §4.3 asks for a rope chosen by benchmark.

## Benchmark

`cargo run --release -p quenchlight-buffer --example rope_bench -- 100`

Each candidate gets the same seeded workload:

- a 100 MB synthetic C++/Rust file that includes multi-byte and non-BMP text
- 100,000 random inserts and deletes
- 20,000 single-character keystrokes, each followed by a line lookup
- 1,000,000 line lookups, and 1,000,000 byte-to-UTF-16 conversions

Memory is the live heap measured by a counting allocator. The table shows the best of three
runs on Windows 11 (32-thread PC).

| Rope | Load | Memory | 100k random edits | Keystroke avg / max | 1M line queries | 1M UTF-16 queries |
|---|---:|---:|---:|---:|---:|---:|
| ropey 1.6.1 | 55 ms | 114 MB | 99 ms | 0.33 µs / 6 µs | 622 ms | 544 ms |
| **ropey 2.0.0-beta.1** | 45 ms | 110 MB | **77 ms** | 0.22 µs / **4 µs** | **496 ms** | **358 ms** |
| crop 0.4.3 | **38 ms** | **105 MB** | 100 ms | **0.19 µs** / 13 µs | 688 ms | 438 ms |

All three are far faster than the editor needs: a keystroke costs well under a microsecond,
and a 100 MB file loads in under 60 ms. Speed alone does not decide this.

## Decision

Use **`ropey = "=2.0.0-beta.1"`** (exact pin) as the rope inside `quenchlight-buffer`. No
other crate uses `ropey` directly.

- **Byte-indexed**, like Tree-sitter, so no conversion is needed on the hot path. `ropey` 1.x
  indexes by `char`, which would add a conversion to every edit and query.
- **Line breaks match the LSP.** `LineType::LF_CR` treats LF, CR and CRLF as line breaks,
  exactly as the LSP does. This matters for Windows files and for correct LSP positions.
- **Fastest lookups:** line and UTF-16 queries, the operations rendering and LSP sync repeat
  most often, and the lowest worst-case keystroke time.
- **Already a dependency:** GPUI Kit (ADR 0004) uses the same version, so the binary contains
  one rope, not two.
- **Widely used and maintained:** 374 dependent crates; the repository was updated in
  September 2026.

## Buffer API (`quenchlight-buffer`)

- `Buffer::edit(ranges, Merge)` applies several sorted, non-overlapping replacements
  atomically (multi-cursor), or rejects them all. It returns `Change`s in the exact form
  Tree-sitter's `InputEdit` and LSP incremental sync need.
- Undo and redo work in transactions. `Merge::WithPrevious` joins consecutive typing into one
  step. `TransactionId` lets the editor restore its selections.
- Conversions: offsets ↔ `Point` (row, byte column) ↔ `Utf16Point` (LSP). Out-of-range positions
  clamp as the LSP specifies.
- `version()` increments with every change, for LSP document versions.
- Tests include a randomised comparison against a `String` model covering CR, CRLF,
  multi-byte and non-BMP text, undo and line counts.

## Alternatives considered

| Option | Reason not chosen |
|---|---|
| `crop` 0.4.3 | Fastest load and least memory, but slower lookups, a worse keystroke worst case, and far fewer users (13 dependants). Byte-indexed and strict about character boundaries, so it remains the fallback. |
| `ropey` 1.6.1 | Stable, but char-indexed. |
| Write our own (like Zed's `SumTree`) | Not justified while existing ropes are this far ahead of what the editor needs. |

## Risks

- **Beta API.** `ropey` 2.0 has been in beta since August 2025. Mitigation: an exact pin, and
  the rope stays private to `quenchlight-buffer`, so swapping to `crop` touches one file.
- **Silent clamping.** `ropey` accepts offsets inside a character in some queries, where
  `crop` panics. `Buffer` validates every edit and snaps every query to a character boundary,
  so callers never depend on either behaviour.
