# ADR-001: One local daemon per machine

Status: Accepted · 5 Nov 2026

## Context

Several surfaces need the same picture of a workspace: the desktop app, a browser tab, the CLI, later VS Code. Git reads, parsing and indexing are expensive and shouldn't run once per surface.

## Decision

One daemon, `braidd`, runs per machine on 127.0.0.1:7471. It owns git, file watching, the graph and storage. Every surface is a thin client of its HTTP and WebSocket API.

## Consequences

- Every surface shows the same truth, and a feature built once appears everywhere.
- The daemon is a local attack surface, so it checks the Host header and requires a per-install token (see `SECURITY.md`).
- The CLI starts the daemon when needed (`braid open`). Commands that only read git can also run without it.
