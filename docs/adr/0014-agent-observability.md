# ADR-014: Agent observability reads counts, never contents

Status: Accepted · 23 Dec 2026. Brings the cost meter ("Later" in Phase 2) and part of session capture forward, next to the activity stream and collision radar already planned for the MVP.

## Context

Braid shows who wrote each line and where each agent is, but not what a session did, what it used, which commits came of it, or whether two agents are heading for a conflict. People running several agents need those answers, and the hook events in `events.db` hold most of them.

Token use is the exception: no hook payload of Claude Code or Codex carries it. It exists only in the session file each agent writes for itself, next to prompts and replies. Phase 3 keeps transcripts off by default.

## Decision

- Braid reads usage from the agent's own session file, whose path the hook names. It keeps token counts, the model, the time and a hash of the response ID. Text in the file is parsed in memory and dropped: never stored, logged or served. This is the rule `model_from_transcript` already follows, applied to numbers. Storing transcripts stays off.
- Reading usage is on by default, because nothing private is kept and nothing leaves the machine. `usage = false` in `~/.braid/settings.toml` turns it off.
- One row per response, keyed, so repeated entries, subagents and resumed sessions count once.
- Money is always an estimate at list price. Prices ship in the repo with the page and date they were read; Braid never looks prices up. A person can add their own. An unknown price is shown as unknown.
- Commit links come from the sealed notes, not from times or guesses.
- Overlaps are found with git alone (`diff` against the pair's merge base, `merge-tree` on temporary trees) and never change a checkout or its index.

The plan, wire types and acceptance criteria are in `docs/plan/07-observability.md`.

## Consequences

- `events.db` gains tables for usage and for dismissed overlaps; the stream gains `overlaps` and `heat` frames.
- Which commits a session made is read back from the notes themselves, not from a second table that a rewrite could leave wrong.
- Session file formats aren't documented by either vendor and may change. Each has a recorded fixture; an entry that doesn't parse is skipped, and usage shows as missing rather than wrong.
- Prices go stale. The date is shown with every estimate, and updating them is one data file.
- `CLAUDE.md`'s scope rule includes the O milestones.

## Alternatives

- **OpenTelemetry export from the agents.** Both can send metrics, but only after the person configures each agent, and Braid would have to run a collector. It could be added later as a second source.
- **Asking the vendor's billing API.** Needs keys Braid doesn't hold (ADR-008) and a network call the person didn't ask for.
- **Counting tokens ourselves.** Would need the text, and would be wrong about caching.
