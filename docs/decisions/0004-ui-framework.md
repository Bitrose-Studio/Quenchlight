# 0004 — UI framework: GPUI through GPUI Kit

- **Status:** accepted. Native-Linux GPU measurement follows in #9.
- **Date:** 2026-12-03

## Context

POC 1 (#2) has to confirm that GPUI can carry the workbench on Windows and Linux before
Quenchlight commits to it (DEVELOPMENT_PLAN.md §4.3 and §15).

GPUI is available from three sources:

| Source | State in December 2026 |
|---|---|
| `gpui` on crates.io (Zed) | Last published 2025-10-22 (0.2.2): over a year old |
| Git dependency on `zed-industries/zed` | Current, but each update means pinning a commit in the large Zed monorepo, and `cargo-deny` must allow a Git source |
| `gpui-pre-*` crates through **GPUI Kit** (`gpui-kit`) | Weekly snapshots of Zed's GPUI (0.3.15 = zed@a36d485), published by Longbridge together with `gpui-component`, a styled component library used in their commercial desktop app. Apache-2.0. |

## Decision

- Depend on **`gpui-kit = "=0.12.0"`** (an exact pin), and only from `quenchlight-ui`.
- Use GPUI Kit's dock (resizable docks, draggable tabs, nested splits, JSON-serializable
  layout) for the workbench, instead of writing our own in Phase 1.
- Persist the layout as versioned JSON (`LayoutStore`, `LAYOUT_VERSION`) in the user's config
  directory. A layout from another version, or a corrupt one, falls back to the default.
- Treat GPUI Kit's code editor as a **placeholder** for input testing only. The real editor
  engine is decided in POC 2 (#3).

## Evidence (Windows 11, optimised build with thin LTO, now the `dist` profile; 1280×800 window)

| Measurement | Result | Plan target |
|---|---:|---:|
| Process start → first frame (5 runs) | 118–128 ms | < 1 s shell visible |
| Private memory, idle workbench (warm runs) | 61–62 MB (94 MB on the first launch after building) | (none yet) |
| Release binary | 24 MiB, single `.exe` | (none yet) |
| Clean `dist` build | 294 s (thin LTO, 1 codegen unit; 32-thread PC) | (none yet) |
| Dependency graph | ≈ 485 crates; `cargo-deny` passes | Permissive licences only |

Behaviour verified on Windows:

- [x] Toolbar in the title bar, left/centre/right/bottom areas, tabs and status bar render
  correctly.
- [x] The layout saves when the window closes (and 500 ms after each change), and restores
  dock sizes, open/closed state and the active tab in every group.
- [x] Dark theme.
- [x] Dragging tabs between groups, and resizing docks by hand (checked by hand).
- [x] IME composition with the Microsoft Japanese IME in the editor panel (checked by hand).
- [x] High-DPI scaling at 150% and 200% (checked by hand).

## Evidence (Linux: Ubuntu 26.04 on WSL2 with WSLg, `dist`-equivalent build)

| Measurement | Wayland | X11 (XWayland) |
|---|---:|---:|
| Process start → first frame | 568 ms | 131 ms |
| Resident memory, idle workbench | 202 MB | 183 MB |
| Release build (32 threads) | 2 min 38 s; 47 MiB unstripped binary | (same build) |

- [x] Builds, passes clippy and tests, and runs under both Wayland and X11. CI also builds and
  tests on `ubuntu-latest`.
- [x] The saved layout restores on both backends (the same JSON file as on Windows).
- [x] Wayland: GPUI draws its own title bar and window controls (client-side decorations).
- [ ] X11: WSLg always adds its own system title bar to X11 windows, so this could not be
  tested properly. The app requests client-side decorations on Linux (as Zed does); confirm on
  a native X11 desktop.

**Rendering under WSL is software-only.** GPUI renders through wgpu on Vulkan. Ubuntu's Mesa
has no Vulkan driver for WSL's D3D12 bridge ("dozen"), so wgpu selects `llvmpipe`, a CPU
renderer. This explains the higher memory use and Wayland startup time. The UI is still
usable, but **these figures do not represent native Linux**. A native Linux machine with a GPU
must be measured before 0.1 (#9).

## Licences

GPUI Kit's dependencies add two licences to `deny.toml`. Both were reviewed and found to be
permissive and compatible with distribution under Apache-2.0:

- **0BSD** (`enum-iterator`): public-domain-equivalent, no conditions.
- **BSL-1.0**, the Boost Software License (`xxhash-rust`): requires keeping the licence text
  only in source distributions.

## Risks

- **Third-party republishing.** `gpui-pre` and `gpui-kit` are published by one organisation
  (Longbridge, maintainer `huacnlee`), not by Zed. Mitigation: exact pins, `cargo-deny`, and
  GPUI kept inside `quenchlight-ui` so we can move to a Git dependency on Zed if needed.
- **Fast-moving API.** GPUI Kit releases weekly with breaking changes. Upgrade deliberately,
  one pinned version at a time.
- **Build cost.** Five-minute clean `dist` builds; day-to-day `--release` builds skip LTO. CI caches with `rust-cache`; a
  `[profile.dev]` tuned for dependencies may be needed later.

## Alternatives considered

| Option | Why not (for now) |
|---|---|
| `gpui` 0.2.2 from crates.io | Too old; GPUI has changed substantially since |
| Zed Git dependency + our own dock | Viable fallback; costs a custom dock implementation and Git-source pinning |
| Slint, egui, Iced, Tauri | Not prototyped. Revisit only if GPUI fails on Linux |
