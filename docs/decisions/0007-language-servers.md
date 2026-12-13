# 0007 — Language servers and the LSP client

- **Status:** proposed for POC 3 (#4)
- **Date:** 2026-12-04

## Context

POC 3 must show one LSP client working with clangd, the Roslyn Language Server and
rust-analyzer: start-up, document sync, diagnostics, completion, go-to-definition,
cancellation, crash recovery and logs (DEVELOPMENT_PLAN.md §15). Phase 0 also has to record
which server packages and versions are used and whether Quenchlight may distribute them.

## Decision

### Client

Three crates, independent of the UI:

| Crate | Role |
|---|---|
| `quenchlight-process` | Child processes: start without a console window, stderr kept as a bounded log, health, kill, and a restart policy (3 restarts in 180 s, backoff doubling from 0.5 s, then stay down until the user restarts). |
| `quenchlight-lsp` | Framing (moved to `quenchlight-process::framing` in ADR 0010 and re-exported here), a JSON-RPC connection (reader and writer threads, `$/cancelRequest`, answers to server requests), a document mirror, server discovery, and a `Session` per server and workspace. |
| `quenchlight-language` | What the UI calls: finds the server and workspace root for a file (compile database, Cargo workspace, solution), keeps one session per server and root, merges an editor command's changes into one edit, and turns answers into byte ranges. |

- **Never blocks the caller.** Requests return a `PendingRequest` that can be polled, waited on
  with a timeout, or cancelled. `Session::poll` handles everything the server sent.
- **Document mirror.** The session keeps its own copy of each open document. Edits arrive as byte
  ranges; the session converts them to positions against exactly the text the server has, sends
  incremental changes, and reopens every document after a restart.
- **Position encoding** is negotiated: UTF-8 where the server offers it (rust-analyzer), UTF-16
  otherwise (clangd 19, Roslyn).
- **Diagnostics:** push (`publishDiagnostics`) and pull (`textDocument/diagnostic`, which Roslyn
  uses). Pull requests are re-sent after edits and cancelled when stale. The two are stored
  apart and shown together: rust-analyzer pulls its own analysis and pushes `cargo check`
  results, so an empty pull must not erase a pushed error. Stored ranges move with edits until
  the server reports again.
- **Crash recovery:** when the server's output closes without a shutdown, pending requests fail
  with `Disconnected`, diagnostics are cleared, and the restart policy decides when to start it
  again.
- `lsp-types` (MIT) is used to decode responses. Requests are built as JSON, so protocol
  extensions (Roslyn's `solution/open`, `project/open`) need no special types.

### Servers

| Language | Server | Version tested | Licence | How Quenchlight gets it |
|---|---|---|---|---|
| C, C++ | clangd | 19.1.5 (Visual Studio 2022 LLVM tools) | Apache-2.0 WITH LLVM-exception | User's install (PATH, LLVM, Visual Studio). Redistribution is allowed; shipping a pinned clangd is decided with the installer (Phase 6). |
| C# | Roslyn Language Server (`roslyn-language-server` on nuget.org) | 5.13.0-1.26514.10 | MIT (package licence expression) | Planned: downloaded on demand from nuget.org into a per-user tools folder. POC 3 finds a package unpacked there by hand (see DEVELOPMENT.md). Needs the .NET 10 runtime. |
| Rust | rust-analyzer | 1.100.0 (rustup component) | MIT OR Apache-2.0 | The user's toolchain, resolved with `rustup which rust-analyzer` in the workspace so `rust-toolchain.toml` picks the version. |

`QUENCHLIGHT_CLANGD`, `QUENCHLIGHT_ROSLYN` and `QUENCHLIGHT_RUST_ANALYZER` override discovery.

**The Roslyn copy inside the VS Code C# extension is not used.** The extension's licence
(Microsoft Software License Terms, C# Extension for Visual Studio Code) allows use only with
VS Code, Visual Studio or Xamarin Studio and forbids sharing it. The nuget.org package carries
the MIT licence and is the supported way to get the server outside VS Code.

`dotnet tool install roslyn-language-server` needs the .NET 10 SDK (the package's tool settings
format is newer than SDK 9 reads). Quenchlight therefore uses the platform package
(`roslyn-language-server.<rid>`), unpacks it, and starts
`Microsoft.CodeAnalysis.LanguageServer` inside it directly. Starting the package's thin client
would put a relay (and possibly a shared daemon) between Quenchlight and the server, so killing
it would not reliably stop the server.

The same reasoning applies to rust-analyzer: `~/.cargo/bin/rust-analyzer` is a rustup proxy,
and killing it can leave the real server running.

## Measurements

`cargo run --release -p quenchlight-lsp --example lsp_probe`, Windows 11, 32-thread PC, on the
fixture projects in `tests/fixtures/lsp` (one deliberate error, a definition in a second file,
member completion). Warm runs: cargo and NuGet caches filled. “Fix → clean” edits the error
away and saves, as an editor does; the probe then restores the fixture.

| Server | Ready | First diagnostics | Definition | Completion | Cancel | Kill → diagnostics back | Fix → clean | Memory |
|---|---:|---:|---:|---:|---|---:|---:|---:|
| clangd | 31 ms | 73 ms | 0 ms | 21 ms | cancelled | 269 ms | 77 ms | 320 MB |
| Roslyn | 840 ms | 4,183 ms | 44 ms | 143 ms | cancelled | 4,487 ms | 166 ms | 121 MB |
| rust-analyzer | 26 ms | 4,119 ms | 284 ms | 138 ms | cancelled | 3,909 ms | 251 ms | 419 MB |

- Roslyn's first diagnostics wait for the project to load (a design-time build).
  rust-analyzer's wait for `cargo check`; the first ever run on a cold cache took 32 s.
- "Memory" is the server process's private memory at the end of the scenario. Roslyn's build
  host processes are not included.
- The ready time is the server answering `initialize`; the editor stays usable throughout,
  because nothing waits on the server.

### Editor integration

The UI owns one `LanguageHub` (a GPUI entity) that polls the service every 30 ms and
broadcasts diagnostics and “open this location” events; editor views never see a server. In
the editor:

- Diagnostics are wavy underlines (red, yellow, blue, grey by severity); rows with errors get a
  red line number, and the message for the cursor line shows at the bottom of the view.
- Ctrl+Space, or typing `.`, `->` or `::`, opens completion; the list filters as you type and
  Enter or Tab accepts.
- F12 or Ctrl+click (Cmd+click on macOS) goes to the definition, in the same view or in a tab
  (reused if the file is open).
- The status bar shows each server's state, progress and restarts.

Checked by hand on Windows 11 against the three fixtures (underline, completion, definition
into a second file) and by killing clangd while the app ran: it restarted in under a second,
the underlines came back, and the editor kept working.

## Alternatives considered

| Option | Reason not chosen |
|---|---|
| `async-lsp` / `tower-lsp` style async client | Pulls in an async runtime next to GPUI's executor. Two threads per server are cheap, and the session is polled from the UI timer. Revisit if the number of servers grows. |
| `lsp-server` crate (rust-analyzer's transport) | Built for servers; the client side (pending requests, cancellation, restart) would still be ours. The framing is 40 lines. |
| OmniSharp for C# | Superseded by the Roslyn Language Server; Microsoft's C# tooling has moved to Roslyn. |
| Roslyn from the VS Code C# extension | Licence restricts it to VS Code and Visual Studio (see above). |

## Risks and follow-up

- **Roslyn needs .NET 10.** The installer or first-run flow must detect the runtime and explain
  how to install it.
- **Roslyn needs a restored project.** The probe runs `dotnet restore` first. Roslyn can ask the
  client to restore (`workspace/_roslyn_projectNeedsRestore`); handle it with the build system
  in POC 4.
- **Unreal C++** needs `compile_commands.json` from Unreal Build Tool for clangd to understand
  modules and includes. Generating it is part of POC 4 (project model).
- **Child processes of servers** (Roslyn's build hosts) are not killed with the server. Use a
  Windows job object or a Linux process group when the process crate gains platform code.
- **Diagnostics of files that are not open** are dropped for now.
- **Roslyn's version is a prerelease.** Pin the version the installer downloads and record
  updates here.
