# 0003 — Licence: Apache-2.0

- **Status:** accepted
- **Date:** 2026-12-03

## Context

Quenchlight will be open source, accepting outside contributions and sponsorship. Bitrose
Studio may later offer paid professional add-ons (see DEVELOPMENT_PLAN.md §1).

## Decision

- Licence the code under **Apache-2.0** only.
- Contributors sign off commits under the **Developer Certificate of Origin** (DCO); there is
  no CLA. Inbound contributions use the project licence (Apache-2.0 §5).
- The name and logo are protected separately by `TRADEMARKS.md` (Apache-2.0 §6 grants no
  trademark rights).
- `cargo-deny` in CI restricts dependencies to permissive licences listed in `deny.toml`.

## Alternatives considered

| Option | Reason not chosen |
|---|---|
| MIT OR Apache-2.0 | The Rust convention for libraries. Quenchlight is an application, so being compatible with GPLv2 projects gains little; Apache-2.0 alone is simpler. |
| MIT | Has no explicit patent grant. |
| GPL-3.0 | Would make proprietary add-ons impractical without a CLA, and CLAs discourage contributors. |

## Consequences

- Third parties may fork the code and sell it, but not under the Quenchlight name.
- GPL-licensed code, including code from the Zed application, must not be copied into this
  repository.
- To add a licence to `deny.toml`, first record the review in a decision record.
