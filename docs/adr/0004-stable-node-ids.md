# ADR-004: Random stable node IDs with rename tracking

Status: Accepted · 5 Nov 2026

## Context

Map positions, selections, history and (later) pinned notes hang on node identity. Paths change, so identity can't come from a path.

## Decision

- Every node gets a random, sortable ID (a ULID) the first time Braid sees it. A separate table maps the ID to its current path.
- A file keeps its ID when git's rename detection matches it (similarity of 50% or more).
- For uncommitted moves, a delete and a create within 5 seconds whose line sets are 60% or more alike also keep the ID.
- When a file splits, the part with the largest overlap keeps the ID.
- Shared files such as `.braid/map.json` key nodes by manifest and package names, never by local IDs, because IDs live in each machine's local database.

## Consequences

- Positions and history survive renames and moves.
- Deleting `~/.braid` costs a re-index and new IDs, never code or anything stored in git.
