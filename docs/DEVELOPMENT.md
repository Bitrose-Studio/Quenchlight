# Development

## Prerequisites

- [rustup](https://rustup.rs/). The toolchain version is pinned in `rust-toolchain.toml` and
  installed automatically.
- Git.
- **Windows:** Visual Studio Build Tools with the "Desktop development with C++" workload.
- **Linux:** a C toolchain and the system libraries GPUI needs. These will be listed here once
  POC 1 confirms them.

Language servers and debug adapters (clangd, Roslyn, rust-analyzer, LLDB and others) are only
needed for the integrations that use them. The installation steps will be written during Phase 0.

## Commands

```sh
cargo build                                            # build everything
cargo run                                              # run the desktop app
cargo test --workspace                                 # all tests
cargo fmt --all                                        # format
cargo clippy --workspace --all-targets -- -D warnings  # lint (CI treats warnings as errors)
```

Logging uses `tracing`. Set the level with `RUST_LOG`, for example `RUST_LOG=quenchlight=debug`.

## Workflow

- Work on a branch and open a pull request into `main`. CI must pass.
- Record significant decisions in `docs/decisions/` (copy `0000-template.md`).
- Follow [AGENTS.md](../AGENTS.md), whether the change is written by a person or an agent.
