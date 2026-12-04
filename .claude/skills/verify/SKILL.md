---
name: verify
description: Run Quenchlight's local verification (fmt, clippy with warnings denied, tests, cargo-deny) and report the results honestly, naming the OS it ran on. Use before declaring a task done, before commits and pull requests, or when asked to check the build.
---

# Verify the workspace

1. From the workspace root, run what CI runs (`.github/workflows/ci.yml`) plus warnings as
   errors:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
2. If formatting fails, run `cargo fmt --all` and run the checks again.
3. If `cargo deny --version` works, also run `cargo deny check`. If it is not installed, say so;
   do not install it without asking.
4. Fix clippy warnings properly. Use `#[allow(...)]` only on the item, with a comment saying why.
5. If the change touches a real toolchain (language servers, builds, debuggers), run the
   matching probe, for example
   `cargo run --release -p quenchlight-lsp --example lsp_probe`.
6. Report each step's pass or fail with the relevant output, **which OS it ran on**, and what
   only CI covers (Linux, from a Windows machine). List skipped or ignored tests and why.
