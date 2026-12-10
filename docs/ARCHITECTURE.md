# Architecture

The rationale is in [DEVELOPMENT_PLAN.md §4](DEVELOPMENT_PLAN.md#4-technical-architecture).
This file records the **current** state and must be kept in step with the code.

## Layers

```text
Desktop app (apps/quenchlight)
  └─ quenchlight-app ── composes services, owns lifecycle
       ├─ quenchlight-ui          workbench (GPUI, isolated here)
       ├─ editor core             quenchlight-editor, -buffer, -syntax
       ├─ workspace core          quenchlight-workspace, -project-model, -search, -storage, -settings
       ├─ development tools       quenchlight-build, -terminal, -vcs, -debugger
       └─ services                quenchlight-lsp, -language, -process, -ai, -platform, -extension-api
integrations/                     project providers and language configs (CMake, Cargo, .NET, UBT, ...)
```

Until the extension contracts exist, the built-in project providers are modules of
`quenchlight-project-model` behind its `ProjectProvider` trait (ADR 0009); they move to
`integrations/` with the extension API.

## Crates

| Crate | Responsibility | Status |
|---|---|---|
| `quenchlight-app` | Application lifecycle and service composition | stub |
| `quenchlight-ui` | GPUI workbench shell and UI components (GPUI Kit, see ADR 0004) | POC 1 prototype |
| `quenchlight-editor` | Cursors, selections, editing operations, view state | POC 2 (ADR 0006) |
| `quenchlight-buffer` | Rope text buffer and undo/redo | POC 2 (ADR 0005) |
| `quenchlight-syntax` | Tree-sitter parsing and highlighting | POC 2 (ADR 0006) |
| `quenchlight-workspace` | Workspace/session lifecycle and restoration | stub |
| `quenchlight-project-model` | Common project model and provider interface: CMake, Cargo, .NET, Unreal and Godot providers, engine and editor discovery | POC 4 (ADR 0008, 0009) |
| `quenchlight-language` | Language services for the UI: picks the server and workspace root per file, one session per root, non-blocking requests | POC 3 (ADR 0007) |
| `quenchlight-lsp` | LSP transport (stdio and TCP), client and sessions | POC 3, 4 (ADR 0007, 0009) |
| `quenchlight-debugger` | Debug model and DAP client: connection, sessions, adapter discovery (lldb-dap) | POC 5 (ADR 0010) |
| `quenchlight-terminal` | PTY and terminal integration | stub |
| `quenchlight-build` | Runs project tasks with streamed output and cancellation; finds compiler messages in the output | POC 4 (ADR 0009) |
| `quenchlight-vcs` | Git via the Git CLI | stub |
| `quenchlight-search` | Text and symbol search | stub |
| `quenchlight-ai` | Optional AI providers, context and permissions | stub |
| `quenchlight-extension-api` | Extension contracts and manifests | stub |
| `quenchlight-settings` | Preferences, themes, keymaps | stub |
| `quenchlight-storage` | SQLite state and caches | stub |
| `quenchlight-process` | External process lifecycle and health; commands run to completion with process-tree cancellation; `Content-Length` framing shared by LSP and DAP | POC 3, 4, 5 (ADR 0007, 0009, 0010) |
| `quenchlight-platform` | Windows/Linux OS services | stub |

Crates may be merged or split once the Phase 0 prototypes show where the real boundaries are.
Record any such change in a decision record.

## Rules

- The UI does not own project-system logic or talk to language servers directly.
- The editor stays usable when language servers fail or restart.
- Every external process has a lifecycle manager with health state, logs, cancellation and a
  restart policy.
- Long-running operations are async and cancellable.
- Engine integrations are optional adapters, not dependencies of the core.
- No global mutable state: services have explicit owners and talk through messages or events.
