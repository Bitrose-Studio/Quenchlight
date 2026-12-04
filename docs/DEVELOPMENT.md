# Development

## Prerequisites

- [rustup](https://rustup.rs/). The toolchain version is pinned in `rust-toolchain.toml` and
  installed automatically.
- Git.
- **Windows:** Visual Studio Build Tools with the "Desktop development with C++" workload.
- **Linux (Debian/Ubuntu):** a C toolchain and GPUI's system libraries:
  ```sh
  sudo apt-get install -y build-essential pkg-config libxkbcommon-dev libxkbcommon-x11-dev \
    libwayland-dev libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev \
    libvulkan1 mesa-vulkan-drivers
  ```
  Under WSL2, WSLg provides both a Wayland and an X11 display. Build inside the Linux file
  system (for example `~/src/quenchlight`), not under `/mnt/c` or `/mnt/e`: building across
  the Windows file system boundary is much slower.

## Running

- `RUST_LOG=quenchlight=debug,quenchlight_ui=debug` turns on detailed logs, including startup
  timing (`first frame presented elapsed_ms=...`).
- `QUENCHLIGHT_CONFIG_DIR=<dir>` stores the saved layout in `<dir>` instead of the user config
  directory. Use it for tests, or to start from a clean layout.

Language servers are only needed for the languages that use them (ADR 0007). Quenchlight
finds them in this order: an override variable, `PATH`, then the usual install locations.

| Server | Install | Override |
|---|---|---|
| clangd | LLVM, Visual Studio's "C++ Clang tools for Windows" component, or `apt install clangd` | `QUENCHLIGHT_CLANGD` |
| rust-analyzer | `rustup component add rust-analyzer` (in the workspace, for its pinned toolchain) | `QUENCHLIGHT_RUST_ANALYZER` |
| Roslyn | The .NET 10 runtime, plus the `roslyn-language-server.<rid>` package from nuget.org unpacked under `%LOCALAPPDATA%\Quenchlight\tools\roslyn\.store\roslyn-language-server\<version>` (Windows), or `dotnet tool install roslyn-language-server --prerelease --tool-path ~/.dotnet/tools` with the .NET 10 SDK | `QUENCHLIGHT_ROSLYN` (the `Microsoft.CodeAnalysis.LanguageServer` executable) |

Do not point `QUENCHLIGHT_ROSLYN` at the copy inside the VS Code C# extension: its licence
allows it only in VS Code and Visual Studio.

`cargo run --release -p quenchlight-lsp --example lsp_probe` checks all three against the
fixture projects in `tests/fixtures/lsp`.

## Commands

```sh
cargo build                                            # build everything
cargo run                                              # run the desktop app (debug)
cargo run --release                                    # optimised, quick to link
cargo build --profile dist                             # shipped build (thin LTO), slow final link
cargo test --workspace                                 # all tests
cargo fmt --all                                        # format
cargo clippy --workspace --all-targets -- -D warnings  # lint (CI treats warnings as errors)
```

Logging uses `tracing`. Set the level with `RUST_LOG`, for example `RUST_LOG=quenchlight=debug`.

## Workflow

- Work on a branch and open a pull request into `main`. CI must pass.
- Record significant decisions in `docs/decisions/` (copy `0000-template.md`).
- Follow [AGENTS.md](../AGENTS.md), whether the change is written by a person or an agent.
