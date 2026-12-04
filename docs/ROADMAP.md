# Roadmap

Each phase has full tasks and exit criteria in
[DEVELOPMENT_PLAN.md §12](DEVELOPMENT_PLAN.md#12-development-roadmap).

| Phase | Focus | Status |
|---|---|---|
| 0 | Technical validation (five proofs of concept) | **In progress** |
| 1 | IDE foundation: shell, editor, explorer, search, settings | Not started |
| 2 | Language intelligence: clangd, Roslyn, rust-analyzer | Not started |
| 3 | Development tools: build, terminal, Git, DAP, tests | Not started |
| 4 | Game development: Unreal, then Unity and Godot | Not started |
| 5 | AI integration | Not started |
| 6 | Professional product: extensions, installer, release | Not started |

First public milestone: **0.1 Developer Preview** (scope in
[DEVELOPMENT_PLAN.md §13](DEVELOPMENT_PLAN.md#13-suggested-first-meaningful-release-01-developer-preview)).

## Phase 0 — proofs of concept

| POC | Goal | Status |
|---|---|---|
| 1 | Desktop UI: GPUI workbench with persisted layout on Windows and Linux | Done (#2): GPUI accepted (ADR 0004); native-Linux GPU check in #9 |
| 2 | Editor engine: large files, undo/redo, multi-selection, Tree-sitter, latency figures | Done (#3): ropey 2 buffer (ADR 0005), editor model, Tree-sitter with Unreal macro masking, GPUI editor view (ADR 0006) |
| 3 | Language services: one LSP client against clangd, Roslyn and rust-analyzer | Done (#4): process manager, LSP client and sessions, editor integration (diagnostics, completion, go-to-definition), server packages and licences (ADR 0007) |
| 4 | Project model: detect CMake, Cargo, .NET and Unreal; run one build each | Not started |
| 5 | Debugger and performance: DAP adapter matrix; startup and memory baselines | Not started |

**Phase 0 exits** when decision records exist for: UI framework, supported platforms,
language-server packages and versions, debug-adapter installation and licensing, Unreal compile
configuration, dependency licences, and baseline performance figures.

## Done

- Open-source setup: Apache-2.0, NOTICE, DCO-based CONTRIBUTING, Code of Conduct, trademark
  policy, issue/PR templates, cargo-deny licence checks.
- Repository scaffolded: Cargo workspace, crate stubs, CI (fmt, clippy, tests on Windows and
  Linux), agent rules and decision records.
