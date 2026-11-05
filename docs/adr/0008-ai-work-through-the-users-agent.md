# ADR-008: AI work delegated to the user's own agent

Status: Proposed · 5 Nov 2026

## Context

Some steps need a model: sketch to plan (v1) and ask the map (v2). Holding API keys would mean model costs, key handling and code leaving the machine.

## Decision

Braid holds no AI API keys. AI steps run through the user's own agent CLI or MCP client, which reads Braid through its MCP tools.

## Consequences

- There are no model costs and no keys in Braid, and the user's agent settings decide where code goes.
- AI features work only when a supported agent is installed.
