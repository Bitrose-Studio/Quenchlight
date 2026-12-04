# Quenchlight

**A native Rust IDE for C++, C#, Rust and GDScript, built for game development.**

Quenchlight is a fast, modular desktop IDE for Windows and Linux. It uses existing language
tooling (LSP and DAP) and treats game-engine projects, starting with Unreal Engine, as
first-class workflows. AI features are optional and work with the provider you choose.

> **Status:** pre-alpha, Phase 0 (technical validation). Nothing here is usable as an IDE yet.
> See the [roadmap](docs/ROADMAP.md).

## Goals

- **Fast by design:** you can use the shell and editor before indexing finishes.
- **Native and modular:** Rust throughout, with clear crate boundaries.
- **Established tooling:** clangd, Roslyn and rust-analyzer via LSP; debuggers via DAP.
- **Project-system aware:** CMake, Cargo, .NET/MSBuild, UnrealBuildTool, Unity and Godot.
- **Game development first:** engine builds, logs and editor bridges are part of the core
  workflow.
- **AI optional:** everything works offline, with no AI account.
- **Safe by default:** workspace trust, explicit permissions and reviewable diffs.

## Repository layout

```text
apps/quenchlight/    Desktop binary
crates/quenchlight-* Core libraries (editor, workspace, LSP, DAP, build, ...)
integrations/        Language and engine integrations (C++, C#, Rust, GDScript, Python, Unreal, Unity, Godot)
assets/              Icons, themes and fonts
tests/               Fixtures, integration and performance tests
docs/                Plan, architecture, roadmap and decision records
```

## Building

Requires the Rust toolchain pinned in `rust-toolchain.toml` (installed automatically by
`rustup`).

```sh
cargo build
cargo run
cargo test --workspace
```

See [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) for the full workflow.

## Documentation

| Document | Purpose |
|---|---|
| [Development plan](docs/DEVELOPMENT_PLAN.md) | Product vision, architecture and roadmap in full |
| [Architecture](docs/ARCHITECTURE.md) | System boundaries and crate responsibilities |
| [Roadmap](docs/ROADMAP.md) | Milestones and status |
| [Decisions](docs/decisions/) | Architecture decision records |
| [Known limitations](docs/KNOWN_LIMITATIONS.md) | What does not work yet |
| [Security](docs/SECURITY.md) | Security model and how to report issues |
| [AGENTS.md](AGENTS.md) | Rules for AI coding agents working in this repository |

## Contributing

Contributions are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md) first. Every commit needs a
DCO sign-off (`git commit -s`). Everyone taking part is expected to follow the
[Code of Conduct](CODE_OF_CONDUCT.md).

## AI-assisted development

This product was developed using AI-assisted programming, research and documentation workflows.

All released functionality is reviewed, integrated and tested by humans.

## Licence

Quenchlight is licensed under the [Apache License 2.0](LICENSE); see also [NOTICE](NOTICE).
The Quenchlight name and logo are trademarks of Bitrose Studio and are not covered by the
licence; see [TRADEMARKS.md](TRADEMARKS.md).

---

Quenchlight is a Bitrose Studio project.
