# Braid · Phase 7 — AI observability

Status: O1 to O6 built, daemon and UI, 23 Dec 2026, and looked at in the running app over a month of made-up sessions. Not done: used on a real repo for a day, by someone running several agents. Decision record: `docs/adr/0014-agent-observability.md`. Runs in parallel with closing the gaps in `06-git-client.md`.

## Summary

Braid already knows who wrote each line and where every agent is working. This phase answers the next five questions a person running several agents asks, each from the place they already are:

| Question | Where it's answered |
| --- | --- |
| What has this agent been doing? | The session's timeline: turns, files, commands, waits |
| What did it cost me? | Tokens and an estimate at list price, per session, day, model and repo |
| Which session wrote this commit, and what came of that session? | Links both ways between a commit and its sessions |
| Are two agents about to collide? | Overlap warnings on the map and in the inbox, before a merge finds out |
| Where in my code are agents active right now? | The Agents lens |

## Rules for every number

1. **Counts and names, never contents.** Prompts, replies, file contents and tool output are never stored. Usage is read from the agent's own session file; Braid keeps the token counts, the model, the time and a hash of the response ID, and nothing else from it.
2. **Every number says where it came from.** Tokens are "reported by the agent". Money is an "estimate at list price", with the date the prices were read, because a person on a subscription doesn't pay per token.
3. **Missing is not zero.** A session whose file can't be read shows no usage, not 0. A model without a known price shows tokens and "no price known", and a total that leaves it out says so.
4. **Counted once.** Agents repeat usage: Claude Code writes the same response's usage on every content block, and a resumed or forked session copies its history. Each response is keyed, so it counts once however many files hold it.
5. **Nothing is sent anywhere.** Prices ship with Braid; there is no price lookup. `~/.braid/prices.toml` adds or replaces prices.
6. **It can be switched off.** `usage = false` in `~/.braid/settings.toml` stops Braid opening session files for usage, and so does a settings file it can't read.
7. **Hooks stay under 20 ms.** Everything here runs after the reply, on the agents' worker thread or later.

## O1 · Usage and cost

**Sources.** Every hook payload of both agents carries `transcript_path`.

| Agent | Record | Key | Fields |
| --- | --- | --- | --- |
| Claude Code | `type: "assistant"` with `message.usage` | `message.id` + `requestId` | `input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation.ephemeral_5m_input_tokens`, `cache_creation.ephemeral_1h_input_tokens`, `server_tool_use.web_search_requests`, `speed`, `inference_geo` |
| Codex | `type: "token_usage_record"`, else `event_msg` / `token_count` | `response_id`, else session + running total | `input_tokens` (includes cached), `cached_input_tokens`, `cache_write_input_tokens`, `output_tokens` (includes reasoning) |

Claude Code's subagents write their own files in `<session>/subagents/*.jsonl` beside the session file; they belong to the session. Entries of the `<synthetic>` model aren't responses and are skipped. The recorded Codex session behind our fixtures and this project's own Claude Code session (464 responses written as 1,070 entries) confirmed both shapes.

**Reading.** After an event, a thread of its own reads what each file gained since the last read (a byte offset per file, whole lines only), and looks once more 3 seconds later, because an agent may write a response down after its last hook. A file that shrank or was replaced is read again from the start; keys keep that harmless. If what was read can't be stored, reading goes back and tries again half a minute later. A first read of this project's own 24 MB session took 47 ms, a second look 0.3 ms.

**Storing.** `events.db` gains `usage` (one row per response: its key, session, agent, repo, time, model, token counts, whether it was served fast or in the US, and its cost) and `usage_files` (where reading stopped). Both are kept 180 days, and so are sessions, so that an older day still names them. When a key comes again, the row with the larger output wins. `cost` is in millionths of a dollar, worked out per response, since some models charge by the size of each prompt; NULL means no price is known, and is priced later if a price is added.

**Prices.** `crates/braid-agents/prices.toml` holds list prices with the page and the date they were read. A model ID matches exactly, after removing a provider prefix (`us.anthropic.`), a date (`-20261101`) and a context tag (`[1m]`). `claude-opus-5` never stands in for `claude-opus-5-6`.

**Accepted when** a session's totals equal its responses counted once across repeated entries, subagents, a resumed copy and a half-written last line, each covered by a test; and a model without a price is never shown as costing $0.

## O2 · Session timeline

`events.db` already logs every hook event. A timeline groups a session's events into **turns** (from a prompt to the end of the turn):

- the turn's length, time spent waiting on the person, and its usage;
- files read and edited, with lines added and removed;
- commands, as the redacted text the permission request already uses, with how long each took and whether it failed;
- the commits sealed during it.

A run of the same kind of step on the same file folds into one row ("Edited `useCart.ts` 4 times, +38 −6"). Prompts show as "You sent a prompt" with the time: the words were never stored.

**Accepted when** a recorded session replays into the right turns, folds and durations; events that arrive late or without a pair don't break it; and a timeline of 5,000 events answers in under 50 ms.

## O3 · Commits and sessions, both ways

- **From a commit:** its details name each session that wrote lines in it, with agent, model, lines and evidence grade. Choosing one opens the session if Braid still has it, and says so if it doesn't.
- **From a session:** the commits that hold its lines, newest first, each opening in the Repository view; and its **outcome**: lines it wrote, lines committed, lines not committed yet.

Links come from the sealed notes (`refs/notes/ai` names the session key), so they survive amend, rebase, squash and cherry-pick with the notes, and they cover commits sealed before this was built. The way back is read from the same notes, once per change of the notes ref, instead of being kept in a second table that a rewrite could leave wrong. Only commits a branch, tag or worktree still reaches count, and not one that a rebase or amend replaced while a remote branch still has it: the new commit's Braid note names the commits it `replaces`. Undo the rebase, and the old ones count again. A line cherry-picked into two commits was written once, so committed never exceeds written.

**Accepted when** a commit made from two sessions' work links to both, and both links still hold after the commit is amended and rebased, tested against real git.

## O4 · Overlap warnings

The collision radar of `03-architecture.md`, levels 1 to 3, for every pair of live checkouts of a repo (its main checkout and its worktrees):

1. **Footprint.** What a checkout changed, as line ranges per file, against the **pair's own merge base**: `git diff -U0 <base>` run in each checkout includes uncommitted work, and gives both sides' ranges in the same coordinates, so nothing needs mapping. Untracked files count whole.
2. **Same file** (quiet): both changed it, in different places.
3. **Same lines** (warning): their ranges touch.
4. **Conflict** (critical): `git merge-tree --write-tree` of the two states can't merge the file. Uncommitted work goes in as a temporary tree, written through a temporary index into a temporary object folder, so no checkout, index, ref or object store changes.

Lines that touch and still merge are the same change made twice, so they stay quiet. "Same lines" is what's left when Braid can't try the merge (git before 2.38).

Two sessions **in the same checkout** can't be told apart by git. They warn from their edits, while both are in the middle of a turn: one after the other is how people work.

**Whose work.** What a worktree changed since it parted from the main checkout is its own. A file that two worktrees differ in only because one has newer commits from the main checkout isn't a meeting of those two.

**When.** The watcher and the agents' hooks say which files changed; only the checkouts they're in are read again, and only their pairs compared. A trial merge runs only for a pair whose changes touch. Looks start at least 2 seconds apart, and at least five times as far apart as the last one took. A checkout in the middle of a merge or rebase, or one git fails in, keeps what was known of it until that ends; after a failure Braid looks again within seconds. The daemon pushes `overlaps` frames. Folder, lines and conflict appear on the region, on both agents' cards and in the inbox; a dismissed one stays away, across restarts, until it gets worse, and is forgotten once it's over. Two sessions in one folder come and go with their turns, so that dismissal lasts as long as both sessions do.

**Accepted when** overlapping edits in two worktrees warn within 5 seconds (the MVP criterion): about 2 seconds in the tests; a pair whose changes don't touch never reaches `merge-tree`; both checkouts, their indexes and the object store are byte-identical before and after a check; and a check of one pair stays under 50 ms: 39 ms with 40 shared files on an M-series Mac.

## O5 · The Agents lens

Colours each file by how recently an agent touched it: the last 5 minutes, 30 minutes, 2 hours, 8 hours, 24 hours. More recent is darker, on the lens scale that Changes uses, never an authorship colour. Folders and repos take their most recent file. Hovering names the agents, the time and the lines. Only writing counts, not reading. Work in a worktree shows on the repo's own files; a file only the worktree has counts for its folder. `events.db` rebuilds it after a restart.

**Accepted when** an agent's edit darkens its file within a second, it reads correctly in both themes and without colour (the legend and the hover say the same thing in words), and the map never moves.

## O6 · Overview

A **Usage** tab in the agents panel: today, 7 and 30 days; tokens and estimate per day, split by model, repo or agent; the sessions that used most; and what came of it (lines committed). Empty, partial and unpriced states are written out in words. Charts have a table behind them.

The columns are one hue, the lens scale's. The design system's other hues already say who wrote a line or what state something is in, so a split doesn't colour its parts: picking a row highlights its share of each day, and its words name it.

**Accepted when** the numbers equal the sum of their sessions, days follow the person's own time zone, and every chart can be read from the keyboard and by a screen reader.

## Where it is in the app

| Place | What it adds |
| --- | --- |
| Agents panel (`A`) | Inbox: overlaps first, then what waits on you. Fleet: usage and overlaps on each card. Usage (`U`) |
| A session's page | From its card, its marker, a commit or the Usage tab. Timeline, Files, Commits and Usage; Escape goes back to where it was opened from |
| Map | The Agents lens (`3`); a ring and a chip with the word on regions in an overlap; a ring on the markers of agents in a conflict |
| Details (`I`) | A region's overlaps, and which agents wrote in it in the last 24 hours |
| Repository | A commit's details name its sessions, with the evidence grade |

The browser tests are in `ui/e2e/observe.spec.ts`.

## Wire types

`WireSession` gains `usage: WireUsage | null` and `overlaps: number`.

```ts
interface WireUsage {
  input: number; output: number;
  cache_read: number; cache_write: number;
  requests: number;
  /** Millionths of a US dollar at list price; null when no response has a price. */
  cost: number | null;
  /** Responses left out of `cost` because their model has no known price. */
  unpriced: number;
}
```

| Route | Answers |
| --- | --- |
| `GET /v1/sessions/{id}` | `{ session, ws, reading, prices_read, models: (WireUsage & { model })[], files: { path, repo: string \| null, repo_name: string \| null, added, removed, edits, last }[], commits: SessionCommit[], outcome: { written, committed, changed, pending } }`; `reading` is false when usage is switched off |
| `GET /v1/sessions/{id}/timeline?before=&limit=` | `{ turns: Turn[], more: number \| null }`, newest first |
| `GET /v1/usage?ws=&starts=` | `{ reading, prices_read, first, days: { start, by: { model, repo, repo_name, agent, usage }[], commits, lines, mixed }[], sessions, session_count, elsewhere }`. `starts` is where each day starts, in milliseconds, worked out by the browser, so time zones and clock changes are exact |
| `GET /v1/overlaps?ws=` | `Overlap[]` |
| `POST /v1/overlaps/dismiss` | `{ ws, id, undo? }` → `{}` |
| `GET /v1/repos/{ws}/{repo}/commit/{sha}` | gains `sessions: { key, id: string \| null, name, model, lines, mixed, grade }[]` |

```ts
interface SessionCommit { ws: string; repo: string; repo_name: string; sha: string; subject: string; lines: number; mixed: number; at: number }
interface Turn {
  id: number; start: number; end: number | null;
  prompt: boolean;                      // a prompt started it
  waited: number;                       // ms spent waiting on the person
  usage: WireUsage | null;
  steps: Step[];
}
interface Step {
  kind: 'read' | 'edit' | 'run' | 'search' | 'web' | 'agent' | 'other' | 'wait' | 'commit';
  at: number; ms: number | null; count: number;
  failed: number;                       // how many of `count`
  files: string[]; text: string | null;
  added: number; removed: number;
  sha?: string; repo?: string;          // of a commit
}
type Level = 'file' | 'folder' | 'lines' | 'conflict';
interface Overlap {
  id: string; repo: string; repo_name: string;
  level: Level;                         // the worst of its files
  a: Side; b: Side;
  files: { path: string; level: Level; target: string[]; a: [number, number][]; b: [number, number][] }[];
  count: number;                        // files in all; `files` has at most 50
  since: number; dismissed: boolean;
}
interface Side { checkout: string; name: string; branch: string | null; main: boolean; sessions: string[] }
interface Heat {
  id: string;                           // a file, or anything that holds one
  at: number; added: number; removed: number; sessions: number;
  by: { session: string; name: string; place: string; at: number }[];  // at most four
}
```

Stream frames: `overlaps { ws, overlaps }`, and `heat { ws, all, nodes }` (all of it on subscribe, then what changed).

## Order

O1 → O3 → O2 (the timeline shows usage and commits) → O4 → O5 → O6. O4 and O5 depend on none of the others.

## Not in this phase

Reading prompts or replies; session replay on the map (v2); budgets that stop an agent, since Braid never answers for the person; usage of agents without a session file; anything shared with a team.
