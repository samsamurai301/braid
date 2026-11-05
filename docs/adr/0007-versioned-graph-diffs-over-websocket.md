# ADR-007: Versioned graph diffs over one WebSocket stream

Status: Accepted · 5 Nov 2026

## Context

Every view must update live, a 100,000-file workspace must never be sent whole, and a client that sleeps or reconnects must catch up cheaply.

## Decision

- Clients subscribe at `/v1/stream` to what they show: map containers ("the children of X") and the active lens.
- The daemon sends a snapshot tagged with a graph version, then diffs with upserts and removals.
- After a gap, a client asks to resync from its last version. It gets either the missing diffs, from a bounded log, or a fresh snapshot.
- Frames are MessagePack.

## Consequences

- There is one source of truth for every view, and later for agent events and the inbox too.
- The daemon keeps a bounded diff log in memory, so very old versions always get a snapshot.
