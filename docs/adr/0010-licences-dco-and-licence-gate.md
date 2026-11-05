# ADR-010: Apache-2.0 apps, MIT-or-Apache crates, DCO, licence gate in CI

Status: Accepted · 5 Nov 2026

## Context

Braid is open source as a distribution strategy. It must stay embeddable, trusted and eligible for public funding.

## Decision

- Apps (`braidd`, the `braid` CLI, `ui/`, `desktop/`) are Apache-2.0. Crates are `MIT OR Apache-2.0`.
- Every commit carries a DCO sign-off, and CI checks it.
- `cargo-deny` gates Rust licences and advisories. A script over `pnpm licenses list` gates npm packages. Both reject copyleft licences.
- `tldraw` and `@cosmograph/*` are banned by name. EPL and MPL libraries are allowed only unmodified.

## Consequences

- A banned licence can't slip in through a transitive dependency without failing CI.
- Some useful libraries are off the table, by design.
