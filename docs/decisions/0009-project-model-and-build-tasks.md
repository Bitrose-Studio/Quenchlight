# 0009 — Project model, build tasks and the Godot language server

- **Status:** proposed for POC 4 (#5)
- **Date:** 2026-12-07

## Context

POC 4 must detect CMake, Cargo, .NET, Unreal and Godot projects, list their targets and modules,
run a basic build for each, and connect to Godot's GDScript language server over TCP
(DEVELOPMENT_PLAN.md §7, §15; issue #5). Project systems are separate from languages (§7): an
Unreal project is C++ built by UnrealBuildTool, and Quenchlight calls each system's own tools
instead of replacing them. Unreal compile flags for clangd are decided in ADR 0008.

## Decision

### Project model (`quenchlight-project-model`)

- One `ProjectProvider` trait: `detect(folder)` looks only at the folder's own entries and runs
  nothing; `load(manifest, options)` may run the project system's tools and is called off the UI
  thread, with a cancel token and a time limit.
- A loaded `Project` has modules, targets, tasks (`ProcessSpec`s labelled Build, Run, Test,
  Clean, Configure, GenerateCompileCommands, OpenEditor), folders to exclude from search, the
  folder with `compile_commands.json` if any, the toolchain found, and warnings for the user.
- A folder can hold several project systems. All are reported, most specific first. The `.sln`
  that Unreal generates is hidden, because UBT builds an Unreal project; a Godot project with a
  C# solution reports both.

| System | How it is read | Toolchain lookup |
|---|---|---|
| Unreal | `.uproject` and `.uplugin` (JSON), `*.Target.cs` type, string-literal dependency lists in `*.Build.cs` | ADR 0008 |
| Godot | `project.godot` and `export_presets.cfg` (Godot's config format): name, main scene, autoloads, presets, engine version from `config/features` | `QUENCHLIGHT_GODOT`, `PATH`, folders named `Godot*` under Program Files and `%LOCALAPPDATA%` (Windows) or `~/.local/bin`, `/opt`, `/usr/bin` (Linux); version from the file name or `--version`; the editor matching the project's `major.minor` is preferred |
| .NET | `.slnx` (XML), `.sln` (text) or a lone project file; `OutputType`, target frameworks, project references, test SDK | `dotnet` on `PATH` |
| Cargo | `cargo metadata --format-version 1 --no-deps` | `cargo` on `PATH` |
| CMake | CMake File API: a `codemodel-v2` query, a configure into `build/`, then the JSON replies | `cmake` on `PATH` |

Providers are modules of one crate for now. ARCHITECTURE.md places providers under
`integrations/`; they move there, behind the extension contracts, when those exist (Phase 6),
and the trait is the seam.

### Running tasks (`quenchlight-build`, `quenchlight-process`)

- `quenchlight_process::run` runs a command to completion: both pipes read line by line
  (invalid UTF-8 replaced, as MSVC may write in the console code page), a cancel token and an
  optional time limit. Cancelling stops the **process tree** (`taskkill /T` on Windows, the
  process group on Unix): stopping `Build.bat` must also stop UBT and the compilers.
- `TaskRun` runs one task on a thread; the UI polls it. Lines are stripped of ANSI escapes
  (Godot colours its output even into a pipe) and matched for compiler messages: MSVC/MSBuild
  (`file(line,col): error C2065: ...`), GCC/Clang (`file:line:col: error: ...`) and the MSVC
  linker (`x.obj : error LNK2019: ...`). Dropping a `TaskRun` cancels it.
- Paths given to tools never carry Windows' `\\?\` prefix (MSBuild fails on it: "The network
  name cannot be found"), and project files are read without a UTF-8 BOM.

### Godot's GDScript language server

The server runs inside the Godot editor and listens on TCP; there is no stdio mode.

- **Quenchlight starts a headless editor per project:**
  `Godot_v4.7.2-stable_win64_console.exe --headless --editor --path <project> --lsp-port <port>`.
  The port is a free loopback port chosen per start, not the editor's default 6005, so it never
  collides with an editor the user has open. On Windows the `_console` executable is used: it
  keeps stdout attached, and killing it also ends the editor it wraps.
- **Attaching** to a running editor is supported (`SessionConfig::attach_port`, default port
  `GODOT_DEFAULT_PORT` = 6005) but was not tested end to end in this POC.
- The socket connects in the background (`quenchlight_lsp::tcp`): the session's reader and
  writer wait for it, so `Session::start` returns at once, as for stdio servers. If the editor
  exits before accepting, the connection fails and the normal crash and restart path runs.
- Godot writes file URIs with an encoded drive colon (`file:///E%3A/...`); the session decodes
  them. Push diagnostics are reported under the path the caller opened the file with, as pull
  diagnostics already were.

## Measurements

Windows 11, release build. Fixtures in `tests/fixtures/project`
(`cargo run --release -p quenchlight-build --example project_probe -- --build`).

| Fixture | Load | Build task | Build |
|---|---:|---|---:|
| CMake (Visual Studio 17 2022 generator, CMake 4.4.4) | 2.8 s first configure, 165 ms after | `cmake --build build --config Debug` | 1.0 s |
| Cargo workspace (2 packages) | 103 ms | `cargo build --workspace` | 0.5 s |
| .NET solution (2 projects, SDK 9.0.317) | 16 ms | `dotnet build Fixture.sln` | 4.2 s |
| Unreal (UE 5.8.4) | 24 to 55 ms | UBT, editor target | 68.4 s |
| Godot 4.7.2 | 70 ms | `--headless --import`, then running the project headless | 2.7 s, 0.2 s |

GDScript server (`cargo run --release -p quenchlight-lsp --example lsp_probe -- godot`, same
scenario as ADR 0007):

| Ready | First diagnostics | Definition | Completion (items) | Kill to diagnostics again | Fix to clean | Memory |
|---:|---:|---:|---:|---:|---:|---:|
| 2.5 s | 2.5 s | 4 to 8 ms | 7 ms (66) | 2.1 to 2.8 s | 10 ms | 605 MB |

Ready is almost all editor start-up: the TCP connection succeeds after about 2.4 s. Memory is
the whole headless editor. Cancellation is not observable: Godot answers before the cancel
arrives.

## Alternatives considered

- **CMake:** parsing `CMakeLists.txt` cannot work (it is a program); `cmake-server` was removed
  in CMake 3.20. The File API is CMake's supported interface for IDEs.
- **Cargo:** parsing `Cargo.toml` needs a TOML dependency and misses workspace globs and
  inheritance; `cargo metadata` is authoritative and fast with `--no-deps`.
- **.NET:** evaluating MSBuild (`dotnet msbuild -getProperty`, or the Roslyn server's project
  system) is exact but takes seconds and needs the SDK; reading the files is instant and enough
  for the tree. Roslyn and `dotnet build` stay the authority.
- **Godot:** the default port 6005 is simple but collides with an open editor and with two
  projects at once. Attaching only to the user's editor would leave Quenchlight without GDScript
  support unless Godot is open.

## Consequences

- Opening a folder shows its projects in well under a second, except CMake, whose configure
  runs first.
- The Visual Studio generator writes no `compile_commands.json`; such CMake projects get no
  clangd flags. The project shows a warning; choosing the generator (Ninja) comes with settings.
- A headless Godot editor costs about 600 MB and 2.5 s per project, and writes the project's
  `.godot` import cache. Attaching to the user's editor avoids both and should be tried first in
  Phase 2, once it is tested.
- Only Godot 4.7.2 was tested. `--lsp-port`, `--headless` and `--import` are in its help; older
  4.x versions need a check before they are listed as supported.
- Linux was not run for this POC: the same code paths exist (process groups, `Build.sh`, Linux
  Godot names) and need a run on Linux.
