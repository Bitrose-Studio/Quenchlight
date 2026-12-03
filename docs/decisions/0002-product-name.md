# 0002 — Product name: Quenchlight

- **Status:** proposed (pending formal clearance)
- **Date:** 2026-12-03

## Context

The plan used the working name "Bitrose Forge". "Forge" is crowded in developer tooling
(Laravel Forge, Foundry's `forge`, SourceForge, Atlassian Forge, Minecraft Forge and others).
Two later candidates, "Ferrolith" and "Ironvane", turned out to be used by other tools already.

## Decision

Name the product **Quenchlight**, published by Bitrose Studio.

- Quenching is the forging step that hardens steel, a nod to Rust and to robustness. "Light"
  stands for a lean, fast tool.
- It is a coined word, so it is distinctive and easy to search for.
- Identifiers: repository `quenchlight`, binary `quenchlight`, crate prefix `quenchlight-`.

### Preliminary checks (3 December 2026)

- WIPO Global Brand Database, which includes UKIPO, EUIPO and USPTO data: no trademark
  containing "QUENCHLIGHT".
- Google and Bing: no brand or product of that name.
- Steam, itch.io and GitHub: no matches.
- crates.io, npm and PyPI: name available.
- `quenchlight.com` and `quenchlight.dev`: unregistered.

This is not legal clearance.

## Alternatives considered

| Name | Reason rejected |
|---|---|
| Bitrose Forge | "Forge" is crowded; tied to the studio name |
| Ferrolith | Already used by several tools |
| Ironvane | Already in use |
| Tessera | Already used by an AI coding workspace product |
| Kestrel, Lumen, Cinder, Ember, Oxide, Ferrite | Clash with ASP.NET Kestrel, Unreal Lumen, the Cinder C++ library, Ember.js, Oxide Computer and existing Ferrite software |

## Consequences

Before public launch:

- [ ] Formal trademark search and filing in class 9 (software) and class 42.
- [ ] Register `quenchlight.com` and `quenchlight.dev`.
- [ ] Reserve the GitHub organisation or repository, the crates.io name and social handles.
- [ ] Check for confusing similarity with existing developer tools.

Until launch, a rename is a mechanical search-and-replace of `quenchlight`.
