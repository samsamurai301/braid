# ADR-011: Fewer dependencies for the rebuild

Status: Accepted · 5 Nov 2026. This changes three Phase 3 technology choices.

## Context

v0.1 was lost and Braid is being rebuilt from the plan. Fewer dependencies mean faster builds, a smaller licence surface and less to keep up to date.

## Decision

- **Git:** the git CLI with `-z` output for reads as well as writes, instead of gitoxide.
- **Search:** an in-memory index of node names and paths, instead of tantivy. Fly-to search covers names and paths only, and 100,000 paths search in milliseconds.
- **CLI to daemon:** HTTP with the per-install token, instead of a Unix socket.

## Consequences

- Each git call costs a process spawn, a few milliseconds. The status budget (50 repos under 300 ms) gets measured. If it fails, gitoxide returns for the hot paths in a new ADR.
- Full-text code search (v1 or later) would bring back a search engine.
