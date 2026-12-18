# ADR-013: Braid is a full git client

Status: Accepted · 18 Dec 2026. This widens the scope in Phase 2 and adds milestones to Phase 5.

## Context

Braid's loop (see, watch, direct, review) breaks at the moment a person acts on git: committing an agent's work, rebasing a worktree branch, resolving a conflict the collision radar predicted, pushing. People leave for Fork, Tower or a terminal at those moments. Fork is the strongest of those clients, but it is closed, paid, has no Linux build and knows nothing about agents or AI provenance. Braid already owns git reads, the worktree lifecycle and line-level provenance in the daemon.

## Decision

- Braid builds a complete git client, on a par with Fork for everything one person does in a local repo, plus what only Braid knows (authorship, agents, worktrees, many repos, undo). The plan is `docs/plan/06-git-client.md`, with milestones G1 to G7.
- Every git operation runs through the git CLI (ADR-011), wrapped in `braid-git`; the daemon holds the logic (graph lanes, partial patches, rebase plans, conflict sides, undo) and serves it under `/v1/repos/{ws}/{repo}/`.
- Every write is a recorded activity under a per-repo lock, with output, progress and cancel, and an undo entry when it moves refs or discards changes.
- The UI gains a Repository view beside the map, loaded as its own chunk.
- Network operations run only when the person asks; background fetch is opt-in. Credentials stay with git's helpers and the SSH agent.

## Consequences

- `braid-git` grows from reads to the full set of writes, each with an end-to-end test against real git.
- The stream protocol gains `repo` and `activity` frames.
- The scope rule in CLAUDE.md now includes the G milestones; the git client rows in the Phase 2 catalogue are the contract for them.
- Phase 1's "Braid will not build an editor or IDE" stands: the conflict resolver edits one merge result, nothing more.
