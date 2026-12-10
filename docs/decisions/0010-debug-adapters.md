# 0010 — Debug adapters

- **Status:** proposed for POC 5 (#6)
- **Date:** 2026-12-10

## Context

POC 5 must connect at least one Debug Adapter Protocol (DAP) adapter on Windows and Linux and
test an adapter matrix for C++, C# and Rust (DEVELOPMENT_PLAN.md §6.2, §15). Phase 0 also has to
record how adapters are installed and whether Quenchlight may use and distribute them. GDScript
and Python are included so the matrix covers every built-in language. macOS comes later.

Constraints:

- Adapters stay separate processes behind one DAP client (§6). Nothing is linked into
  Quenchlight, and no GPL code is copied (AGENTS.md rule 11).
- Licences must allow use outside the vendor's own IDE. Redistribution only matters if we
  bundle or mirror a binary.
- Windows game developers mostly build C++ with MSVC (PDB debug information). Unreal is the main
  case, and its toolchain is MSVC.

## Decision

### Adapters

| Language | Windows | Linux | How Quenchlight gets it | Licence |
|---|---|---|---|---|
| C, C++ | **lldb-dap** (LLVM 22 or newer recommended) | **lldb-dap**; **GDB** (`gdb -i=dap`, GDB 14 or newer) as a second adapter | The user's LLVM or distribution packages. Not bundled in Phase 0. | Apache-2.0 WITH LLVM-exception (lldb-dap); GPL-3.0-or-later (GDB, only started as a separate program) |
| Rust | **lldb-dap** if one is found, otherwise **CodeLLDB** downloaded on demand (pending the Windows measurement) | **lldb-dap**, or GDB | lldb-dap as for C++. CodeLLDB `v1.12.3` (bundles LLDB 22.1.8) downloaded from GitHub releases into a per-user tools folder, pinned version and SHA-256. | MIT (CodeLLDB); LLVM licence for its bundled LLDB |
| C# (.NET) | **netcoredbg** | **netcoredbg** | Downloaded on demand: `3.2.0-1092` from GitHub releases, pinned with SHA-256. | MIT |
| GDScript | **Godot editor's built-in adapter**, TCP `127.0.0.1:6006` | Same | Part of the Godot editor; the user's Godot 4.x must be running with the project open. | MIT (Godot) |
| Python | **debugpy** | **debugpy** | Installed into the user's interpreter or virtual environment (`pip install debugpy`); Quenchlight may offer to run that command. Not bundled. | MIT; vendors pydevd under EPL (see below) |

Overrides, as for language servers: `QUENCHLIGHT_LLDB_DAP`, `QUENCHLIGHT_CODELLDB`,
`QUENCHLIGHT_GDB`, `QUENCHLIGHT_NETCOREDBG`, plus a per-launch `adapter` setting.

lldb-dap discovery order: override, `PATH` (`lldb-dap`, then the highest `lldb-dap-N`),
`/usr/lib/llvm-N/bin` (Debian and Ubuntu), `C:\Program Files\LLVM\bin`. Whether the Visual
Studio LLVM component ships `lldb-dap` has not been checked.

### Client

`quenchlight-debugger` starts adapters through `quenchlight-process` and reads and writes
messages with the `Content-Length` framing that LSP uses. That framing moved from
`quenchlight-lsp` to `quenchlight-process::framing` so both clients share it (ADR 0007 listed it
under `quenchlight-lsp`). DAP is not JSON-RPC (`seq`, `request_seq` and `success` instead of ids
and error objects), so the connection itself is separate from the LSP one, with the same reader
and writer threads; the duplication is deliberate until a shared helper is worth it.

POC 5 builds `client` (connection, request correlation, timeouts, cancel), `model` (a small
hand-written subset of the DAP types, no DAP types crate), `session` (start-up sequence,
stepping, inspection, disconnect then kill) and `adapter` (finding lldb-dap). Adapters are not
restarted after a crash, unlike language servers: a debug session cannot resume, so the user
starts a new one.

What POC 5 does not do yet, and must before a debugger UI:

- **The session blocks.** Each call waits up to its timeout, so it must run off the UI thread,
  and a long `wait_stopped` cannot be interrupted by `pause` or `disconnect`. ADR 0007's model
  (non-blocking requests, `PendingRequest::try_take`, `Session::poll` from the UI timer) is the
  target.
- **Reverse requests are refused.** `runInTerminal` and `startDebugging` get a failed response
  and the client says it does not support them. Answering them is follow-up work.

Transports: stdio (lldb-dap, CodeLLDB, GDB, netcoredbg `--interpreter=vscode`,
`python -m debugpy.adapter`) and TCP (Godot; debugpy attach to a `debugpy.listen()` process).
POC 5 implements stdio only.

### Not used: Microsoft's debuggers

vsdbg, the cpptools debug binaries (`OpenDebugAD7` and the `cppvsdbg` engine) and the Visual
Studio debugger are licensed only for Microsoft products. The C/C++ extension's runtime licence
(`RuntimeLicenses/cpptools-LICENSE.txt` and `vsdbg-LICENSE.txt`) says: "You may install and use
any number of copies of the software only with Microsoft Visual Studio, Visual Studio for Mac,
Visual Studio Code, Azure DevOps, Team Foundation Server, and successor Microsoft products and
services", and forbids sharing, publishing or distributing it. The C# extension's licence is
similar ("only … with Visual Studio Code, Visual Studio or Xamarin Studio"). Quenchlight must not
start these binaries, even if the user has them installed.

Microsoft's open-source MIEngine (MIT) is the source of `OpenDebugAD7`, but it drives GDB or
LLDB through the MI protocol, so building it ourselves gains nothing on PDB.

**What Windows MSVC C++ users lose** compared with the Visual Studio debugger (the LLDB side is
from LLVM release notes and the CodeLLDB wiki, not yet measured by us):

- **Natvis.** LLDB does not read `.natvis` files. Unreal's `Unreal.natvis` and the Natvis files
  that rustc embeds in PDBs are not used. LLVM 22 added built-in formatters for many MSVC STL
  types. Epic ships LLDB formatters for Unreal types (`Engine/Extras/LLDBDataFormatters/`, present
  in UE 5.8), written for macOS; whether they work on MSVC PDB builds is not known.
- **PDB maturity.** LLVM 22 made LLDB's own PDB reader the default; LLVM 23 added symbol-server
  support. The CodeLLDB wiki still says PDB support "is still less complete than DWARF and may
  exhibit bugs, including occasional debugger crashes", and that Rust enums are not fully decoded
  from PDB.
- **Edit and Continue**, mixed managed/native debugging and Visual Studio's polish around
  optimised code. (Unreal Live Coding is separate and unaffected.)

## Measured on Windows

Measured 2026-12-10 with `cargo run -p quenchlight-debugger --example dap_probe` on Windows 11
(the 32-thread PC from ADR 0007). Adapter: `lldb-dap.exe` 18.1.8 from
`clang+llvm-18.1.8-x86_64-pc-windows-msvc`. The probe starts the adapter, launches the program
with one line breakpoint, reads threads, stack, scopes and locals, steps over, continues to the
exit and disconnects. A second session kills the adapter at the breakpoint.

| Scenario | Start → launched, breakpoint set | Breakpoint hit | Stack | Locals | Step over | Exit |
|---|---:|---|---|---|---|---|
| Rust fixture (`x86_64-pc-windows-msvc`, dev profile), break in `fixture_core::greet` | 567 ms | yes, verified | 20 frames, correct files and lines into `std` | `name: &str` shows a type hash (`6fc9dd7d… @ 0x…`), not the string | yes | code 0 |
| C++ fixture (MSVC 2022, CMake Debug), break in `greet` | 591 ms | yes, verified | 8 frames, through `main.cpp` into the CRT | `const std::string& name` shows a raw address | yes, back into `main` | code 0 |

Findings:

- **Python 3.10 exactly.** lldb and lldb-dap 18.1.8 do not start without `python310.dll`
  (exit `0xC0000135`, DLL not found). The probe used a copy of that DLL with a matching
  `PYTHONHOME`. LLVM 23 relaxes this to any Python 3.8+ on `PATH`.
- **Native PDB reader needed.** With LLDB's default (DIA) reader, line breakpoints in MSVC C++ and
  Rust never resolve and the program runs to the end. `LLDB_USE_NATIVE_PDB_READER=1` fixes it;
  `AdapterKind::LldbDap` sets it on Windows unless the user set it. LLVM 22 makes it the default.
- **Values are unreadable.** LLDB 18 has no Rust plugin ("Inspection of frame variables will be
  limited") and no MSVC STL formatters, so strings show as hashes or addresses. Stepping, stacks
  and breakpoints are fine; inspection is not good enough to ship on 18.
- **One line, several locations.** `lib.rs:2` (a `format!` call) resolves to two code locations,
  so step over and continue stop at it again. The UI must treat repeated stops as normal.
- **lldb-dap crashes on exit.** Every session ends with the adapter exiting `0xC0000374` (heap
  corruption) after it has answered `disconnect`. The session tolerates it; the UI must not report
  it as a debugger crash.
- **No orphans on Windows.** Killing lldb-dap at a breakpoint ends the debuggee too (Windows ends
  a debugged process when its debugger exits).
- **Not measured yet:** clang-cl builds, the Unreal copy (UE 5.8), Epic's LLDB formatters, LLVM
  22/23, memory use, and everything on Linux.

Linux, netcoredbg, Godot and debugpy measurements are still to do.

## Evidence

Checked 2026-12-10.

| Adapter | Version | Platforms | Source |
|---|---|---|---|
| lldb-dap | LLVM 23.1.7 (2 December 2026) latest; 18.1.8 on the test machine | Windows x64 and ARM64 `.msi` and `clang+llvm` archives; Linux | [LLVM releases](https://github.com/llvm/llvm-project/releases), [lldb-dap docs](https://lldb.llvm.org/use/lldbdap.html) ("`LLVM-{version}-{operating_system}.tar.xz` archives include a prebuilt binary") |
| lldb-dap on Windows | LLVM 22: native PDB reader default, MSVC STL formatters. LLVM 23: PDB symbol servers, `lldb-server.exe` launches the debuggee, "Any Python 3.8+ on the `PATH` works" | | [LLVM 22.1.0 notes](https://releases.llvm.org/22.1.0/docs/ReleaseNotes.html), [LLVM 23.1.0 notes](https://releases.llvm.org/23.1.0/docs/ReleaseNotes.html), [Python DLL lookup for lldb-dap, PR #179306](https://lists.llvm.org/pipermail/lldb-commits/Week-of-Mon-20260202/160652.html) |
| lldb-dap on Ubuntu | 24.04: `lldb-18` (18.1.3) contains `/usr/bin/lldb-dap-18`. 26.04: `lldb-18` … `lldb-22`, and `lldb` provides `/usr/bin/lldb-dap` | | [noble lldb-18 file list](https://packages.ubuntu.com/noble/amd64/lldb-18/filelist), [resolute contents search](https://packages.ubuntu.com/search?keywords=lldb-dap&searchon=contents&suite=resolute&arch=amd64) |
| GitHub runners | `ubuntu-latest` = Ubuntu 26.04 (image 20261129.15.1): clang 20.1.8, 21.1.8, 22.1.2; lldb, lldb-dap and gdb are not listed, so CI must `apt-get install` them | | [runner-images](https://github.com/actions/runner-images), [Ubuntu 26.04 readme](https://github.com/actions/runner-images/blob/main/images/ubuntu/Ubuntu2604-Readme.md) |
| CodeLLDB | v1.12.3 (23 August 2026), bundles LLDB 22.1.8; `.vsix` per platform (win32-x64 56 MB, linux-x64 53 MB) | Windows 10/11 x64; Linux glibc 2.18+ x64, arm64, armhf | [repo](https://github.com/vadimcn/codelldb), [MIT licence](https://github.com/vadimcn/codelldb/blob/master/LICENSE), [CHANGELOG](https://github.com/vadimcn/codelldb/blob/master/CHANGELOG.md), [Windows wiki](https://github.com/vadimcn/codelldb/wiki/Windows) |
| GDB DAP | 18.1 (25 September 2026) latest; Ubuntu 24.04 15.0.50, 26.04 17.1. DAP since GDB 14; "requires that GDB be built with Python scripting enabled" | Linux. Windows builds are MinGW and read DWARF, not PDB | [GDB news](https://www.sourceware.org/gdb/news/), [GDB DAP manual](https://sourceware.org/gdb/current/onlinedocs/gdb.html/Debug-Adapter-Protocol.html), `gdb/NEWS` |
| netcoredbg | 3.2.0-1092 (25 June 2026); previous 3.1.3-1062 (December 2025) | `win64.zip` (3.4 MB), `linux-amd64`, `linux-arm64`, `osx-arm64` | [repo](https://github.com/Samsung/netcoredbg), [releases](https://github.com/Samsung/netcoredbg/releases) |
| Godot DAP | Godot 4.x; default port 6006 (LSP 6005), Editor Settings → Network → Debug Adapter | Windows, Linux | [Godot docs: external editor](https://docs.godotengine.org/en/4.7/tutorials/editor/external_editor.html) |
| debugpy | 1.8.22 (15 September 2026), Python ≥ 3.10; vendors pydevd with `LICENSE-EPL` | All | [PyPI](https://pypi.org/project/debugpy/), [repo](https://github.com/microsoft/debugpy) |
| Microsoft licences | cpptools and vsdbg runtime terms; C# extension terms | | [cpptools RuntimeLicenses](https://github.com/microsoft/vscode-cpptools/tree/main/RuntimeLicenses), [C# extension licence](https://github.com/dotnet/vscode-csharp/blob/main/RuntimeLicenses/license.txt) |

Prior art: Zed downloads the CodeLLDB `.vsix` from GitHub releases and starts
`extension/adapter/codelldb` itself; nvim-dap documents lldb-dap, `gdb --interpreter=dap`,
netcoredbg `--interpreter=vscode`, debugpy and Godot (`127.0.0.1:6006`).

## Alternatives considered

| Option | Reason not chosen |
|---|---|
| vsdbg / cpptools `OpenDebugAD7` / Visual Studio debugger | Licence limits use to Microsoft products and forbids distribution (see above). |
| GDB as the main C++ adapter | No PDB, so no MSVC debugging on Windows. Kept as a second adapter on Linux, where it is mature for GCC builds and understands Rust natively. |
| CodeLLDB as the only native adapter | Its standalone use is not a documented interface (the manual covers VS Code only), and it is one maintainer's project. Kept for Rust when no lldb-dap exists, because it bundles LLDB and Rust users rarely install LLVM. |
| Bundling LLVM's lldb-dap | Allowed by the licence, but the Windows LLVM package is large and lldb-dap needs a Python on `PATH`. Revisit with the installer (Phase 6). |
| Own adapter over the Windows debug engine (`dbgeng.dll`), or [dap-dbgeng](https://github.com/svnscha/dap-dbgeng) (MIT, C++, started June 2026) | The only route to PDB debugging with Natvis without Microsoft's IDE licence. Too large for Phase 0, and the redistribution terms of Debugging Tools for Windows are not checked. Spike after POC 5 if the lldb-dap measurement on MSVC builds is poor. |
| Own adapter on top of LLDB's SB API | Duplicates lldb-dap, which LLVM maintains. |
| SharpDbg ([MattParkerDev/sharpdbg](https://github.com/MattParkerDev/sharpdbg), MIT, started December 2025) for C# | Young. Watch it as a netcoredbg replacement. |
| RAD Debugger (Epic Games, MIT) | Strong on PDB, but a standalone Windows GUI with no DAP. Could be an "open in external debugger" action. |

**GDB's licence.** Quenchlight only starts the user's `gdb` and talks DAP over its stdin and
stdout; no GDB code is copied or linked. The GPL FAQ treats pipes and sockets as communication
between separate programs (the "mere aggregation" entry), so this is acceptable. Bundling GDB
would add source-offer duties; we do not.

**debugpy's EPL part.** Installing debugpy into the user's environment needs nothing from us.
If we ever bundle it, the EPL notice and source-availability terms for pydevd apply.

## Consequences

- Windows C++ and Rust debugging depends on LLDB's PDB support. The first release must say so
  plainly, and the measurement above decides whether that is good enough for Unreal.
- Two native adapters on Linux (lldb-dap, GDB) and up to two on Windows (lldb-dap, CodeLLDB)
  mean per-adapter launch settings, but one client.
- Downloads (CodeLLDB, netcoredbg) need a tools folder, pinned versions with SHA-256, an update
  path and the notices of what we fetch. The same mechanism serves Roslyn (ADR 0007).
- Godot debugging only works while the editor runs; Quenchlight should start it or tell the user
  (ADR 0009 already finds the editor).
- C# inside Godot (.NET hosted by the Godot process) and Python inside the Unreal Editor need
  attach flows, not launch.
- The Linux CI job must install `lldb-22` (or `lldb`) and `gdb` before DAP integration tests.

## Risks and follow-up

- **lldb-dap on Windows needs Python.** 18.1.8 will not start without `python310.dll`
  (measured); LLVM 23 accepts any Python 3.8+ on `PATH`. Detect it and explain.
- **Re-measure on LLVM 22 or 23** before choosing between lldb-dap and CodeLLDB for Rust: 18.1.8
  shows neither Rust nor MSVC STL values.
- **Unreal types without Natvis.** Test Epic's LLDB formatters on a PDB build; if they fail,
  consider our own formatters or the dbgeng route.
- **netcoredbg cadence.** One release a year recently (3.1.3 December 2025, 3.2.0 June 2026). Test
  .NET 9 (our fixture), .NET 10 and Godot's .NET; it does not debug Mono, so Unity needs another
  adapter (Phase 4).
- **CodeLLDB outside VS Code** may break between releases; pin and test each update.
- **Launch errors and cleanup.** If an adapter rejects `launch` without sending `initialized`,
  the session reports a timeout instead of the adapter's error. Killing or dropping a session
  kills only the adapter, not the debuggee it started; use the recorded debuggee pid or a job
  object. Output events are kept until read, without a limit.
- **Process trees.** Adapters start debuggees (and `lldb-server.exe` on LLVM 23). On Windows the
  debuggee ended with a killed lldb-dap (measured); on Linux a ptraced debuggee may survive, so
  check there and use a process group if it does.

**Revisit** if lldb-dap is not usable on MSVC builds, if Microsoft relicenses its debugger, if
netcoredbg stops releasing, or when the installer (Phase 6) decides what to bundle.
