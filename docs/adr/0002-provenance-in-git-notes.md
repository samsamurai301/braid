# ADR-002: Provenance in git notes

Status: Proposed · 5 Nov 2026

## Context

Who or what wrote each line has to travel with the commits, survive rebase, amend, squash and cherry-pick, and stay readable by other tools. v0.1 proved this works, but its code is lost and gets rebuilt in the agent-capture milestone.

## Decision

Sealed provenance goes in `refs/notes/ai`, in the Git AI Standard v3 format. Braid's own links (line to session, task and intent) go in a separate ref, `refs/notes/braid`, as one JSON note per commit.

## Consequences

- Authorship is shared through push and fetch, with refspecs Braid sets up. No server is needed.
- Keeping Braid's links apart leaves the Git AI note clean for any tool that reads the standard.
- Unknown authorship stays unknown and is never counted as human.
