# Contributing to Quenchlight

Thank you for your interest in contributing. Quenchlight is in an early phase (see the
[roadmap](docs/ROADMAP.md)), so before starting anything larger than a small fix, open an issue
to discuss it. That way your work fits the planned architecture.

By taking part, you agree to follow the [Code of Conduct](CODE_OF_CONDUCT.md).

## Licence and sign-off

Quenchlight is licensed under the [Apache License 2.0](LICENSE). Your contributions are
licensed under the same terms (section 5 of the licence).

Every commit must be signed off under the
[Developer Certificate of Origin](https://developercertificate.org/). The sign-off certifies
that you wrote the change or have the right to submit it:

```sh
git commit -s -m "Add CMake target discovery"
```

This adds a line like `Signed-off-by: Your Name <you@example.com>` to the commit. If you forget,
fix it with `git commit --amend -s` or `git rebase --signoff main`.

## Workflow

1. Fork the repository and create a branch from `main`.
2. Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) and the relevant
   [decision records](docs/decisions/).
3. Keep changes focused: one topic per pull request.
4. Before you push, run:
   ```sh
   cargo fmt --all
   cargo clippy --workspace --all-targets -- -D warnings
   cargo test --workspace
   ```
5. Open a pull request and fill in the template. CI must pass.

Ask in the issue before you add a dependency, a new crate or a change to a shared interface.
New dependencies must use a licence that [`deny.toml`](deny.toml) allows.

## Commit messages

- Write the summary line in the imperative mood, at most about 72 characters
  ("Add CMake target discovery", not "Added ...").
- In the body, explain why the change is needed, not only what it does.
- Do not add `Co-Authored-By` or tool-attribution lines.

## Using AI tools

You may use AI assistants. You remain responsible for every line you submit: understand it,
test it, and make sure you have the right to contribute it. Agents working in this repository
follow [AGENTS.md](AGENTS.md).

## Reporting bugs and security issues

Use the issue templates for bugs and feature requests. Report security vulnerabilities
privately, as described in [docs/SECURITY.md](docs/SECURITY.md).
