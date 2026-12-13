# Roadmap

Each phase has full tasks and exit criteria in
[DEVELOPMENT_PLAN.md §12](DEVELOPMENT_PLAN.md#12-development-roadmap).

| Phase | Focus | Status |
|---|---|---|
| 0 | Technical validation (five proofs of concept) | **In progress** |
| 1 | IDE foundation: shell, editor, explorer, search, settings | Not started |
| 2 | Language intelligence: clangd, Roslyn, rust-analyzer, then GDScript and Python | Not started |
| 3 | Development tools: build, terminal, Git, DAP, tests | Not started |
| 4 | Game development: Unreal, then Unity and Godot | Not started |
| 5 | AI integration | Not started |
| 6 | Professional product: extensions (including language extensions), installer, release | Not started |

Languages: C++, C#, Rust and GDScript are built in, Python follows them, and other languages
come as extensions ([DEVELOPMENT_PLAN.md §5](DEVELOPMENT_PLAN.md#5-language-support)).

First public milestone: **0.1 Developer Preview** (scope in
[DEVELOPMENT_PLAN.md §13](DEVELOPMENT_PLAN.md#13-suggested-first-meaningful-release-01-developer-preview)).

## Phase 0 — proofs of concept

| POC | Goal | Status |
|---|---|---|
| 1 | Desktop UI: GPUI workbench with persisted layout on Windows and Linux | Done (#2): GPUI accepted (ADR 0004); native-Linux GPU check in #9 |
| 2 | Editor engine: large files, undo/redo, multi-selection, Tree-sitter, latency figures | Done (#3): ropey 2 buffer (ADR 0005), editor model, Tree-sitter with Unreal macro masking, GPUI editor view (ADR 0006) |
| 3 | Language services: one LSP client against clangd, Roslyn and rust-analyzer | Done (#4): process manager, LSP client and sessions, editor integration (diagnostics, completion, go-to-definition), server packages and licences (ADR 0007) |
| 4 | Project model: detect CMake, Cargo, .NET, Unreal and Godot; run one build each; connect to Godot's GDScript language server over TCP | Done (#5): project model and providers, task runner, Project and Build panels, Unreal compile configuration through UBT's clang database (ADR 0008), Godot language server over TCP (ADR 0009) |
| 5 | Debugger and performance: DAP adapter matrix; startup and memory baselines | In progress (#6): DAP client and lldb-dap measured on Windows, adapter matrix (ADR 0010, proposed); performance baseline and Linux still to do |

**Phase 0 exits** when decision records exist for: UI framework, supported platforms,
language-server packages and versions, debug-adapter installation and licensing, Unreal compile
configuration, dependency licences, and baseline performance figures.

## Done

- Open-source setup: Apache-2.0, NOTICE, DCO-based CONTRIBUTING, Code of Conduct, trademark
  policy, issue/PR templates, cargo-deny licence checks.
- Repository scaffolded: Cargo workspace, crate stubs, CI (fmt, clippy, tests on Windows and
  Linux), agent rules and decision records.
