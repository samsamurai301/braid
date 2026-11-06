# ADR-012: Agent capture and the provenance ledger

Status: Proposed · 6 Nov 2026. This extends ADR-001 and ADR-002.

## Context

v0.1's hook capture, ledger and notes were lost with its code. Agent lanes, the approval inbox, agents on the map and provenance all need them back. Agent hooks must answer in under 20 ms, Braid must never answer a permission prompt, and authorship has to survive rebase, amend, squash and cherry-pick. A probe against git 2.54 on 6 Nov 2026 showed how git reports each rewrite to hooks: `post-commit` also runs for every rebase pick (with `.git/rebase-merge` present), a squash inside `rebase -i` fires `post-rewrite amend` before the final `post-rewrite rebase`, `CHERRY_PICK_HEAD` is still present during a cherry-pick's `post-commit`, and `SQUASH_MSG` is present during `post-merge 1`.

## Decision

**Capture.** Agents run `braid hook claude-code` or `braid hook codex` as a command hook. The shim posts the payload to braidd (`/hooks/claude-code`, `/hooks/codex`) with the per-install token, prints nothing and always exits 0, so a hook can never approve, deny or block. braidd appends a redacted event to `~/.braid/events.db`, replies `{}` and does the work afterwards. Nothing has to be read before the reply: Claude Code's `PostToolUse` carries the file as it was before (`originalFile`) and the exact change (`structuredPatch`), and Codex's carries the patch. When braidd isn't running, the shim writes the edit to the ledger itself and spools the event for braidd to replay later.

**Privacy.** Events keep their kind, time, tool, repo-relative paths, line counts and a short, redacted summary of a permission request. Prompts and file contents are never stored. The ledger stores line hashes, not lines.

**Sessions.** One per agent session ID, in one of five states: idle, working, waiting (for permission or for input), ready (finished its turn) and ended. The inbox is the sessions that are waiting, plus finished turns not yet seen. Codex sends no "waiting for input" event, so its inbox items are permission requests and finished turns. A session belongs to the workspace whose repo shares its git common directory, so worktrees outside the workspace folder count.

**Ledger.** `~/.braid/ledger.db` holds the lines each session wrote and hasn't committed yet, per worktree and path: a whitespace-insensitive hash, a 64-bit simhash, the Git AI session key (`s_` plus 14 hex of SHA-256 over `tool:session_id`) and a trace ID. Lines are taken from what the tool inserted (a line diff of `old_string` and `new_string`, of the file before and after a `Write`, or the `+` lines of an `apply_patch`), so context lines are never claimed.

**Seal.** Git hooks (`post-commit`, `post-rewrite`, `post-merge`) run `braid git-hook`, which asks braidd to seal and seals in-process when braidd is down. Each line a commit adds is matched by hash against the ledger and then against source commits, newest first. An exact match is AI; a line close (by simhash) to an unmatched AI line is mixed, meaning an agent wrote it and a person changed it; anything else carries no claim and stays unknown. AI lines go into `refs/notes/ai` in the Git AI Standard v3 format. Braid's own facts about them go into `refs/notes/braid` as JSON: the evidence grade and Braid session ID per session key, and the mixed lines. Git AI has no place for either, and keeping them apart leaves the Git AI note clean.

**Rewrites carry by content.** Notes aren't copied; each rewritten commit is sealed again from its sources, so line numbers are recomputed against its own content. Amend and rebase (including squash, fixup, reorder and edit) take their sources from `post-rewrite`, and a `post-rewrite amend` inside a rebase is ignored because the final `rebase` mapping includes it. A cherry-pick's source is `CHERRY_PICK_HEAD`, else a noted commit with the same author and author date. `merge --squash` moves the squashed commits' attributions into the ledger at `post-merge`, as the Git AI spec puts it, "to the working state". `reset --soft` followed by a commit finds its sources in the reflog. `post-commit` does nothing while a rebase is in progress. Old notes are removed after an amend only, as the spec says.

**Blame.** `git blame --porcelain -w`, so a whitespace-only reformat doesn't take lines from their authors, then a note lookup by commit, original path and original line. Grades: A for sessions Braid captured, C for another tool's Git AI notes (its `h_` lines are human, grade C), U for everything else.

**Map.** Wire nodes carry AI, mixed and human line counts, summed for containers, so the existing versioned diffs stream authorship. Sessions travel as their own `sessions` frame on the same stream.

**Jump.** "Jump to session" asks braidd to bring the agent's terminal forward: `tmux select-window` and `select-pane` when it runs in tmux, then, on macOS, `open -b` with the bundle ID the hook inherited. It never types into the agent.

**Crates.** `braid-prov` (formats, ledger, seal, carry, blame) and `braid-agents` (hook adapters, sessions, events), both `MIT OR Apache-2.0`.

## Consequences

- Provenance is recorded even when Braid isn't open, and sealed at commit either way.
- Matching by content means a common line (a lone `}`) can match the wrong copy within one file. It is still the same session's line, so counts stay right; a per-line position can be off by a few lines in rare cases.
- Edits made through shell commands aren't captured yet. They stay unknown until the watcher's grade B fill arrives.
- A forge squash-merge rewrites history without running local hooks; `braid carry` remains the answer and is still to be built.
- The Git AI note written by Braid is readable by any tool that reads the standard; Braid's grades and mixed lines need `refs/notes/braid` to travel with it.
