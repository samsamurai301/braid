# ADR-005: Intents and tasks as Markdown files in the repo

Status: Proposed · 5 Nov 2026 (v1)

## Context

Plans should be reviewed like code and shouldn't depend on Braid's database.

## Decision

Intent notes, tasks and acceptance criteria are Markdown files with YAML front matter in `.braid/intents/` of the repo they concern. Cross-repo work goes in the meta-repo that holds `braid.toml`.

## Consequences

- Plans travel with the code, diff cleanly and get reviewed in pull requests.
- The canvas adds only geometry on top of these files (ADR-009).
