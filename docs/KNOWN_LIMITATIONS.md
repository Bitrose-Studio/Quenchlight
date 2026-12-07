# Known limitations

Quenchlight is in Phase 0. The application opens a prototype workbench; it is not yet usable as
an IDE.

## Workbench (POC 1)

- Tool panels other than Project and Build are placeholders.
- Run and Debug in the toolbar are disabled; Build runs the open project's default build.
- The theme is always dark; there is no settings UI yet.
- The editor cannot save files yet. Saving and autosave come in Phase 1. Until then,
  rust-analyzer only checks what is on disk with `cargo check`.
- The layout is saved per user, not per project.
- Verified on Windows 11 and on Linux under WSL2 (Wayland and X11). Under WSL, rendering runs
  on the CPU (llvmpipe); GPU rendering on native Linux has not been measured yet.

## Editor (POC 2)

- Files open from the command line (`quenchlight <file>...`); there is no open dialog or file
  tree yet. Nothing is saved: edits stay in memory.
- Syntax highlighting covers Rust, C++ and C#. Files over 4 MB open without highlighting,
  because parsing runs on the UI thread (ADR 0006).
- C++ is parsed without a preprocessor. Unreal export and reflection macros are recognised, but
  other macros, and code in disabled `#if` branches, can still produce small regions of wrong
  highlighting. Semantic highlighting arrives with clangd (POC 3).
- No soft wrap, folding, find/replace, scroll bar or double-click word selection. Movement and
  Backspace work on Unicode scalar values, not grapheme clusters, so a combined emoji or an
  accented letter written as two code points takes two key presses.
- IME composition is inserted into the buffer, so each composition update is its own undo step.
- Key bindings are fixed (Ctrl on Windows and Linux, Cmd on macOS). Add cursor: Alt+click,
  Ctrl+Alt+Up/Down or Alt+Shift+Up/Down.

## Language servers (POC 3)

- Quenchlight does not install language servers yet; it uses what is installed (see
  DEVELOPMENT.md). The Roslyn server needs the .NET 10 runtime and a restored project
  (`dotnet restore`).
- clangd needs `compile_commands.json` or `compile_flags.txt` to understand a project. For an
  Unreal project, run "Generate compile_commands.json" in the Project panel (ADR 0008); it is
  not regenerated automatically when build rules change.
- Diagnostics are kept only for open files. Child processes a server starts (Roslyn's build
  hosts) are not stopped with it.
- Only diagnostics, completion and go-to-definition are wired; hover, references, rename,
  formatting and code actions come in Phase 2. There is no Problems list yet: the message for
  the cursor line shows at the bottom of the editor.
- Completion inserts plain text: snippet placeholders are dropped, and additional edits (such as
  an added `use` or `#include`) are not applied.
- rust-analyzer reports `cargo check` errors when a file is saved; until then an error fixed in
  the editor stays underlined.
- Go-to-definition opens files read from disk; it does not yet open files inside a toolchain
  or SDK read-only.

## Projects and builds (POC 4)

- One project folder per window, given on the command line (`quenchlight <folder>`). There is
  no open-folder dialog, file tree or project switching yet.
- The Project panel shows up to eight task buttons per project; the rest (per-target builds in
  large projects) are only in the project model. Run and Debug in the toolbar stay disabled.
- Build output keeps the last 5,000 lines and shows the newest 400. Compiler messages are
  counted but not yet listed in Problems or linked to the file. rustc and Godot messages, which
  put the location on a later line, are not recognised.
- Clicking Build in the app was not checked by an automated test (the test machine refused
  synthetic input); the task runner itself is tested and was run against every fixture.
- Unreal: module dependencies come from string literals in `*.Build.cs`; names computed in code
  are missing. A project for an engine version that is not installed loads without build tasks;
  there is no setting yet to pick another engine. Unreal on Linux is not tested.
- CMake: the project is configured into `build/` when it is opened. With the Visual Studio
  generator (the Windows default) there is no `compile_commands.json`, so clangd has no flags;
  use Ninja. Multi-config generators build the first configuration (Debug).
- .NET: solution and project files are read directly, so MSBuild conditions and imported
  properties are not evaluated. Solution folders are not shown.
- Godot: Quenchlight starts a headless Godot editor per project for GDScript (about 600 MB and
  2.5 s); attaching to an editor the user has open is implemented but untested. Only Godot
  4.7.2 was tested. GDScript files have no syntax highlighting yet. The Godot tasks import and
  run the project; exporting needs export templates installed.
- Nothing in POC 4 was run on Linux; the code paths exist (process groups, `Build.sh`, Linux
  Godot names) and need a check there.

Add an entry here whenever a feature ships with a known gap, giving the platform, language or
project type it affects.
