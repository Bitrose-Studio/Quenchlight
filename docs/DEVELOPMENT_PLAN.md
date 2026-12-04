# Quenchlight — Rust-Based IDE Development Plan

**Document type:** Product vision, technical architecture and development roadmap  
**Status:** Initial proposal / working document  
**Product name:** Quenchlight (by Bitrose Studio)  
**Primary platforms:** Windows and Linux  
**Core languages:** C++, C#, Rust and GDScript, with Python next; others through extensions  
**Primary specialisation:** Game development and native software engineering

> **Naming note:** *Quenchlight* (quenching is the forging step that hardens steel, a nod to Rust and to robustness; "light" for a lean, fast tool) replaces the working names "Bitrose Forge", "Ferrolith" and "Ironvane", all already in use. The product is published by Bitrose Studio. Preliminary checks on 3 December 2026 found: no trademark containing "QUENCHLIGHT" in the WIPO Global Brand Database (which covers UKIPO, EUIPO and USPTO data among others); no brand or product of that name on Google or Bing; no matches on Steam, itch.io or GitHub; the name free on crates.io, npm and PyPI; and `quenchlight.com` and `quenchlight.dev` unregistered. This is not legal clearance. See [ADR 0002](decisions/0002-product-name.md) and complete formal checks before public branding or commercial release.

---

## 1. Executive summary

Quenchlight is a proposed native desktop IDE written primarily in Rust. Its user experience should take inspiration from the productivity and project awareness of JetBrains Rider, while pursuing a lean startup path, responsive editing and an architecture designed around modern language tooling.

The goal is not to recreate every Rider feature immediately. The goal is to build a maintainable IDE platform that can support several languages and project systems through common interfaces, then add differentiated game-development workflows—especially for Unreal Engine.

### Product principles

1. **Fast by design:** the application shell and editor must become usable before project indexing or language analysis finishes.
2. **Native and modular:** build the desktop application and core services in Rust, with clear crate boundaries and replaceable integrations.
3. **Use established language tooling:** integrate language servers and debugger adapters rather than writing language compilers or debuggers from scratch.
4. **Project-system aware:** understand CMake, Cargo, .NET/MSBuild, Unreal Build Tool, Unity and Godot as distinct project systems.
5. **Game-development first:** treat engine projects, build configurations, logs, assets and editor connections as first-class workflows.
6. **AI is optional and provider-independent:** users should be able to edit, build, test and debug without an AI subscription or network connection.
7. **Safe by default:** workspace trust, explicit command permissions, reviewable diffs and isolated extension capabilities.

### Product positioning

| Area | Direction |
|---|---|
| Platforms | Windows and Linux first; macOS considered later |
| Languages | Built in: C++, C#, Rust and GDScript, then Python. Others through language extensions (section 5) |
| Game engines | Unreal Engine first, then Unity and Godot |
| Project types | CMake, Cargo, .NET, Unreal, Unity, Godot |
| UI | Native Rust desktop workbench |
| Language intelligence | LSP |
| Debugging | DAP, with platform-specific adapters |
| AI | Bring-your-own-provider and local-model support |
| Business model | Free/useful core; optional paid professional capabilities could be considered later |

---

## 2. Product goals and non-goals

### 2.1 Goals

- Provide an editor and project environment that feels productive for professional C++, C#, Rust and GDScript development, with Python for engine and pipeline scripting.
- Make opening, restoring and navigating large projects fast and predictable.
- Offer Rider-style workflows: Search Everywhere, symbol navigation, inspections, refactoring, debugging, run configurations and integrated tools.
- Support engine-specific project understanding rather than treating every game project as a generic source folder.
- Provide a unified interface for build, run, test, debug, Git and terminal operations.
- Integrate AI with project context and user-controlled permissions.
- Keep the architecture extensible without making a marketplace or plugin ecosystem an early dependency.

### 2.2 Non-goals for the first release

- Reimplementing compiler or language analysis for any language.
- Building every language in: languages beyond the built-in set come as extensions.
- Building proprietary compilers or debugger backends.
- Matching every Rider feature or inspection in the first public release.
- Shipping a public extension marketplace before the extension API stabilises.
- Implementing every game-engine integration simultaneously.
- Making autonomous AI agents necessary for normal IDE operation.
- Promising a specific startup or memory figure before benchmarking representative projects.

---

## 3. User experience and workbench design

The interface should borrow the useful interaction patterns of Rider while establishing its own visual identity.

### 3.1 Main workbench layout

| Region | Responsibilities |
|---|---|
| Top toolbar | Project/solution selector, run configuration, build, run, debug and global actions |
| Left tool area | Project explorer, solution view, files, symbols, bookmarks and search |
| Centre | Editor tabs, split editors, previews and diff views |
| Right tool area | AI assistant, documentation, inspections and contextual inspectors |
| Bottom tool area | Terminal, build output, diagnostics, tests, debugger and Git changes |
| Status bar | Branch, active configuration, language-server state, indexing and diagnostics status |

Tool areas should be dockable, hideable and restorable. Layout state must persist between sessions.

### 3.2 Navigation and productivity

Foundational workflows should include:

- Search Everywhere across files, symbols, actions, settings and run configurations.
- Recent files, recent locations and project switching.
- Go to declaration, definition, implementation and type.
- Find usages and references.
- Call hierarchy and type hierarchy where the language server supports them.
- File, text and symbol search.
- Multi-cursor editing, multiple selections and split editors.
- Rename and code actions through LSP.
- Quick documentation and hover information.
- Code formatting and import organisation.
- TODO/FIXME navigation and bookmarks.
- Keymap profiles and fully configurable shortcuts.

### 3.3 Editor capabilities

The editor core should provide:

- Efficient text buffers with a rope or piece-table style representation.
- Undo/redo history, multi-cursor operations and selection management.
- Incremental syntax parsing and highlighting.
- Virtualised visible-line rendering.
- Code folding, line numbers, minimap (optional), line wrapping and whitespace controls.
- Diagnostics, inlay hints, code lens and completion popups.
- Diff rendering and inline change markers.
- Unicode support and correct conversion between UTF-8 byte offsets, UTF-16 LSP positions and editor coordinates.
- Large-file fallback mode where expensive language services and decorations can be reduced.

Do not make Tree-sitter responsible for semantic analysis. It provides syntax structure; language servers provide language-aware semantics.

---

## 4. Technical architecture

### 4.1 High-level architecture

```text
┌──────────────────────────────────────────────────────────┐
│                   Quenchlight Desktop                    │
│             Workbench · Windows · Commands               │
└────────────────────────────┬─────────────────────────────┘
                             │
       ┌─────────────────────┼──────────────────────┐
       │                     │                      │
┌──────▼────────┐   ┌────────▼────────┐   ┌─────────▼─────────┐
│  Editor Core  │   │ Workspace Core  │   │ Development Tools │
│ buffers       │   │ projects        │   │ build / run       │
│ rendering     │   │ files / symbols │   │ terminal / Git    │
│ syntax        │   │ sessions / index│   │ test / debugger   │
└──────┬────────┘   └────────┬────────┘   └─────────┬─────────┘
       │                     │                      │
       └─────────────────────┼──────────────────────┘
                             │
              ┌──────────────▼──────────────┐
              │       Service Layer         │
              │ LSP · DAP · AI · Storage    │
              │ Search · Process · Events   │
              └──────────────┬──────────────┘
                             │
              ┌──────────────▼──────────────┐
              │     Project Integrations    │
              │ CMake · Cargo · MSBuild     │
              │ UBT · Unity · Godot         │
              └──────────────┬──────────────┘
                             │
              ┌──────────────▼──────────────┐
              │     External Tooling        │
              │ clangd · Roslyn · rust-analyzer │
              │ Godot editor · basedpyright │
              │ Debug adapters · Compilers  │
              └─────────────────────────────┘
```

### 4.2 Architectural rules

- The UI must not own project-system logic or speak directly to language servers.
- The editor must remain usable when language servers fail or restart.
- Each external process must have a lifecycle manager, health state, logs, cancellation and restart policy.
- Project discovery, build execution, LSP and DAP should be exposed as services with typed interfaces.
- Long-running operations must be asynchronous and cancellable.
- Workspace state and caches must be recoverable after a crash.
- Engine integrations should be optional adapters rather than hard dependencies of the core application.
- Avoid global mutable state. Use explicit service ownership and message/event boundaries.

### 4.3 Recommended technology stack

| Area | Initial recommendation | Notes |
|---|---|---|
| Language | Rust | Desktop app, services and core |
| UI framework | GPUI proof of concept | Native GPU-accelerated Rust UI; validate platform support and maturity early |
| Text buffer | Rope-based buffer, benchmark candidate crates | Choose after editor prototype; validate memory and edit performance |
| Syntax | Tree-sitter | Incremental parsing and highlighting |
| Language intelligence | LSP client | One client architecture for several languages |
| Debugging | DAP client | One debugger UI across adapters |
| Async runtime | Tokio | Process I/O, background services and tasks |
| Serialization | Serde | Configurations, workspace state and protocol data |
| Storage | SQLite | Settings, session state, metadata and indexes where justified |
| File watching | `notify` or equivalent | Incremental filesystem updates |
| Terminal | PTY abstraction plus terminal renderer | Keep shell and terminal emulation separated |
| Git | Git CLI initially | Reuse system credentials and established Git behaviour; consider library APIs selectively later |
| Search | ripgrep or equivalent | Fast text search |
| Logging | `tracing` | Structured diagnostics across crates and processes |

**GPUI licensing and dependency note:** the published GPUI crate metadata identifies the crate as Apache-2.0. That does not mean the entire Zed application or every Zed component has the same licence. Review each dependency and licence independently, and do not copy GPL-licensed Zed application code into a proprietary distribution. Pin the GPUI version during the prototype and isolate it behind the UI layer so it can be replaced if necessary.

### 4.4 Application startup and service lifecycle

Startup should be staged rather than waiting for the entire project to initialise.

1. Start the application shell and render the workbench.
2. Restore the previous workspace layout, tabs and session metadata.
3. Start project discovery and file watching asynchronously.
4. Start only the language servers needed by the active workspace and file types.
5. Prioritise open files and recently used symbols for initial analysis.
6. Continue indexing and metadata collection in the background.
7. Report progress and service health without blocking editing.

If a language server crashes, Quenchlight should restart it where appropriate and retain basic editing, terminal, build and project browsing functionality.

---

## 5. Language support

The IDE should implement a reusable LSP client and integrate established servers.

Languages come in tiers. Built-in languages ship with Quenchlight and are tested in CI; the
rest arrive as extensions through the same client, so adding a language never needs a core
change.

| Tier | Languages | Why built in |
|---|---|---|
| Built in | C++, C#, Rust | The primary languages: Unreal, Unity and .NET, and Rust projects |
| Built in | GDScript | Godot is a supported project type, and most Godot projects use GDScript |
| Built in, after the first three | Python | Unreal Editor scripting, build and pipeline scripts, Blender tooling |
| Extensions | Everything else | Shader languages (HLSL, GLSL, Godot shaders) are likely first |

### 5.1 C++

**Primary language service:** clangd  
**Build and toolchain support:** CMake, Ninja, MSVC, Clang and GCC as applicable

Required capabilities:

- Diagnostics, completion and hover information.
- Go to definition/declaration and find references.
- Rename and supported code actions.
- Include organisation and formatting integration.
- Correct handling of compiler flags, include directories, defines and target triples.

**Critical requirement:** C++ intelligence depends on accurate compilation context. CMake projects should expose `compile_commands.json` where possible. For other build systems, provide documented import or compilation-database generation paths. Unreal support will require a dedicated strategy for obtaining correct compile configuration; simply opening the source directory is not enough.

### 5.2 C#

**Primary language service:** Microsoft Roslyn Language Server  
**Build system:** .NET SDK and MSBuild

Required capabilities:

- IntelliSense, diagnostics and quick fixes.
- Go to definition, references and symbol search.
- Rename and supported refactorings.
- Formatting and code cleanup where exposed by the tooling.
- Solution and project discovery (`.sln`, `.slnx`, `.csproj`).
- Configuration awareness for target frameworks and project references.

Validate the current Roslyn Language Server distribution, startup requirements, platform support and redistribution terms during Phase 0. Do not assume that every capability or deployment arrangement available to Microsoft tooling is automatically redistributable by this product.

### 5.3 Rust

**Primary language service:** rust-analyzer  
**Build system:** Cargo and rustc

Required capabilities:

- Completion, diagnostics and hover.
- Go to definition and find references.
- Rename, code actions and supported refactorings.
- Formatting through rustfmt.
- Clippy diagnostics where configured.
- Cargo workspace and package discovery.
- Build profiles, test targets and feature configuration.

### 5.4 GDScript

**Primary language service:** the language server built into the Godot editor
**Build system:** Godot (no separate build step)

Required capabilities:

- Diagnostics, completion and hover.
- Go to definition and symbol search.
- Awareness of the project's autoloads, classes and scenes, which only Godot itself has.

How it differs from the other servers:

- **The server is the Godot editor.** It listens on TCP (port 6005 by default in Godot 4), not
  stdio. Quenchlight either connects to a Godot editor the user has open on the project, or
  starts one headless (`godot --headless --editor --path <project> --lsp-port <port>`) and
  manages it like any other server process.
- **The Godot version must match the project.** Find the editor for the project's version
  (`project.godot`) and say clearly in the UI when none is installed.
- **Debugging uses Godot's built-in debug adapter**, also over TCP (section 6.2).

Validate the exact command-line flags, ports and supported Godot 4.x versions in POC 4.

### 5.5 Python

**Primary language service:** basedpyright or Pyright (MIT), with ruff (MIT) for linting and
formatting
**Runtime:** the project's interpreter or virtual environment

Required capabilities:

- Completion, diagnostics, hover and navigation.
- Interpreter and virtual-environment discovery.
- Unreal Editor scripting: use the `unreal.py` stub Unreal generates (Python plugin developer
  mode) so the `unreal` module completes and type-checks.

Never use Pylance: its licence restricts it to Microsoft's own products, the same problem as the
Roslyn build in the VS Code C# extension. Pyright needs Node.js; basedpyright bundles it in its
Python package. Decide which to ship, and how, in a decision record when Phase 2 reaches Python.

### 5.6 Languages as extensions

A language extension declares what a built-in language has in code today:

- File extensions and language ID.
- A Tree-sitter grammar and highlight queries.
- The language-server command (stdio or TCP), its settings and how to find it.
- How to find the workspace root (marker files such as `Cargo.toml` or `project.godot`).

The POC 3 client hard-codes its three servers (`ServerKind`). Before the extension API
stabilises, turn that into a data-driven language registry that the built-in languages use too,
so extensions get exactly the same path.

### 5.7 Language capability model

Do not present unsupported features as if they work uniformly. Each language integration should advertise its capabilities and the UI should adapt accordingly. For example, call hierarchy, inlay hints, semantic tokens, code lens and particular refactorings may vary by server version.

---

## 6. Debugging architecture

Use the Debug Adapter Protocol as the common boundary between the IDE and debugger implementations.

### 6.1 Debugger UI

The shared debugger interface should support:

- Launch and attach configurations.
- Source, function and conditional breakpoints where supported.
- Continue, pause, step into, step over and step out.
- Call stack and thread selection.
- Locals, watches and variable expansion.
- Debug console / expression evaluation where supported.
- Exception and logpoint controls where supported.
- Multiple debug sessions where the adapter supports them.

### 6.2 Adapter strategy

Do not commit to a single adapter for every language and platform before testing. Prototype a support matrix:

| Language | Candidate debugger paths | Validation required |
|---|---|---|
| C++ | LLDB DAP, GDB-compatible adapter, MSVC-compatible debugging path | Windows/Linux support, adapter packaging and licence |
| Rust | LLDB-based adapter, CodeLLDB or platform-supported alternative | Native toolchain compatibility and variable inspection |
| C# | .NET-compatible DAP adapter such as netcoredbg or another supported option | Runtime versions, attach/launch, Windows/Linux and maintenance status |
| GDScript | Godot editor's built-in debug adapter (TCP) | Needs a running Godot editor; versions supported |
| Python | debugpy (MIT) | Interpreter discovery; attaching to Unreal Editor's Python |

The DAP client should own protocol transport, request correlation, session state and UI events. Adapters remain separate processes.

---

## 7. Project systems and game-development integrations

Languages and project systems must be separate concepts. A project written in C++ is not necessarily a CMake project; an Unreal Engine project is a distinct project model with its own build and editor workflows.

### 7.1 Project provider architecture

Each project provider should implement a common interface for:

- Detecting and opening a project.
- Discovering project roots, targets, modules and source files.
- Providing build, clean, run and test tasks.
- Exposing launch/debug configurations.
- Reporting generated and excluded directories.
- Supplying compiler configuration to language services where possible.
- Integrating project-specific logs and metadata.

### 7.2 Initial project support matrix

| Project type | Discovery | Primary build/run tooling |
|---|---|---|
| Generic C++ | CMake files, compilation database | CMake, Ninja, MSBuild or direct tasks |
| C# | `.sln`, `.slnx`, `.csproj` | `dotnet`, MSBuild |
| Rust | `Cargo.toml` and Cargo workspace | Cargo |
| Unreal Engine | `.uproject`, `.uplugin`, `Source` and targets | UnrealBuildTool (UBT) |
| Unity | Unity project structure and generated solution | Unity Editor and MSBuild/.NET tooling |
| Godot | `project.godot` | Godot executable and project-defined tasks |

### 7.3 Unreal Engine integration — first specialist target

Unreal Engine should be the first deep game-engine integration because its C++-heavy workflow, modules, generated headers, build targets and Blueprint relationships benefit from project-level IDE support.

#### Unreal project model

Understand and index:

- `.uproject` and `.uplugin` descriptors.
- Engine association and project version.
- `Source` modules and target files.
- `*.Build.cs` and `*.Target.cs` metadata.
- Runtime, Editor, Developer and other module types.
- Plugin dependencies and module relationships.
- Public/Private include structure.
- Generated headers and Unreal Header Tool (UHT) outputs.
- Build configurations and target platforms.
- Generated, intermediate and derived-data directories.

#### Unreal actions

Provide predefined tasks for:

- Build Editor target.
- Build Game target.
- Build Server target where configured.
- Clean or rebuild selected targets.
- Generate or refresh project metadata.
- Launch Unreal Editor with the selected project.
- Run automation tests.
- Package the project through the supported Unreal workflow.
- Open relevant build logs and diagnostics.

**Important:** UnrealBuildTool is authoritative for building Unreal projects. IDE-generated solution/project files are useful development artefacts, but Quenchlight should not attempt to replace UBT with CMake or its own build logic.

#### Unreal Editor bridge plugin

Create an optional Unreal Engine C++ plugin that communicates with the desktop IDE through a controlled local IPC mechanism.

Potential bridge features:

- Open the selected C++ class or source file in Quenchlight.
- Share selected asset, object or Blueprint context.
- Navigate between C++ classes and related Blueprint assets where discoverable.
- Send build and compilation status.
- Forward selected editor logs and diagnostics.
- Report the connected editor session and project identity.
- Expose selected contextual information to the AI context engine after user approval.

Keep the bridge independently versioned and optional. Use authenticated local IPC, validate message schemas and do not expose an unauthenticated network listener by default.

### 7.4 Unity integration

Initial Unity support should focus on:

- Detecting Unity projects and editor versions.
- Opening C# solutions and projects.
- Roslyn-based language intelligence.
- Running or opening the project in Unity Editor.
- Refreshing generated solution metadata when the editor regenerates it.
- Accessing Unity logs and standard build/test tasks where supported.

Defer deep asset database or scene integration until the core project provider and Unreal bridge have proven stable.

### 7.5 Godot integration

Initial Godot support should focus on:

- Detecting `project.godot`.
- Opening project folders and identifying scripts/assets.
- Running the Godot editor and project executable.
- Exposing configured run, test and export tasks.
- Supporting C# projects through the .NET/Roslyn integration where applicable.
- GDScript language intelligence through the Godot editor's language server (section 5.4).

### 7.6 Generated and ignored files

Apply sensible default exclusions and let users override them. Examples include:

- Unreal: `Intermediate`, `Saved`, `Binaries`, `DerivedDataCache`.
- Rust: `target`.
- .NET: `bin`, `obj`.
- Unity: `Library`, `Temp`, generated build directories.
- Godot: `.godot` (Godot 4 import cache).
- Python: `__pycache__`, virtual environments (`.venv`, `venv`).

Do not blindly scan generated directories as source. Some generated metadata may still be needed by a project provider or language service, so exclusions must be context-aware.

---

## 8. AI subsystem

AI should be deeply integrated but not required for normal IDE operation.

### 8.1 Architecture

```text
┌─────────────────────────────────────────────┐
│                AI Workbench                 │
│ Chat · Inline edit · Completion · Agent     │
└──────────────────────┬──────────────────────┘
                       │
┌──────────────────────▼──────────────────────┐
│                AI Orchestrator              │
│ Context assembly · Tool registry · Policies │
│ Conversation state · Cost/usage reporting   │
└──────────────┬──────────────────┬───────────┘
               │                  │
       ┌───────▼────────┐  ┌──────▼───────────┐
       │ Cloud providers│  │ Local inference  │
       │ OpenAI, etc.   │  │ Local runtimes   │
       └────────────────┘  └──────────────────┘
```

Use a provider abstraction and avoid hard-coding the product to one model vendor. Provider APIs and model capabilities change, so keep adapters independently testable and configurable.

### 8.2 AI feature progression

| Feature | Description | Priority |
|---|---|---|
| Explain selection | Explain selected code or symbols | High |
| Project-aware chat | Ask questions with retrieved project context | High |
| Inline assistant | Suggest and apply selected-code changes | High |
| Error explanation | Explain diagnostics and build errors | High |
| Code completion | Provider-based inline suggestions | High, after editor input pipeline is stable |
| Multi-file refactoring agent | Propose coordinated changes across files | Later |
| Test generation | Generate tests based on project conventions | Later |
| Architecture assistant | Explain dependencies, modules and data flow | Later |
| Autonomous task execution | Plan, implement, run tests and report | Later |

### 8.3 Project context engine

Do not send entire repositories to a model by default. Construct focused context from:

- Current selection and cursor location.
- Open files and recently accessed files.
- LSP symbols, definitions and references.
- Tree-sitter syntax structure.
- Project, module and target relationships.
- Diagnostics and build output.
- Git working-tree changes.
- Relevant documentation and configuration.
- Engine-specific context supplied by project providers or the Unreal bridge.

Example: a request to explain an Unreal stamina system should retrieve related AttributeSets, Gameplay Effects, execution calculations, components and module configuration rather than dumping the whole repository.

### 8.4 Agent tools and permissions

| Operation | Default policy |
|---|---|
| Read files in trusted workspace | Allowed |
| Search symbols and files | Allowed |
| Explain and propose changes | Allowed |
| Apply code patches | Show diff and request approval |
| Run build/test commands | User-configurable; ask by default for new or risky commands |
| Execute arbitrary terminal commands | Explicit approval |
| Install packages or dependencies | Explicit approval |
| Modify IDE or project settings | Review and approval |
| Network access | Explicit permission and provider configuration |

Every mutating action should be auditable and, where feasible, reversible. The user must be able to inspect changes before accepting them.

---

## 9. Performance and reliability strategy

Performance must be designed and measured from the first prototype.

### 9.1 Startup and responsiveness

Initial engineering targets (not guarantees):

| Metric | Initial target |
|---|---:|
| Application shell visible | Under 1 second on reference hardware |
| Cached workspace editor usable | Under 2 seconds on reference hardware |
| Typing responsiveness | No synchronous project-wide analysis on the input path |
| Navigation | Immediate for cached results; progressive results for cold searches |
| Service failure | No crash of the main application |
| Workspace restoration | Restore prior session without waiting for full indexing |

Targets must be measured on a documented reference PC and on both Windows and Linux. Record cold and warm startup separately.

### 9.2 Large-project optimisation

- Incremental file and symbol indexing.
- Persistent cache with schema/version invalidation.
- Prioritise open files and recent symbols.
- Lazy language-server startup.
- File-event coalescing and debouncing.
- Cancellation of obsolete background jobs.
- Bounded concurrency and configurable CPU/memory budgets.
- Explicit project exclusions and generated-file handling.
- Avoid duplicating language-server indexes unless a measured feature requires it.
- Keep rendering independent of indexing, build and LSP work.
- Add memory and latency telemetry for internal development builds.

### 9.3 Benchmark projects

Maintain representative real-world fixtures:

1. A medium and large CMake C++ codebase.
2. A multi-project .NET solution.
3. A Rust workspace with multiple crates and features.
4. An Unreal game project with multiple modules and plugins.
5. An Unreal Engine source tree as a stress-test fixture, if licensing and disk space permit.

Track cold/warm startup, time-to-first-edit, indexing time, memory footprint, completion latency, file navigation latency and responsiveness while background tasks are running.

---

## 10. Extension architecture

Design for extensions early, but defer the public marketplace.

### 10.1 Extension categories

- **Language extensions:** language-server configuration, grammars, snippets, formatters and language-specific commands.
- **Project providers:** project discovery, build/run/test configurations and project metadata.
- **Workbench extensions:** panels, commands, themes, icons and workflow additions.

### 10.2 Extension runtime

A sandboxed WASM runtime is a possible long-term direction. Extensions should declare permissions for filesystem access, network access, process execution and project metadata. Do not expose unrestricted application internals.

For the initial release, a declarative manifest plus built-in integrations is sufficient. Stabilise the extension API against real internal use before inviting third-party developers.

---

## 11. Proposed Cargo workspace and repository structure

```text
quenchlight/
├── apps/
│   └── quenchlight/              # desktop binary
│
├── crates/
│   ├── quenchlight-app/              # application lifecycle and composition
│   ├── quenchlight-ui/               # GPUI shell and reusable UI components
│   ├── quenchlight-editor/           # editor model and editing operations
│   ├── quenchlight-buffer/           # text buffer and history
│   ├── quenchlight-syntax/           # Tree-sitter integration
│   ├── quenchlight-workspace/        # workspace/session lifecycle
│   ├── quenchlight-project-model/    # common project model
│   ├── quenchlight-language/         # language service abstractions
│   ├── quenchlight-lsp/              # LSP transport/client/session manager
│   ├── quenchlight-debugger/         # common debug model and DAP client
│   ├── quenchlight-terminal/         # terminal and PTY integration
│   ├── quenchlight-build/            # task/build execution layer
│   ├── quenchlight-vcs/              # Git integration
│   ├── quenchlight-search/           # text and symbol search
│   ├── quenchlight-ai/               # providers, context and orchestration
│   ├── quenchlight-extension-api/    # extension contracts
│   ├── quenchlight-settings/         # preferences and keymaps
│   ├── quenchlight-storage/          # SQLite and persistent state
│   ├── quenchlight-process/          # external process lifecycle
│   └── quenchlight-platform/         # OS-specific services
│
├── integrations/
│   ├── cpp/
│   ├── csharp/
│   ├── rust/
│   ├── unreal/
│   ├── unity/
│   └── godot/
│
├── assets/
│   ├── icons/
│   ├── themes/
│   └── fonts/
│
├── tests/
│   ├── fixtures/
│   ├── integration/
│   └── performance/
│
├── docs/
│   ├── PRODUCT_VISION.md
│   ├── ARCHITECTURE.md
│   ├── ROADMAP.md
│   ├── DEVELOPMENT.md
│   ├── EDITOR_DESIGN.md
│   ├── LANGUAGE_SUPPORT.md
│   ├── PROJECT_SYSTEMS.md
│   ├── AI_ARCHITECTURE.md
│   ├── PERFORMANCE.md
│   ├── SECURITY.md
│   └── decisions/
│
├── Cargo.toml
├── Cargo.lock
├── LICENSE
└── README.md
```

The repository name and crate prefix can be changed if the final brand changes. Keep crate responsibilities small, but do not split every helper into its own crate without a clear boundary.

---

## 12. Development roadmap

Deliver working software at each milestone. Avoid building the whole architecture in theory before proving its riskiest pieces.

### Phase 0 — Technical validation

**Goal:** prove the UI, editor and language-tooling choices before committing to them.

Tasks:

- GPUI desktop prototype on Windows and Linux.
- A basic workbench with resizable panels, tabs and split views.
- Text editing with incremental Tree-sitter highlighting.
- LSP process manager and a minimal client.
- Connect clangd, Roslyn Language Server and rust-analyzer in small test projects.
- Connect to Godot's GDScript language server over TCP in a small Godot project.
- Prototype one DAP adapter on each target OS; establish what is realistic per language.
- Open and inspect one Unreal project; validate a strategy for compile configuration.
- Benchmark initial startup, typing responsiveness and memory.
- Review dependency licences and distribution requirements.

**Exit criteria:** a documented decision record confirming UI viability, language-server startup, platform constraints, licence risks and a viable Unreal project path.

### Phase 1 — IDE foundation

Tasks:

- Application shell and workbench layout.
- Project explorer and file navigation.
- Text buffer, tabs, splits and session restoration.
- Saving: Ctrl+S, and autosave on by default as in JetBrains IDEs (when the window loses focus,
  on tab switch, before build or run, and after a short idle), which users can turn off in
  settings. Reload or warn when a file changes on disk, and keep unsaved edits safe across a
  crash.
- Tree-sitter syntax highlighting.
- Search in files and basic Search Everywhere.
- Command palette and keyboard shortcuts.
- Settings and theme support.
- File watcher and basic workspace model.

**Exit criteria:** a comfortable standalone code editor that opens and restores projects reliably.

### Phase 2 — Language intelligence

Tasks:

- Production-quality LSP process and session management.
- C++/clangd integration.
- C#/Roslyn integration.
- Rust/rust-analyzer integration.
- GDScript integration through the Godot editor.
- Python integration (basedpyright or Pyright, ruff), including Unreal Editor scripting.
- Diagnostics, completion, hover and navigation.
- References, rename and code actions where supported.
- Formatting and language-specific configuration.
- Language-server logs, restart and health states.

**Exit criteria:** every built-in language provides useful, truthful IDE functionality in representative projects.

### Phase 3 — Development tools

Tasks:

- Build/task runner and run configurations.
- Integrated terminal.
- Build output and Problems panel.
- DAP client and initial debugger adapters.
- Git status, diff and basic commit workflow.
- Test discovery and test execution.
- Workspace-level toolchain configuration.

**Exit criteria:** users can edit, build, run, test, debug and inspect changes in supported projects.

### Phase 4 — Game development

Tasks:

- Unreal project provider and descriptor parsing.
- UBT target discovery and task generation.
- Unreal build logs and diagnostics integration.
- Unreal Editor launch and automation test tasks.
- Unreal Editor bridge plugin prototype.
- C++/Blueprint and asset-context navigation where the bridge can provide reliable data.
- Unity project provider.
- Godot project provider.
- Game-oriented run configurations and shader/text editing improvements.

**Exit criteria:** Unreal projects are a first-class workflow, with Unity and Godot usable through the common project model.

### Phase 5 — AI integration

Tasks:

- Provider interface and user configuration.
- Conversation UI and context selection.
- Project context retrieval from LSP, syntax, project model and Git.
- Explain selection, project chat and inline edit.
- Diff review and apply/reject workflow.
- Build/diagnostic explanation.
- Explicit permission model for tools and terminal execution.

**Exit criteria:** AI can answer grounded project questions and propose reviewable changes without uncontrolled actions.

### Phase 6 — Professional product

Tasks:

- Stable extension API and permission model.
- Language extensions: grammar, server and workspace-root registration through the language registry (section 5.6).
- Advanced inspections and refactoring improvements.
- Advanced debugger and test workflows.
- Crash reporting and opt-in diagnostics.
- Updater, installer and release channels.
- Documentation, onboarding and migration guidance.
- Security review, dependency audit and release automation.
- Public beta and feedback loop.

**Exit criteria:** a reliable professional IDE with stable integrations, documented limitations and a maintainable release process.

---

## 13. Suggested first meaningful release: 0.1 Developer Preview

The first useful preview should focus on core editing, language intelligence and project discovery rather than trying to ship every planned capability.

### Proposed 0.1 scope

- Native Windows and Linux desktop application.
- Project/workspace management.
- Editor tabs, splits and session restoration.
- Tree-sitter syntax highlighting.
- C++ completion, diagnostics and navigation through clangd.
- C# completion, diagnostics and navigation through Roslyn.
- Rust completion, diagnostics and navigation through rust-analyzer.
- CMake, Cargo and .NET project discovery/build tasks.
- Integrated terminal.
- Build output and diagnostics panel.
- Basic Git status and diff view.
- Unreal project detection, UBT target discovery and basic build/launch tasks.
- Persistent settings and workspace state.

### Defer beyond 0.1

- Full debugger parity across all languages and operating systems.
- Advanced Unreal Blueprint/asset navigation.
- Full Unity and Godot editor bridges.
- GDScript and Python language intelligence (Phase 2, after the first three languages).
- Public extension marketplace.
- Autonomous multi-file AI agents.
- Large-scale proprietary inspections and refactoring engines.

---

## 14. AI-assisted engineering workflow

A codebase of this size needs strict architectural coordination. AI agents should implement bounded tasks against agreed interfaces, not independently invent the product architecture.

### 14.1 Suggested roles

| Role | Responsibility |
|---|---|
| Principal architect / orchestrator | Architecture, technical decisions, task decomposition and API approval |
| UI engineer | GPUI workbench, interaction patterns and reusable components |
| Editor engineer | Buffers, input, rendering, undo/redo and editor performance |
| Language engineer | LSP client and language-server integrations |
| Systems engineer | Processes, builds, terminal, Git and DAP |
| Game integration engineer | Unreal, Unity and Godot providers and bridges |
| AI engineer | Provider abstraction, context retrieval and agent permissions |
| QA/performance engineer | Unit/integration tests, fixtures, benchmarks and regression checks |

These are responsibilities, not a requirement to run eight agents continuously. Use subagents only when their tasks are independently bounded and the shared interfaces are already defined.

### 14.2 Development rules for AI agents

1. Read the project architecture and relevant decision records before making changes.
2. Obtain approval for changes to shared interfaces and crate dependencies.
3. Work within assigned files/crates unless the task explicitly authorises broader changes.
4. Define acceptance criteria before implementation.
5. Add unit tests for logic and integration tests for process/protocol behaviour.
6. Run formatting, linting, compilation and relevant tests before reporting completion.
7. Do not claim support for a feature that has not been exercised against a real toolchain.
8. Record assumptions, limitations and follow-up work.
9. Keep changes small enough to review and revert.
10. Never commit secrets, API keys or credentials.

### 14.3 Living project documents

Maintain at least:

- `AGENTS.md` — coding instructions and agent workflow.
- `ARCHITECTURE.md` — system boundaries and current architecture.
- `ROADMAP.md` — milestones, status and acceptance criteria.
- `DECISIONS.md` or `docs/decisions/` — architecture decision records.
- `DEVELOPMENT.md` — build, test and run instructions.
- `KNOWN_LIMITATIONS.md` — unsupported or incomplete capabilities.

---

## 15. Initial development sprint

Before full implementation, complete these five proofs of concept:

### POC 1 — Desktop UI

Build the smallest native app with a toolbar, project panel, editor area, bottom panel, resizable layout and persisted state. Validate Windows and Linux packaging and input behaviour.

### POC 2 — Editor engine

Open and edit large text files. Add undo/redo, multi-selection and incremental syntax highlighting. Measure typing latency, memory and scroll performance.

### POC 3 — Language services

Connect one LSP client to clangd, Roslyn and rust-analyzer. Verify startup, document sync, completion, diagnostics, navigation, cancellation, server restart and logs.

### POC 4 — Project model

Detect a CMake project, Cargo workspace, .NET solution and Unreal project. Display targets/modules and run a basic build task for each supported project type.

### POC 5 — Debugger and performance spike

Connect at least one DAP adapter on Windows and Linux, then test the adapter matrix for C++, C# and Rust. Measure cold/warm startup and resource use with a small and a representative large project.

### Sprint completion decision

Do not move into full-scale implementation until the team has written down:

- Which UI framework is selected and why.
- Which platforms are supported by the first release.
- Which language-server packages and versions are used.
- How debugger adapters are installed and licensed.
- How Unreal compile configuration will be handled.
- Which dependencies can be distributed and under what licences.
- Baseline startup, memory and responsiveness measurements.

---

## 16. Risks and mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| UI framework maturity or platform gaps | High | Validate Windows/Linux early; isolate UI framework behind a thin application layer |
| C++ project configuration complexity | High | Treat compilation databases and engine-specific build metadata as core requirements |
| Roslyn server packaging/licensing constraints | High | Verify supported distribution and startup model during Phase 0 |
| Debug-adapter inconsistency | Medium/high | Build a platform/language compatibility matrix; expose adapter-specific capabilities |
| Scope expansion | High | Keep milestones and 0.1 scope strict; defer full parity features |
| Large-project indexing load | High | Incremental work, exclusions, cancellation and representative benchmarks |
| AI agent unsafe edits or commands | High | Workspace trust, permission gates, reviewable diffs and audit trail |
| External tool version drift | Medium | Version detection, compatibility tests and user-configurable tool paths |
| Extension API instability | Medium | Delay public API and marketplace until internal integrations prove it |
| Name or brand conflict | Medium | Complete company, trademark, domain and repository checks before public launch |

---

## 17. Success criteria

The product should be judged by real developer workflows, not by how many features appear in a marketing list.

### 0.1 success criteria

- A user can open and restore a workspace without waiting for all indexing to finish.
- C++, C# and Rust each provide working diagnostics, completion and navigation in representative projects.
- The editor remains responsive while indexing and language servers are active.
- A user can run at least one normal build workflow for each core project family.
- Unreal projects are detected and can expose UBT targets and basic build/launch commands.
- A language-server crash does not crash the application.
- The core editing/build workflow works without network access or AI configuration.
- Installation and development instructions work on supported Windows and Linux environments.

### Longer-term success criteria

- Competitive navigation and refactoring workflows.
- Reliable debugger experience across supported language/platform combinations.
- Deep Unreal Editor integration that reduces context switching.
- AI answers grounded in actual project symbols and files.
- Safe, reviewable agent changes.
- Stable extension interfaces and sustainable release engineering.

---

## 18. Recommended technical references

The following primary references should be treated as living documentation and checked again when implementation begins.

### UI and Rust foundation

- [GPUI repository](https://github.com/zed-industries/zed/tree/main/crates/gpui)
- [GPUI website](https://www.gpui.rs/)
- [GPUI crate metadata](https://crates.io/crates/gpui)
- [Tokio documentation](https://docs.rs/tokio/latest/tokio/)
- [Tree-sitter documentation](https://tree-sitter.github.io/tree-sitter/)
- [Ropey documentation](https://docs.rs/ropey/latest/ropey/)

### Language intelligence

- [Language Server Protocol](https://microsoft.github.io/language-server-protocol/)
- [clangd documentation](https://clangd.llvm.org/)
- [clangd compile commands](https://clangd.llvm.org/design/compile-commands)
- [Roslyn repository](https://github.com/dotnet/roslyn)
- [rust-analyzer manual](https://rust-analyzer.github.io/book/)
- [Cargo reference](https://doc.rust-lang.org/cargo/reference/)

### Debugging

- [Debug Adapter Protocol](https://microsoft.github.io/debug-adapter-protocol/)
- [DAP specification](https://github.com/microsoft/debug-adapter-protocol/blob/main/specification.md)
- [LLDB documentation](https://lldb.llvm.org/)
- [GDB documentation](https://sourceware.org/gdb/documentation/)

### Build systems and game engines

- [CMake File API](https://cmake.org/cmake/help/latest/manual/cmake-file-api.7.html)
- [CMake documentation](https://cmake.org/documentation/)
- [Microsoft .NET CLI](https://learn.microsoft.com/dotnet/core/tools/)
- [MSBuild documentation](https://learn.microsoft.com/visualstudio/msbuild/msbuild)
- [UnrealBuildTool documentation](https://dev.epicgames.com/documentation/en-us/unreal-engine/unreal-build-tool-in-unreal-engine)
- [Unreal project files](https://dev.epicgames.com/documentation/en-us/unreal-engine/how-to-generate-unreal-engine-project-files-for-your-ide)
- [Unity Manual](https://docs.unity3d.com/Manual/)
- [Godot documentation](https://docs.godotengine.org/)

---

## 19. Final recommendation

Build Quenchlight as a native Rust IDE with a custom editor/workspace core, GPUI as the first UI-framework candidate, Tree-sitter for syntax structure, LSP for language intelligence and DAP for debugging.

Make Unreal Engine the first deep game-development integration, but do not couple Unreal-specific assumptions into the core editor. Treat CMake, Cargo, .NET/MSBuild and UnrealBuildTool as distinct project providers using common build/run/debug interfaces.

Prioritise these five things in order:

1. A responsive desktop shell and editor.
2. Reliable C++, C# and Rust language intelligence.
3. Project discovery, builds, terminal, Git and debugging.
4. Deep Unreal Engine workflows, followed by Unity and Godot.
5. Project-aware AI with permissions and reviewable changes.

The most important early decision is to prove the UI framework, text engine, LSP integrations, Unreal project model and distribution/licensing constraints before investing in the full feature set. A small but technically sound vertical slice is more valuable than a large architecture that has not been validated.
