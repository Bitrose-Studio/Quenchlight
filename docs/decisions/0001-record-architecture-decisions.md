# 0001 — Record architecture decisions

- **Status:** accepted
- **Date:** 2026-12-03

## Context

Quenchlight is a large codebase, and AI agents carry out much of the implementation. Agents need
one written source for decisions so they follow the agreed architecture instead of inventing
their own.

## Decision

Record significant decisions as numbered Markdown files in `docs/decisions/`, using
`0000-template.md`. A decision is significant if it changes a crate boundary, a shared
interface, a dependency, a supported platform or a distribution or licensing constraint.

## Consequences

Agents must read the relevant records before changing anything (see `AGENTS.md`). A superseded
record is kept and marked as superseded; it is never deleted.
