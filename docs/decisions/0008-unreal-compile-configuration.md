# 0008 — Unreal compile configuration for clangd

- **Status:** proposed for POC 4 (#5)
- **Date:** 2026-12-07

## Context

clangd needs each file's exact compiler flags (defines, include paths, forced includes, the C++
standard) to understand Unreal code. Unreal's build rules (`*.Build.cs`, `*.Target.cs`) are C#
programs that UnrealBuildTool (UBT) compiles and runs; the flags depend on the engine version,
the target (Editor, Game), the platform and the configuration. Phase 0 has to show a viable way
to give clangd those flags (DEVELOPMENT_PLAN.md §12, "Open and inspect one Unreal project;
validate a strategy for compile configuration").

## Decision

**UBT writes the compilation database. Quenchlight runs it and points clangd at the result.**

For the editor target (or the first target if there is none):

```text
Engine/Build/BatchFiles/Build.bat -Mode=GenerateClangDatabase -Project=<.uproject>
    <Target> Win64 Development -OutputDir=<project folder> -WaitMutex
```

(`Engine/Build/BatchFiles/Linux/Build.sh` and `Linux` on Linux.) This writes
`compile_commands.json` next to the `.uproject`. The language service already picks that folder
as clangd's root (`quenchlight-language`, `roots.rs`). The project model offers it as the task
"Generate compile_commands.json" (`TaskKind::GenerateCompileCommands`).

What the database contains, on UE 5.8.4 for Windows:

- One entry per compiled source file, including UHT's generated `.gen.cpp` files. Headers have
  no entry; clangd uses the flags of a matching source file.
- The compiler is clang-cl from Visual Studio's LLVM tools, even when the project builds with
  MSVC: the mode adds `-Compiler=Clang` unless told otherwise (`GenerateClangDatabase.cs` in
  UBT). The flags are therefore in a form clangd understands.
- The flags are in response files (`@...rsp`) under `Intermediate`, which clangd expands. The
  same command writes them, and it also runs UnrealHeaderTool, so the `*.generated.h` headers
  that every `UCLASS` includes exist afterwards.

Engines are found in the Epic Games Launcher's `LauncherInstalled.dat`, in
`Program Files\Epic Games\UE_*`, in the registry key for source builds
(`HKCU\Software\Epic Games\Unreal Engine\Builds`, matched by the project's `EngineAssociation`
GUID) and in `~/.config/Epic/UnrealEngine/Install.ini` on Linux. When the version the project
asks for is not installed, the project still loads, without tasks, and says which versions were
found.

## Measurements

Windows 11, UE 5.8.4 from the launcher, Visual Studio 2022. The test project is a copy of a
small UE 5.7 project (one runtime module, two targets) moved to 5.8 (`BuildSettingsVersion.V7`,
`IncludeOrderVersion Unreal5_8`), plus Quenchlight's own fixture in
`tests/fixtures/project/unreal`.

| Step | Result |
|---|---|
| Load the project (descriptor, plugins, `Build.cs`, `Target.cs`, engine lookup) | 24 to 55 ms |
| Clang database, first run (includes UHT) | 16.2 s, 8 entries (6 source files, 2 generated) |
| Clang database, again | 2.8 to 3.1 s |
| `clangd --check` on a character `.cpp` with that database (clangd 19.1.5) | 0 errors, about 10 s (preamble build) |
| Build the editor target of the copy | 27.7 s; Quenchlight's fixture: 68.4 s |

The first build of the copy failed at link time: its module uses `FNativeGameplayTag` without
listing `GameplayTags` in `Build.cs`. The dependency list Quenchlight reads from `Build.cs`
showed the gap. With the dependency added (to the copy only), the build succeeded.

## Alternatives considered

- **Evaluate `Build.cs` ourselves.** The rules are C# code with conditions on platform,
  configuration and engine settings. Reproducing UBT means tracking every engine version. Not
  viable. Quenchlight reads only the string-literal dependency lists, to show modules instantly,
  and treats UBT as the authority (DEVELOPMENT_PLAN.md §7.3).
- **Read the flags from generated Visual Studio project files** (`-ProjectFiles`). They carry one
  include path and define set per project, not per file, need a solution generation first, and
  are Windows-only.
- **A hand-written `compile_flags.txt`.** Too coarse for Unreal: per-module API macros, forced
  includes and generated include paths differ by module.
- **UBT's JSON export** (`-Mode=JsonExport`, `JsonExportMode.cs` in UE 5.8). It writes the
  target's binaries and modules (type, directory, rules file, PCH settings, dependency lists)
  and can include the build actions. It is the better source for the module view and may replace
  the `Build.cs` reading in Phase 4. Whether its actions could also stand in for the clang
  database was not evaluated: the database is the format clangd reads directly. UBT also has a
  `-Mode=QueryTargets` that lists targets, which could replace reading `*.Target.cs`.

## Consequences

- clangd gets the same flags UBT compiles with, for any engine version that has the
  clang-database mode (UE 5.x).
- The database is a snapshot. It must be regenerated when a `Build.cs` or `Target.cs`
  changes, a module or plugin is added, or the engine changes. Phase 4 should watch those files
  and regenerate in the background; in POC 4 it is a task the user runs.
- Generating takes seconds and runs UHT, so it is not done on every project open. The first open
  of a project without a database shows the task instead.
- Linux is not measured: there is no Linux engine install here. The Linux paths follow the
  engine's layout and need a check on a Linux machine.
- Projects for a newer engine than installed cannot be built or analysed until the user installs
  it or chooses another engine (`LoadOptions::unreal_engine`, the probe's `--unreal-engine`).
  Choosing one in the UI comes with settings (Phase 1).
