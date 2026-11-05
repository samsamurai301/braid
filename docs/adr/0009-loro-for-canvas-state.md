# ADR-009: Loro for canvas state

Status: Proposed · 5 Nov 2026 (v1)

## Context

The intent canvas (v1) needs geometry that merges cleanly after a pull, and live multiplayer later (v2).

## Decision

Canvas geometry is a Loro document, used in Rust and in WebAssembly. The daemon writes a readable snapshot to `.braid/canvas.json` on save.

## Consequences

- The daemon and the UI share one format.
- Concurrent edits merge after a pull, and multiplayer in v2 needs no new format.
