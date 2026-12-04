# 0006 — Editor engine and syntax highlighting

- **Status:** accepted for POC 2 (#3)
- **Date:** 2026-12-03

## Context

POC 2 must show that the editor stays responsive on real files: multi-cursor editing, undo and
redo, Tree-sitter highlighting, and measured latency (DEVELOPMENT_PLAN.md §4.3 and §11). The
text buffer is decided in ADR 0005. This record covers what sits on top of it.

## Decision

Three crates, each independent of the UI framework except the last:

| Crate | Role |
|---|---|
| `quenchlight-editor` | Editor model: selections and editing commands over a `Buffer` |
| `quenchlight-syntax` | Tree-sitter parsing and highlighting, with Unreal macro masking |
| `quenchlight-ui` (`code_editor.rs`) | The GPUI view: drawing, input, IME, scrolling, timing |

### Editor model

- Selections are kept sorted, and they merge when they overlap. Every command applies at every
  cursor, and the whole command is one atomic `Buffer::edit`.
- Consecutive typing is one undo step. A line break, a movement or a click ends the step. Undo
  and redo restore the selections as well as the text.
- CRLF counts as one character for Backspace, Delete and movement. Enter inserts the file's own
  line ending and copies the current indentation.
- Vertical movement remembers its goal column, counted in characters.
- Copying from N cursors and pasting at N cursors puts one line back at each cursor.
- The model reports the buffer `Change`s it makes, so syntax and (in POC 3) the LSP stay in
  sync without diffing.

### Syntax

- Tree-sitter 0.27 with the official Rust, C++ (C++ query + the C query it extends) and C#
  grammars. The tree is updated incrementally from the editor's changes, and the parser reads
  the rope chunk by chunk without copying.
- Highlighting runs only for the visible byte range and yields theme-independent
  `HighlightKind`s. The UI maps those to colours.
- **Unreal macro masking.** Tree-sitter's C++ grammar does not expand macros. One export macro
  (`class ENGINE_API AActor`) makes all of `Actor.h` a single error node: highlighting fails and
  every keystroke re-parses the whole file. For C++, the parser therefore reads a copy of the
  text in which `*_API`, the reflection macros (`UCLASS(...)`, `UPROPERTY(...)`,
  `GENERATED_BODY()` and so on) and `DECLARE_*(...)` are replaced with spaces. Every byte keeps
  its offset, so the tree needs no translation. Masked ranges are highlighted as attributes.
  When an edit changes what is masked (for example typing the `)` that closes a `UPROPERTY(`),
  that text is invalidated too. A test types a macro one character at a time and compares the
  tree with a fresh parse after every keystroke.

### View

- A custom GPUI element. It shapes, highlights and paints only the visible lines, so frame cost
  depends on the window size, not the file size. Tabs are expanded for display, and a
  byte-to-display map keeps hit testing and cursor placement exact.
- IME through GPUI's `EntityInputHandler`, which uses whole-document UTF-16 offsets
  (`Buffer::offset_to_utf16_index`). Composition text is inserted into the buffer and
  underlined, as Zed does.
- The view measures itself (see below) and logs under the `quenchlight::perf` target.

## Measurements

Windows 11, 32-thread PC, 59 Hz display, `--release` build. Files are from Unreal Engine 5.8,
read-only, and from a large Rust source file. "×10" is the file repeated ten times.

### Syntax (`cargo run --release -p quenchlight-syntax --example syntax_bench -- --repeat 10 <files>`)

Typing means 200 single-character edits in the middle of the file, each followed by an
incremental re-parse.

| File | Size | Lines | Full parse | Keystroke + re-parse avg / max | Highlight 60 lines |
|---|---:|---:|---:|---:|---:|
| Actor.h (C++), no masking | 0.3 MB | 5,078 | 96 ms | 89 / 121 ms | — (whole file is an error) |
| **Actor.h (C++), masked** | 0.3 MB | 5,078 | **14 ms** | **2.9 / 4.1 ms** | 0.1 ms |
| Actor.h ×10, masked | 2.6 MB | 50,771 | 137 ms | 6.5 / 8.6 ms | 0.04 ms |
| MaterialExpressions.cpp | 0.8 MB | 23,656 | 89 ms | 3.7 / 4.6 ms | 1.4 ms |
| MaterialExpressions.cpp ×10 | 7.8 MB | 236,551 | 888 ms | 44 / 49 ms | 0.1 ms |
| UEBuildTarget.cs (C#) | 0.3 MB | 7,116 | 54 ms | 1.2 / 1.5 ms | 2.5 ms |
| UEBuildTarget.cs ×10 | 2.9 MB | 71,151 | 544 ms | 0.1 / 0.2 ms | 0.2 ms |
| state.rs (Rust) | 0.6 MB | 14,478 | 81 ms | 0.6 / 1.5 ms | 1.3 ms |
| state.rs ×10 | 5.8 MB | 144,771 | 811 ms | 0.6 / 1.7 ms | 0.3 ms |

With masking, `Actor.h` has 20 small error regions (187 bytes, mostly `std::memory_order`
expressions the grammar mis-parses) instead of one error covering the file.

C++ re-parse time grows with file size where Rust and C# do not. Two costs cause this: the mask
is rebuilt over the whole file on every edit, and the remaining error regions make Tree-sitter
re-read more text. Both can be fixed (see Follow-up).

### In the application

Each run opened one file, paged to its middle, typed 400 characters and scrolled 200 wheel
steps, all driven by synthetic input. "Input to paint" runs from the input event handler to the
end of the next paint, so it includes waiting for the next frame (on average half a frame at
59 Hz). It does not include the OS input queue or display scan-out.

| File | Input to paint avg / max | Frame build + paint avg / max | Memory |
|---|---:|---:|---:|
| Actor.h | 10 / 20 ms | 0.9 / 1.8 ms | 60 MB |
| MaterialExpressions.cpp | 10 / 20 ms | 1.3 / 4.1 ms | 71 MB |
| UEBuildTarget.cs | 10 / 18 ms | 1.5 / 2.8 ms | 64 MB |
| state.rs | 10 / 20 ms | 1.4 / 2.6 ms | 74 MB |

The editor's own work (edit, re-parse, highlight, shape and paint) takes 1–5 ms per keystroke.
The rest is frame pacing. Every input reaches the screen at the next frame.

## Alternatives considered

| Option | Reason not chosen |
|---|---|
| GPUI Kit's `Editor` component | Fine for POC 1 input tests, but it owns its own text model. The IDE needs its own buffer, selections, change stream and Unreal-aware syntax. |
| `tree-sitter-highlight` crate | Adds an event-stream layer and language injections that are not needed yet. A plain query cursor over the visible range is simpler and fast enough. |
| Preprocessing macros properly (expanding them) | Requires the include graph and the build configuration, which is the language server's job (clangd, POC 3). The mask only hides macros and needs no project knowledge. |
| A fork of the C++ grammar that knows Unreal macros | Has to be maintained across grammar releases. Masking works on the official grammar. |

## Risks and follow-up

- **Parsing on the UI thread.** Fine up to a few MB (C++ re-parse is about 3–7 ms). Larger
  files would stall typing, so syntax is off above 4 MB. Follow-up: parse on a background thread
  against a rope snapshot, and keep showing the previous highlights until the new tree arrives.
- **Whole-file mask rebuild** on every C++ edit. Follow-up: re-mask only the lines around each
  change.
- **The masking list is hand-written.** Unreal macros the list misses still produce local error
  regions (they do not break the whole file). Extend the list as fixtures show gaps (#7).
- **Not yet done:** soft wrap, folding, grapheme-cluster movement (currently Unicode scalar
  values), mouse double-click word selection, a scroll bar, and find/replace.
