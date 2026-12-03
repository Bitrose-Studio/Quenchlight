# Agent instructions

These rules apply to every AI coding agent working in this repository. Read this file first.

## Before changing anything

1. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and the decision records in
   [docs/decisions/](docs/decisions/) that relate to your task.
2. Check [docs/ROADMAP.md](docs/ROADMAP.md) for the current phase. Do not build features that
   belong to a later phase.
3. Write down acceptance criteria before you implement anything.

## Rules

1. Get approval before you change shared interfaces, add a crate or add a dependency.
2. Work only in the files and crates your task names, unless it explicitly allows more.
3. The UI must not own project-system logic or talk to language servers directly.
4. Long-running work must be async and cancellable. Avoid global mutable state.
5. Add unit tests for logic and integration tests for process or protocol behaviour.
6. Before reporting completion, run:
   ```sh
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
7. Do not claim a feature works until it has been tested against a real toolchain.
8. Record assumptions, limitations and follow-up work, and update
   [docs/KNOWN_LIMITATIONS.md](docs/KNOWN_LIMITATIONS.md).
9. Keep changes small enough to review and revert.
10. Never commit secrets, API keys or credentials.
11. Never copy GPL-licensed code (for example from the Zed application) into this repository.
    A new dependency must use a licence that `deny.toml` allows.

## Commits and pull requests

- Do **not** add `Co-Authored-By` trailers or AI attribution lines to commit messages or pull
  request descriptions. AI assistance is acknowledged once, in the README.
- Write commit messages in the imperative mood: a short summary line, then a body explaining
  why the change was made.
- Do not commit straight to `main`; work on a branch.
- Sign off every commit with `git commit -s` (DCO, see CONTRIBUTING.md). The sign-off uses
  the identity of the human committer, who certifies the change.
