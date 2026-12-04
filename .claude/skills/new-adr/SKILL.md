---
name: new-adr
description: Create a new decision record in docs/decisions with the next number from the template. Use when an architectural or Phase 0 decision is made or proposed.
---

# Create a decision record

Argument: the decision title.

1. List `docs/decisions/` and take the next free four-digit number. Never reuse or renumber.
2. Create `docs/decisions/NNNN-kebab-case-title.md` from `0000-template.md`: status (proposed
   unless the user has decided), today's date, the related issue or POC, context, at least two
   real options with verified evidence, the decision, and consequences with revisit triggers.
   For substantial research, delegate to the `adr-author` agent.
3. Link it where it applies: `docs/ROADMAP.md`, `docs/ARCHITECTURE.md`,
   `docs/KNOWN_LIMITATIONS.md`.
4. If it supersedes a record, set the old one's status to "superseded by NNNN" and change
   nothing else in it.
