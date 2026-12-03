# Known limitations

Quenchlight is in Phase 0. The application opens a prototype workbench; it is not yet usable as
an IDE.

## Workbench (POC 1)

- All panels are placeholders. The editor tabs use GPUI Kit's simple code editor to test input
  only: they open sample text, not files, and nothing is saved.
- Build, Run and Debug in the toolbar are disabled.
- The theme is always dark; there is no settings UI yet.
- The layout is saved per user, not per project.
- Verified on Windows 11. Linux (Wayland and X11) is still being verified (#2).

Add an entry here whenever a feature ships with a known gap, giving the platform, language or
project type it affects.
