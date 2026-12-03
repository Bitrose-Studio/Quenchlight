# Security

## Model

- **Workspace trust:** untrusted workspaces do not run tasks, language-server hooks or project
  scripts automatically.
- **Explicit permissions:** before an AI agent or extension runs a command, accesses the
  network or changes settings, the user must approve it
  ([DEVELOPMENT_PLAN.md §8.4](DEVELOPMENT_PLAN.md#84-agent-tools-and-permissions)).
- **Reviewable changes:** AI edits are shown as diffs before they are applied.
- **Local IPC only:** the Unreal Editor bridge uses authenticated local IPC. There is no
  unauthenticated network listener.
- **No secrets in the repository:** API keys are kept in the OS credential store.

## Reporting a vulnerability

Do not open a public issue. Contact the maintainers privately through GitHub security
advisories on this repository:
<https://github.com/Bitrose-Studio/Quenchlight/security/advisories/new>.
