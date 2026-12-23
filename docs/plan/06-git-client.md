# Braid · Phase 6 — The git client

Dec 18, 2026 · @Sam

## Summary

Braid becomes a complete git client, on a par with Fork and ahead of it where Braid already knows more: who or what wrote each line, which agent is working where, and how many repos move together. The same daemon that draws the map now stages, commits, branches, merges, rebases, resolves conflicts, fetches, pulls and pushes, and one new view, the **Repository view**, shows it beside the map in every shell.

The reason is the loop in Phase 2. Lena's day already runs through Braid until the moment she has to act on git: commit an agent's work, rebase a worktree branch, resolve the conflict the collision radar warned about, push. Today she leaves for Fork, Tower or a terminal at exactly those moments. A git client inside Braid keeps the whole loop in one window, and it is the most frequent thing a developer does after editing.

This doc covers why (with the field), the full parity matrix against Fork, what Braid adds, the architecture and API, the design, budgets, tests and seven milestones (G1 to G7). It changes the scope in Phase 2 and the schedule in Phase 5, recorded in ADR-013.

| Decision | Choice | Main reason |
| --- | --- | --- |
| Scope | Fork parity for everything one person does in a local repo, plus Braid's own edges | The loop stays in one window; half measures leave people in two apps |
| Engine | The git CLI, wrapped in `braid-git`, every write run as a recorded activity | ADR-011 already chose the CLI; it supports every operation, hook, signing setup and credential helper people have |
| Where the logic lives | In the daemon: status, graph lanes, diffs, partial patches, rebase plans, conflict sides | One place to test against real git; every shell gets the same behaviour; scripts can use the same API |
| UI | One new Repository view in the Svelte app, loaded as its own chunk | The initial download budget holds; the map stays the home |
| Network | Fetch, pull, push and clone only when the person asks; background fetch is opt-in | "No network calls the user did not configure" (CLAUDE.md) |
| Credentials | Git's own credential helpers and the system SSH agent; Braid stores none | Braid holds no secrets, and existing setups keep working |
| AI steps | Commit messages and reviews through the person's own agent CLI | ADR-008: no keys, no models of Braid's own |

## Why Braid takes this on

### The job

A new job joins the twelve in Phase 2:

| # | Job | Who | Moment | Served from |
| --- | --- | --- | --- | --- |
| J13 | When I act on code in git (stage, commit, branch, merge, rebase, resolve, push), I want to do it where I already see the map and my agents, so I don't keep a second app open and lose my place | Lena, Marco, Jonas | Direct, Review | G1 to G7 |

Every persona does this daily. Lena merges and rebases agent branches all day; Marco reads history and blame to understand risk; Jonas cherry-picks and rewords contributors' commits; Aisha needs a safe, undoable way to commit what her agent built.

### The field

Git clients are a mature category, and the good ones are paid and closed. Nobody in it knows about agents.

| Client | Platforms | Licence and price | Strengths | What it misses |
| --- | --- | --- | --- | --- |
| Fork | macOS, Windows | Closed, paid licence ($59.99) | Fast native UI, the most complete feature set, built-in merge tool and interactive rebase, quick launch | No Linux, closed source, one repo per tab, AI only as an add-on for commit messages, no idea which lines an agent wrote |
| Tower | macOS, Windows | Closed, subscription | Polished, undo for many actions | No Linux, subscription, no agent awareness |
| Sublime Merge | macOS, Windows, Linux | Closed, paid licence | Very fast, strong diff | Small set of workflow features, no agent awareness |
| GitKraken Desktop | macOS, Windows, Linux | Closed, freemium subscription | Graph, integrations, undo | Electron, heavy, account-centric |
| GitHub Desktop | macOS, Windows | MIT | Simple, free | Basic: no full graph, limited history editing |
| GitButler | macOS, Windows, Linux | Fair Source | Virtual branches, Tauri and Svelte | A different model of branches; not open source |
| lazygit | Terminal | MIT | Fast, keyboard driven | Terminal only, no graph view to speak of |

Braid's place: open source (Apache-2.0), on Linux as well as macOS, a full client rather than a basic one, and the only one that shows agents and AI provenance inside the git workflow.

### Where Braid wins over Fork

1. **Knows who wrote each line.** The commit list marks commits with sealed AI authorship; blame shows human, AI, mixed and unknown lines with evidence grades; commit details name the agent and session. Fork's blame only knows the committer.
2. **Agents and worktrees are first-class.** Fork can create a worktree; Braid gives every task its own worktree with setup scripts, parking, and the agent working in it on the map and in the inbox.
3. **Many repos as one workspace.** One window, every repo of the workspace in tabs, status and fetch across all of them, and the map shows where a commit lands.
4. **Undo.** Every write records what it moved: branches and tags, files and what's staged, the stash list, what a branch tracks. Commits, resets, merges, rebases, cherry-picks, stashes, Git Flow steps, branch deletions and discards can be undone, and what they take away is kept as git objects first, so it comes back. The last 30 are listed, each undoable by itself as long as nothing it moved has moved since.
5. **Review as a picture.** A commit, a branch or a compare opens on the map's Changes lens, then in the change story, before the diff.
6. **Open, scriptable, everywhere.** Apache-2.0; the same HTTP API the UI uses is there for scripts; the same UI runs in the desktop app, a browser tab and later VS Code.
7. **Neutral AI steps.** Commit messages and branch reviews run through whichever agent the person already uses (Claude Code, Codex), as Fork now does, but without favouring one vendor and with the result shown before anything is committed.
8. **Keyboard and screen reader first.** Every action has a key and a palette entry; every row, lane and hunk has an accessible name.

### What Fork does

The inventory below comes from Fork's macOS and Windows release notes and home page, read on 18 Dec 2026. It is grouped as Fork groups it. The parity matrix maps each item to Braid.

## Parity matrix

This table is the target. What is still missing from it is in `06a-git-client-audit.md`.

Status: **G1–G7** is the milestone that brings it; **Edge** marks where Braid goes further; **Out** is deliberately not built, with the reason.

### Repositories and windows

| Fork | Braid | When |
| --- | --- | --- |
| Open a repo by dialog or drag and drop | "Add a workspace" already maps any folder of repos; a single repo works the same | Built |
| Create a new local repo | `POST /v1/init`, then added to the workspace | G6 |
| Clone (HTTPS or SSH) with progress and test connection | Clone dialog: URL, folder, progress as an activity, then added to the workspace | G4 |
| Clone from GitHub, GitLab or Bitbucket account lists | Through the `gh` and `glab` CLIs if installed and signed in | G7 |
| Tabs per repo, colour tags, rename, close, restore closed tab | Repo tabs in the Repository view for every repo of the workspace, with branch and change badges; tabs follow the workspace | G1 |
| Repository manager with folders and groups | Braid workspaces and groups from `braid.toml` (Edge: groups are derived from the repos) | Built |
| Workspaces of many repos | The Braid workspace (Edge: status and fetch across all repos) | Built, G4 |
| Activity manager (git commands and output) | Activity panel: every git command Braid ran, with output, progress and cancel | G4 |
| Bundled or custom git instance | The system git; its version is checked at start | G1 |
| Repository benchmark | Not a feature. The budgets below are measured by `scripts/budgets.sh`, and on a smaller repo in CI | Out |
| Repository search | Palette search over repos, branches, commits and files | G1 |

### History and graph

| Fork | Braid | When |
| --- | --- | --- |
| Commit graph with coloured lanes | Lanes computed in the daemon, drawn per row; colours from the lens scale family, never authorship colours | G1 |
| Topological or date order; first-parent view | `order=topo|date`, `first_parent=1` | G1 |
| Branch labels in lane colours, HEAD, tags, remotes, stashes in the list | Ref labels on rows; stashes as rows when shown | G1 |
| Collapse merges, collapse all | Collapse a merge's second-parent side; all at once; remembered per repo | G6 |
| Hide branches, filter to the active branch, multi-branch filter | Scope: all, HEAD, or chosen refs; hidden refs remembered per repo | G1 |
| Show lost commits (reflog) | Reflog view and "show reflog commits" in the graph | G1 |
| Compare two commits or branches, compare with local changes | Select two rows, or a ref against HEAD; diff `base..tip`; working tree compare | G1 |
| Search by message, author, SHA, path, diff content; recent queries | `q`, `author`, `path`, `content` filters; SHA prefixes jump straight to the commit | G1 |
| Highlight commits to push and to pull | Rows ahead of or behind upstream are marked | G1 |
| Relative or absolute dates, author column | Columns: graph, subject, author, date, SHA; resizable | G1 |
| Avatars from Gravatar or GitHub | Monogram avatars, no network calls (Out for remote avatars: privacy rule) | G1 |
| Issue references as links | Issue patterns per repo in `.braid/links.toml`, opened in the browser | G6 |
| Commit details on space | Quick look on space | G1 |
| — | Edge: an AI mark on commits whose sealed note records agent lines, and the share in details | G1 |

### Commit details and diffs

| Fork | Braid | When |
| --- | --- | --- |
| Details: parents, children, refs, author, committer, signature | Same, plus authorship from `refs/notes/ai` (Edge) | G1 |
| File list and tree | List and tree, with filter | G1 |
| Inline and side-by-side diff | Both, switchable, remembered | G1 |
| Word-level highlights | Changed words highlighted within paired lines | G1 |
| Ignore whitespace, show whitespace, context lines | `ws=all|change|eol`, visible whitespace toggle, context 0–25 | G1 |
| Syntax highlighting | A small built-in highlighter for the languages on the map's language tiers | G6 |
| Image diff: side by side, swipe, onion skin | Image diffs from blobs, three modes | G6 |
| Large file and binary handling | Binary files show sizes; diffs over 5,000 lines load on request | G1 |
| Search in diff, next and previous change | Find in diff; `n` and `N` for next and previous hunk | G1 |
| Copy as patch; open in external diff tool | Copy as patch; external tool through `git difftool` config | G6 |
| Submodule diffs with commit list | Submodule pointer changes list the commits between | G6 |
| Reveal line in editor | Open file at line in the configured editor | G6 |

### Working copy and commits

| Fork | Braid | When |
| --- | --- | --- |
| Stage and unstage files, by list, drag or double-click; stage all | Same, plus keys `s` and `u` | G2 |
| Stage, unstage or discard hunks and single lines | Selections of lines or hunks, applied as a patch the daemon builds and checks | G2 |
| Discard file, hunk or line | Same; Edge: discarded content is saved as git objects and can be restored | G2 |
| Commit with subject and description, amend, sign-off | Same; subject length guide | G2 |
| GPG signing | `-S` follows `commit.gpgsign`, with a per-commit toggle; SSH signing works too because git does it | G2 |
| Commit templates, recent messages | `commit.template` honoured; last 20 messages | G2 |
| Spell check | The browser's own spell check on the message field | G2 |
| Skip hooks; hook output shown | "Skip hooks" option; hook output in the activity | G2 |
| Commit and push | One shortcut | G4 |
| Warning on committing in detached HEAD, on amending a pushed commit | Both warnings | G2 |
| Add to .gitignore, template picker | Ignore file, folder, extension or any pattern, with what it matches shown first; Braid's own templates, adding only missing lines | G2, G6 |
| Partial stash of selected files | Stash the picked files and nothing else, staged and new ones too | G3 |
| Save changes as a patch, apply a patch | Patch save and apply, with a check first | G6 |
| AI commit message (Claude Code, Codex, Cursor) | "Write message with" the person's agent CLI; shown for editing, never committed unseen | G7 |

### Branches

| Fork | Braid | When |
| --- | --- | --- |
| Create, check out, rename (also on the remote), delete (many, local and remote) | All of these | G3 |
| Check out a remote branch, creating a tracking branch | Same | G3 |
| Check out a remote branch as a worktree | Through Braid's worktree lifecycle (Edge: setup scripts, park) | G3 |
| Track or change upstream | Same | G3 |
| Merge: fast-forward, no-fast-forward, squash, no-commit | All | G3 |
| Rebase onto a branch or commit, from root, `--update-refs` | All | G3 |
| Fast-forward without checking out, many at once | Same | G3 |
| Drag a branch onto another to merge or rebase | Drag in the sidebar, with a keyboard equivalent | G5 |
| Ahead and behind counts | On every branch with an upstream | G1 |
| Select stale branches (merged or gone upstream) | "Clean up branches" lists merged and gone branches | G6 |
| Branch folders by `/` | Tree by `/` | G1 |
| Warn when a merge, rebase, cherry-pick or revert will conflict | A dry run with `git merge-tree` before the operation | G5 |

### Tags

| Fork | Braid | When |
| --- | --- | --- |
| Create lightweight or annotated, signed; push on create | All | G3 |
| Delete many, locally and on remotes; push one or many | All | G3, G4 |
| Check out a tag; tag details | Both | G3 |
| Natural and semver sorting | Version sort | G1 |

### Stashes

| Fork | Braid | When |
| --- | --- | --- |
| Stash with message, untracked files, keep index | All | G3 |
| Apply, pop, drop many; restore staged state | All | G3 |
| Stash of selected files | Same | G3 |
| Stashes in the sidebar and graph; compare a stash with local changes | Same | G1, G3 |
| Rename a stash | Same (drop and store again with the new message) | G6 |
| Stash and reapply around pull, rebase, checkout | `autostash` options | G3, G4 |

### Remotes

| Fork | Braid | When |
| --- | --- | --- |
| Fetch (one, all, prune, tags), pull (merge or rebase), push (many branches, tags, force-with-lease, force) | All, with progress and cancel | G4 |
| Background fetch | Opt-in setting, off by default (network rule) | G4 |
| Add, edit, rename, remove remotes; test connection | All; test runs `git ls-remote` | G4 |
| Push to a different remote branch name; set upstream on first push | Both | G4 |
| Delete remote branches | Same | G4 |
| Warn on unpushed submodule commits | Same | G6 |

### Conflicts and rewriting

| Fork | Braid | When |
| --- | --- | --- |
| Built-in merge conflict resolver, two or three columns, manual editing | Three-way resolver: ours, theirs, base, result; take a side per conflict or edit | G5 |
| Branch names instead of ours and theirs | Same | G5 |
| Merge state bar with continue and abort | One banner for merge, rebase, cherry-pick, revert and bisect: continue, skip, abort | G5 |
| External merge tools | `git mergetool` with the configured tool | G6 |
| Interactive rebase: reorder by drag, squash, fixup, reword, edit, drop; multiselect | All; keyboard reordering; Edge: preview of the result before it runs | G5 |
| Backup during rebase | Edge: every rewrite can be undone in one step | G5 |
| Cherry-pick (many, `-x`, merges), revert (merges) | All | G3 |
| Reset branch soft, mixed or hard; reset a file to a revision | All | G3 |
| Bisect: good, bad, skip, labels in the graph | All | G5 |

### Blame, file history, reflog

| Fork | Braid | When |
| --- | --- | --- |
| Blame with timeline, navigation to commits | Blame with commit per line; Edge: authorship kind and evidence grade per line | G1 |
| File and folder history across renames; history of selected lines | File history (`--follow`); line history with `-L` | G1, G6 |
| Reflog | Reflog of HEAD and any branch | G1 |

### Breadth

| Fork | Braid | When |
| --- | --- | --- |
| Submodules: list, update, init, add, remove, open | List, update, init, sync; open as its own repo | G6 |
| Worktrees: create, list, remove | Built (Edge: setup, park, agents in them) | Built |
| Git LFS: status, locks, prune, image preview | Status, locks, prune, through `git lfs` if installed | G6 |
| Git Flow | Built-in Git Flow on plain git commands (no `git-flow` binary needed) | G6 |
| Custom commands with variables and forms | User commands in `~/.braid/commands.toml`; repo commands only after the person reads and trusts them | G6 |
| Quick launch (⌘P) | The command palette (⌘K) gains every git action, branch, commit and file | G1 onward |
| Statistics and treemap | Edge: the map is the treemap; commit statistics by author, weekday and hour | G6 |
| Open in editor, terminal, file manager | Same, for the repo or a file | G6 |
| GitHub, GitLab, Bitbucket, Azure accounts; PR create and list; notifications | PRs through `gh` and `glab` (list, create, check out); no accounts in Braid | G7 |
| SSH key manager | Out: Braid stores no keys; the system SSH agent and git config stay in charge | Out |
| Themes | Light, dark, system (built) | Built |

## Architecture

### Layers

```
Svelte Repository view  ──HTTP /v1/repos/…──►  braidd: repo module  ──►  braid-git  ──►  git CLI
         ▲                                         │   activities, per-repo lock, undo log
         └──── WebSocket frames: repo, activity ◄──┘
```

- **`braid-git`** gains one module per area: `status`, `refs`, `log` (with `lanes`), `diff`, `stage`, `commit`, `ops` (merge, rebase, cherry-pick, revert, reset, op state), `stash`, `remote`, `conflict`, `bisect`, `submodule`, `patch`. Each function runs git with `-z` and `--end-of-options` where git supports it, and parses the output; nothing in it knows about HTTP.
- **`braidd`** gains a `repo` module: routes, the per-repo write lock, activities, the undo log and the frames. Every route resolves `{ws}/{repo}` to a repo root the workspace already serves; nothing reaches a path the person hasn't mapped.
- **The UI** gains `ui/src/lib/repo/`: a lazy-loaded Repository view with its own state, API client and components.

### Addressing

Every repo route is `/v1/repos/{ws}/{repo}/…`, where `{ws}` is the workspace ID and `{repo}` the repo's node ID from `/v1/workspaces`. A linked worktree of that repo is chosen with `?wt=<path>`; the path must be one `git worktree list` reports for the repo, so the parameter can't point anywhere else.

### Reads

| Route | Answers |
| --- | --- |
| `GET state` | HEAD, upstream with ahead and behind, the operation in progress, change counts, stash count |
| `GET status` | Every changed, untracked and conflicted path (porcelain v2) |
| `GET refs` | Branches, remotes with their branches, tags, stashes, worktrees, submodules |
| `GET log` | Commits with parents, ref labels and AI marks, plus graph rows; filters below |
| `GET commit/{sha}` | Full details, changed files with line counts, signature, authorship summary |
| `GET diff` | Structured diff for the working tree, the index, a commit, a range, a revision against the files on disk, or a stash |
| `GET compare` | Two revisions (`from`, `to`) resolved, and how many commits each has that the other doesn't |
| `GET blob` | Raw bytes of a file at a revision, in the index or on disk (images, binaries) |
| `GET blame` | Lines with commit, author, time, authorship kind, grade and agent |
| `GET history` | Commits touching a path, following renames |
| `GET reflog` | Reflog entries of HEAD or a branch |
| `GET conflict` | Base, ours, theirs and the current result for one conflicted file |
| `GET rebase/plan` | Commits an interactive rebase onto a revision would replay |
| `GET map` | How many lines a `diff` changes in each region of the map, for the Changes lens; `from=branch&sha=<ref>` takes what a branch changed since it left the default one |
| `GET patch` | Any `diff` as patch text: `from` and its companions, `paths` a JSON list; one commit comes as `git am` takes it |

`log` takes `limit` (default 500, at most 5,000), `order` (`topo` or `date`), `scope` (`all`, `head` or `refs` with `refs=<full names separated by spaces>`), `hide` (refs left out of `all`, written the same way; `refs/remotes/origin/*` hides a whole remote, `refs/stash` the stashes, which are otherwise one row each, labelled `stash@{n}`), `first_parent`, `reflog`, and the search filters `q` (message, case-insensitive; a SHA prefix of 4 or more brings back the whole history around its commit instead, named in `found`), `author`, `path` and `content` (commits whose diff adds or removes text matching it, `-G`).

### Writes

Every write is a `POST` with a JSON body, runs under the repo's write lock, is recorded as an activity, and answers with:

```ts
interface WriteResult {
  ok: boolean;            // false when it stopped on conflicts
  activity: string;       // the activity ID
  sha?: string;           // the new HEAD or commit, when there is one
  conflicts?: string[];   // paths, when it stopped on conflicts
  undo?: string;          // an undo entry ID, when it can be undone
}
```

A page may pick the activity's ID and send it as the `x-braid-activity` header (letters, digits and dashes, 4 to 64), so it can cancel a write before that has answered; a cancelled write answers 409 with `cancelled: true`.

Refusals (a bad name, a dirty tree where a clean one is needed) answer 422 with `{ error }`; git failures answer 500 with `{ error, output, activity }`. Names are checked with `git check-ref-format`, revisions are resolved to SHAs before use, and paths always follow `--`, so nothing a person types can become a git option.

| Route | Body |
| --- | --- |
| `stage`, `unstage`, `discard` | `{ paths: string[], all?: bool }` |
| `lines` | `{ path, from: 'work'|'index', action: 'stage'|'unstage'|'discard', key, lines: [hunk, line][] }` |
| `commit` | `{ message, amend?, signoff?, sign?: bool|null, no_verify?, allow_empty? }` |
| `checkout` | `{ rev, create?: string, track?: bool, stash?: bool }`; 409 with `in_the_way: string[]` when it would write over local changes to those files, and `stash: true` takes the changes along (`ok: false` when they don't fit there: the stash keeps them). `branch/create` with `checkout` does the same |
| `branch/create`, `branch/rename`, `branch/delete`, `branch/upstream`, `branch/ff` | `{ name, at, checkout? }`, `{ from, to, on_remote?: "origin/feat" }`, `{ names, force?, on_remotes?: ["origin/feat"] }` (with the branches they track on remotes, refused when one changed since the last fetch or another branch tracks it; all of them or none; 409 with `unmerged: { name, commits }[]` when some have commits no other branch has), `{ branch, upstream: string|null }`, `{ branch, to? }` or `{ branches }` (each to its upstream, all or none) |
| `tag/create`, `tag/delete`, `tag/push` | `{ name, at, message?, sign? }`, `{ names, remote? }` (on the remote first), `{ remote, names }` |
| `merge` | `{ rev, ff: 'auto'|'no'|'only', squash?, no_commit?, message? }` |
| `rebase` | `{ onto, steps?: Step[], autostash?, update_refs?, autosquash? }` |
| `cherry-pick`, `revert` | `{ shas, x?, mainline?, no_commit? }` |
| `reset`, `reset-file` | `{ to, mode: 'soft'|'mixed'|'hard' }`, `{ path, rev }` |
| `stash/push`, `stash/apply`, `stash/drop` | `{ message?, paths?, untracked?, keep_index? }` (with `paths`, those files' changes only, new files included), `{ index, pop?, reinstate_index? }`, `{ indexes, shas? }` (with `shas`, refused when an index names another stash by now) |
| `op` | `{ action: 'continue'|'skip'|'abort', message? }` |
| `resolve` | `{ path, take?: 'ours'|'theirs', content?: string, delete?: bool }` |
| `remote/add`, `remote/edit`, `remote/remove`, `remote/delete-branch` | `{ name, url }`, `{ name, new_name?, url?, push_url? }`, `{ name }`, `{ remote, names }` (all or none, refused when one changed since the last fetch) |
| `remote/test` | `{ name }` (its fetch URL, and its push URL when that's another) or `{ url }` for one that isn't a remote yet; `output` says how many branches it has. No lock: it changes nothing |
| `fetch`, `pull`, `push` | `{ remote?, prune?, tags? }`, `{ remote?, branch?, rebase?, autostash? }`, `{ remote, branch, to?, force: 'no'|'lease'|'force', tags?, set_upstream? }` |
| `push/branches` | `{ branches: { branch, remote, to, track? }[] }` (never forced; when a remote refuses one, the error names it and those that went) |
| `bisect` | `{ action: 'start'|'good'|'bad'|'skip'|'reset', rev? }` |
| `ignore` | `{ pattern, where: 'gitignore'|'exclude' }` |
| `undo` | `{ id }` |
| `submodule`, `submodule/open` | `{ action: 'update'|'init'|'sync', paths? }`; `{ path }` makes the submodule in the repo's own checkout a repo of the workspace, unless it is one, and answers `{ repo, name, added }` (G6) |
| `patch/save` | `{ from, sha?, base?, index?, parent?, paths, to }`: writes a new `.patch` or `.diff` file, never over one (G6) |
| `patch/check`, `patch/apply` | `{ patch }`, or `{ base64 }` when it isn't UTF-8. The check answers `PatchCheck`; applying changes files on disk only and can be undone (G6) |

Workspace level: `POST /v1/clone { url, into, name?, ws?, via?: 'gh'|'glab', host? }` (with `via`, `url` is `owner/name` and the CLI clones it) answers `{ ok, activity, path, added }`, `added` only when the clone is one of the workspace's repos, and `POST /v1/init { path }` (G4, G6); `GET /v1/git` answers `{ version, problem }`, why the git on this machine won't do, in words, or null; `GET /v1/forge/repos?cli=gh|glab&host=` lists what the person can clone, up to 500, `{ repos: { name, about, private, fork, archived }[], more }` (G7); `GET /v1/activity?ws=` and `POST /v1/activity/{id}/cancel`; `POST /v1/fetch { ws, prune? }` fetches every repo of a workspace, four at a time, as one activity, and answers `{ ok, activity, fetched: string[], failed: { repo, error }[], without_remotes: string[] }`; `GET` and `POST /v1/settings/git { fetch_every: number|null }`, the minutes between background fetches.

### Live updates

Two new stream frames, so open views refresh without polling:

- **`repo { ws, repo }`**: something in this repo changed (a write through Braid, or the watcher saw the index, HEAD or a ref move). The view refetches what it shows. The watcher already sees ref moves; it learns to report index changes for this frame only, without touching the map.
- **`activity { ws, activity }`**: an activity started, printed, or ended. Output keeps the last 16 KB; progress comes from git's own `--progress` lines.

The view also refetches `state` and `status` when the window regains focus, as Fork does, which covers edits made in other tools between watcher events.

### The commit graph

The daemon lays out lanes over the commits it returns, in one pass, so the UI only draws:

1. Keep a list of lanes, each waiting for one SHA (or free).
2. For each commit in order: its lane is the first lane waiting for it, or the first free lane. Every other lane waiting for the same commit joins it here and is freed.
3. The commit's lane now waits for its first parent. Each further parent joins a lane already waiting for it, or takes the first free lane.
4. A commit with no parents frees its lane.

Each row carries the node's lane and colour, and its lines: through lines (top to bottom, same lane), lines into the node from lanes that joined, and lines out of the node to its parents' lanes. Lanes never shift sideways, so a line is always straight or a single bend, and rows can be drawn independently, which makes virtual scrolling trivial. A lane keeps its colour along its first-parent chain; new lanes take the next of eight colours. On a filtered list (a search), parents outside the list are not drawn and the graph is replaced by a plain marker column, as Fork does.

### Diffs and partial staging

Diffs come from `git diff --no-color --no-ext-diff -p` (with `-M` for renames, `--src-prefix`/`--dst-prefix` fixed, and `-z` where it applies) parsed into files, hunks and numbered lines. Each file carries a `key`, a hash of its diff text.

To stage, unstage or discard a selection, the UI sends the file's `key` and the chosen `[hunk, line]` pairs. The daemon recomputes the diff, refuses with 409 if the key changed (the file moved under the person's feet), builds a patch containing only the chosen lines, and applies it:

- **Stage**: from the working-tree diff, `git apply --cached`. Unchosen `-` lines become context; unchosen `+` lines are dropped; hunk headers are recounted.
- **Unstage**: from the index diff, `git apply --cached --reverse`, built the same way.
- **Discard**: from the working-tree diff, `git apply --reverse` on the working tree, after the file's current content is saved as a blob for undo.

This is the same transformation `git add -p` performs when editing a hunk, and the tests compare the two.

### Operations and their state

An operation in progress is read from the git directory: `MERGE_HEAD` (merge), `rebase-merge/` or `rebase-apply/` (rebase, with step, total, onto and the branch being rebased), `CHERRY_PICK_HEAD`, `REVERT_HEAD`, `BISECT_LOG`. The banner offers what git offers for each: continue, skip (rebase, cherry-pick, revert), abort. Continue runs with `GIT_EDITOR=true` (or the message the person wrote), so git never waits for an editor nobody sees.

### Interactive rebase

The UI shows the plan from `rebase/plan`, oldest first, and the person reorders it and sets an action per commit, or for several picked ones at once (set an action, move, drag, or squash together into the oldest). The daemon writes the todo list itself and runs `git rebase -i` with `GIT_SEQUENCE_EDITOR` set to copy that list in, so git does the rebase and nothing is reimplemented. New messages for reword and squash become `exec git commit --amend -F <file>` lines after the commit, so no editor opens. `edit` stops with the banner showing; `--autosquash` and `--update-refs` pass through. Before it starts, the daemon records every ref the rebase can move, so the whole rebase can be undone.

### Conflicts

For a conflicted path, the daemon reads stages 1, 2 and 3 from the index (`git show :1:path` and so on) and the file on disk with its markers. The UI parses the markers into conflict blocks with ours, theirs and base, labelled with branch names (from `MERGE_HEAD`, the rebase's onto and head names). The person takes a side per block, takes both, or edits the result; `resolve` writes the result and stages it. Deleted-by-one-side conflicts offer keep or delete.

### Remotes, credentials and the network

Network commands run only when the person asks, or on the opt-in background fetch. Git keeps its own credential helpers and SSH setup; Braid sets `GIT_TERMINAL_PROMPT=0` so nothing hangs on a hidden prompt, and turns an authentication failure into a plain message: "Git couldn't sign in to origin. Set up a credential helper or SSH key, then try again." Progress lines (`Receiving objects: 45%`) become the activity's progress. Cancel kills the git process; git cleans up after itself.

### Safety

- **Confirmations** for anything that loses work: discard, hard reset, force push, branch deletion of unmerged work, dropping stashes, aborting an operation. The confirmation says what will be lost in numbers ("Discard 14 changed lines in `cart.ts`?").
- **Background fetch** is off until the person turns it on ("Fetch in the background…", or `fetch_every_minutes` in `~/.braid/settings.toml`). It then fetches every repo of every workspace whose turn it is. It never asks for a password (`BatchMode` for ssh, no askpass), never touches branches, files or `FETCH_HEAD`, stops after five minutes, and makes way for the person's own fetch, pull or push. Each repo keeps one entry in the activity panel for it.
- **Undo log**: before a write that moves refs or discards changes, the daemon records the old values (and blobs for discarded content) under `~/.braid/undo/`. Undo puts them back if nothing has moved since; otherwise it says what changed and does nothing. A write that changes files without moving a branch (a stash, a squash merge, a patch) records the whole working copy as trees: the files, the index and new files. Staging, remotes and anything that happens on a remote record nothing.
- **One writer per repo**: writes wait for the repo's lock, so two clicks can't race git's own index lock.
- **No surprise network**: listed above.

### Provenance in the git client

- `log` marks commits that have a note in `refs/notes/ai` (one `git notes list` per request, cached by notes ref SHA).
- `commit/{sha}` summarises that note: AI lines, the agents and sessions.
- `blame` uses `braid-prov`'s blamer, so lines carry kind, grade and agent, with uncommitted agent lines from the ledger.
- Commits made through Braid run the repo's hooks, so Braid's own provenance hooks seal them like any other commit.

## Design: the Repository view

The map stays home. The Repository view sits beside it, switched from the top bar ("Map", "Repository") or with `g r` and `g m`, and opened on a repo from the map, the palette or a worktree card.

### Layout

```
┌ top bar: Braid · workspace · [Map | Repository] ······························ fetch · pull · push ┐
├ repo tabs: web (main ↑2) · api (feat/x •3) · sdk ·······································┤
├ banner when an operation is in progress: "Rebasing feat/x onto main: step 3 of 7, 2 conflicts" ┤
│ sidebar           │ commit list: graph │ subject + refs │ author │ date │ sha            │
│  Local changes 3  │ ─────────────────────────────────────────────────────────────── │
│  All commits      │ details: message, parents, authorship │ files │ diff            │
│  Branches ▾       │                                                                  │
│  Remotes ▾        │  (Local changes: unstaged | staged | commit box │ diff)          │
│  Tags ▾           │                                                                  │
│  Stashes ▾        │                                                                  │
│  Worktrees ▾      │                                                                  │
│  Submodules ▾     │                                                                  │
└───────────────────┴──────────────────────────────────────────────────────────────────┘
```

- **Sidebar**: a tree with arrow-key navigation and type-to-filter. Each item has a menu (button and right click) with its actions.
- **Commit list**: virtual rows of `--space-7` height; the graph column draws lanes in SVG per row; ref labels use `bd-badge` variants; the AI mark uses the AI hatch, never colour alone.
- **Details**: message, people, parents (clickable), signature, authorship summary with the AuthorshipKey; the file list with status letters; the diff.
- **Local changes**: unstaged and staged lists, each with stage or unstage all; the diff with selectable lines; the commit box with subject, description, amend, sign-off, sign, skip hooks.
- **Diff**: line numbers, `+`/`-` marks as well as colour (for colour-blind readers, as Fork learned), word highlights, inline or side by side, whitespace and context controls, hunk actions.
- **Dialogs**: the native `dialog` element, focus trapped, `Escape` closes, the primary action named by its verb ("Create branch", "Push 3 commits").

### Keys

| Key | Action |
| --- | --- |
| `g r`, `g m` | Repository view, map |
| `⌘K` / `Ctrl K` | Palette: every action, branch, commit, file |
| `j` `k` or arrows | Move in the list; `Enter` opens; `Space` quick look |
| `Tab` | Sidebar, list, details, diff in turn |
| `s`, `u`, `x` | Stage, unstage, discard (file, hunk or selected lines) |
| `c` | Focus the commit message; `⌘Enter` commits; `⌘⇧Enter` commits and pushes |
| `b`, `t`, `m`, `r` | New branch, new tag, merge into current, rebase current onto |
| `f`, `l`, `p` | Fetch, pull, push |
| `n`, `N` | Next and previous hunk |
| `/` | Search commits |
| `⌘Z` / `Ctrl Z` outside text fields | Undo the last git action |

### Copy

- Buttons say what happens, with counts: "Push 3 commits to origin/main", "Stage 2 lines", "Discard 14 lines".
- Errors say what git said and what to do: "Push was rejected: origin/main has 2 commits you don't have. Pull first, or push with lease."
- The banner names branches, never "ours" and "theirs": "Merging feat/cart into main: 2 files have conflicts."

## Budgets

| What | Budget | Measured |
| --- | --- | --- |
| First 500 commits with graph, 100,000-commit repo, daemon warm | Under 150 ms | 46 ms (5 git commands) |
| Opening that repo: the list, then HEAD's commit and its first diff, while the rest of the view loads | Inside the same 150 ms | 92 ms (38, with the rest of the view) |
| Status, 10,000-file repo | Under 100 ms | 29 ms (1) |
| Commit details and diff, 1,000 changed lines | Under 100 ms to the first paint | 22 ms (6), and then the paint |
| Scrolling the commit list | 60 fps: only visible rows are in the page | Not measured in frames. A test holds the page to the rows in view |
| Diff of 5,000 lines | Renders in under 200 ms; larger diffs load on request | Read in 10 ms (1). The first 200 rows are laid out 80 to 89 ms after the click, inline and side by side; the rest follow a step per frame. On CI's runner, without a graphics card: painted after 186 and 134 ms, all of it after 1.3 and 0.9 s, and scrolling at 14 and 16 ms a frame (median; 95th percentile 42 and 28) |
| Staging a selection | Under 150 ms round trip | 35 ms (6) |
| Initial UI download | Still under 500 KB gzipped: the Repository view is its own chunk, loaded when first opened | 210 KB |
| Daemon overhead per git command | Under 10 ms beyond git's own time | Under 1 ms |

`scripts/budgets.sh` makes the repo with `git fast-import` and measures through the routes in-process: git, the daemon and the JSON, but no socket and no painting. The numbers are the middle of nine runs of the release build on an M4 Pro with macOS 27.2 and git 2.54 (23 Dec 2026), while the machine also did other work (load 7 on 12 cores); another round at twice the load came to 54, 97, 42, 25, 13 and 41 ms. `cargo test` runs a tenth of the size in CI against twice the budgets, and holds the number of git commands per answer close, which no slow runner blurs. `ui/scripts/budget.ts` watches the download.

The first time ever is over budget: 310 to 380 ms for the list and 100 to 210 ms for status, once per repo. Git orders commits by reading them all unless the repo has its commit graph, which `git gc` writes and a fresh clone lacks. After a list slower than 100 ms the daemon has git write it (`git commit-graph write`), in the background and once per start, unless `core.commitGraph` or `gc.writeCommitGraph` is off. In the same way, after a status slower than 75 ms it lets git note which files are unchanged after all, as `git status` in a terminal does: once for each state of the index, and never while a write runs. Its other reads take no lock.

## Testing

| Layer | What it proves | How |
| --- | --- | --- |
| `braid-git` end to end | Every operation does what git would do, conflicts and odd paths included | Temporary repos with scripted histories: paths with spaces, quotes and newlines, renames, binary files, merges, conflicts, detached HEAD, unborn branches, submodules |
| Partial staging | A line selection stages exactly what `git add -p` would | Generated selections compared with git's own result |
| Graph lanes | Lanes are stable and every parent link is drawn | Unit tests on recorded topologies (octopus merges, criss-cross merges, orphan branches) |
| Daemon routes | Addressing, validation, locks, undo and frames | In-process router tests with `tower`, no socket needed |
| UI logic | Drawing helpers, line selection, word diff, marker parsing, the sidebar tree | Vitest |
| UI end to end | The Repository view works on a real repo in both themes, by keyboard, and its areas measure right | Playwright in CI: read-only against Braid's own repo, and writing in a throwaway workspace (audit T1) |

## Milestones

Each milestone ends with something used daily on Braid's own repo. The exit check for the whole track: Sam uses Braid instead of Fork for a full week.

| Milestone | Scope | Done when |
| --- | --- | --- |
| G1 History | State, status, refs, log with graph and search, commit details, diffs (inline and side by side, word highlights, whitespace, context), blame with authorship, file history, reflog, compare, repo tabs, sidebar, palette entries | Braid's own history reads as in Fork: graph for all branches, any commit's diff, blame and file history, all by keyboard, in both themes |
| G2 Working copy | Stage, unstage and discard by file, hunk and line; commit with amend, sign-off, signing, skip hooks; ignore; recent messages; undo for discards | A day of commits on Braid's own repo made only through Braid, including partial commits |
| G3 Branches | Branches, tags, stashes, checkout, merge, cherry-pick, revert, reset, fast-forward, worktree from a branch | Every branch and stash action in the parity matrix works from the sidebar and the palette |
| G4 Remotes | Remotes, fetch, pull, push with progress and cancel, clone, activity panel, background fetch opt-in, commit and push | Pushing and pulling Braid's own branches works without a terminal, including a rejected push explained |
| G5 Rewriting | Interactive rebase, conflict resolver, operation banner, bisect, undo for ref moves, conflict dry runs, drag to merge or rebase | A rebase with a conflict, resolved and continued in Braid; undone again in one step |
| G6 Breadth | Submodules, LFS, Git Flow, patches, custom commands, image diff, syntax highlighting, statistics, open in editor and terminal, external tools, line history, issue links, init | Every Fork row marked G6 works |
| G7 Forges and AI | PRs through `gh` and `glab`; commit messages and branch review through the person's agent CLI | A PR created and an AI-written message committed, both shown before they happen |

Status on 23 Dec 2026: the core of every milestone is built, but the matrix is **not** complete. An earlier version of this line said it was; an audit found about 60 items missing, half built or faulty. They are listed and tracked in `06a-git-client-audit.md`, which is the source of truth until it is all ticked. G7's exit check, a pull request and an agent-written commit message made through Braid on a real repo, is also still to do.

## Out of scope, on purpose

- Storing credentials, generating SSH keys or signing in to forges: git, the SSH agent and the forge CLIs keep those jobs.
- Avatars from Gravatar or GitHub: they would send every author's email hash to a server. Monograms instead.
- A hosted service, notifications from forges, or anything multi-user.
- Background fetch by default.
- Reimplementing git operations: Braid drives git and parses what it prints.

## Risks

| Risk | Early sign | Response |
| --- | --- | --- |
| Parity takes over the roadmap | Map, fleet and review work stalls for git-client rows | G1 to G5 are the daily core; G6 and G7 rows wait behind MVP Musts if time runs short |
| Git output changes between versions | A parser test fails on a new git in CI | Parsers use porcelain and `-z` formats, which git keeps stable; the git version is checked at start, and below 2.38 (`braid_git::version::MINIMUM`, with the reasons) the app, `braid open` and `braidd`'s log say so |
| Partial staging corrupts the index | A selection stages something unexpected | The daemon recomputes and checks the diff key before applying; tests compare with `git add -p` |
| A write loses work | Undo can't restore something | Discards save blobs first; ref moves are logged; destructive actions are confirmed with numbers |
| The UI grows past the budget | Budget check fails in CI | The Repository view is a lazy chunk; no editor or highlighter libraries |
| Long hooks or network calls feel frozen | Writes that block the view | Every write is an activity with output and cancel; the view stays usable |

## Decisions

- Recorded in ADR-013: Braid is a full git client, built on the git CLI, with the logic in the daemon.
- The Phase 2 feature catalogue gains a "Git client" section; Phase 5 gains the G milestones, run alongside M2 and M3.
- "Will not build an editor or IDE" in Phase 1 stands: the conflict resolver edits one result, it is not an editor.

## Appendix: wire types

The daemon serialises exactly these shapes (snake_case keys, `null` for absent values unless marked optional). The UI keeps them in `ui/src/lib/repo/types.ts`.

```ts
// GET /v1/repos/{ws}/{repo}/state
interface RepoState {
  root: string;                       // the worktree folder shown
  head: { branch: string | null; sha: string | null; detached: boolean; unborn: boolean };
  upstream: { name: string; ahead: number; behind: number; gone: boolean } | null;
  op: RepoOp | null;
  counts: { staged: number; unstaged: number; untracked: number; conflicted: number };
  stashes: number;
}
interface RepoOp {
  kind: 'merge' | 'rebase' | 'cherry-pick' | 'revert' | 'bisect';
  step: number | null;                // rebase: current step
  total: number | null;               // rebase: number of steps; bisect: commits left when skipped ones keep it from telling
  head_name: string | null;           // rebase: the branch being rebased
  onto: string | null;                // rebase: onto SHA; merge, cherry-pick, revert: the incoming SHA; bisect: the commit it found
  label: string | null;               // human name of the incoming side (branch name when known)
  message: string | null;             // MERGE_MSG, prepared commit message; bisect: the subject of what it found
}

// GET status
type Code = '.' | 'M' | 'A' | 'D' | 'R' | 'C' | 'T' | 'U' | '?';
interface FileStatus {
  path: string;
  orig: string | null;                // rename or copy source
  index: Code;                        // staged side; '?' for untracked
  work: Code;                         // working-tree side; '?' for untracked
  conflict: string | null;            // 'UU' | 'AA' | 'DD' | 'AU' | 'UA' | 'DU' | 'UD'
  submodule: boolean;
}
interface Status { files: FileStatus[] }

// GET refs
interface Branch {
  name: string; sha: string; current: boolean;
  upstream: string | null; ahead: number; behind: number; gone: boolean;
  worktree: string | null;            // checked out in another worktree at this path
  subject: string; time: number;      // tip commit
}
interface RemoteBranch { remote: string; name: string; full: string; sha: string; time: number }
interface Remote { name: string; fetch_url: string; push_url: string; branches: RemoteBranch[] }
interface Tag { name: string; sha: string; annotated: boolean; message: string | null; time: number }  // newest version first, a pre-release below its release
// GET tag?name=  → TagInfo: { name, sha, kind: 'commit' | 'tree' | 'blob', subject, object, tagger, email, time, message, signature }
//   object to message are null for a lightweight tag; signature as in CommitDetail
interface Stash { index: number; sha: string; message: string; time: number }
interface WorktreeRef { path: string; branch: string | null; sha: string | null; main: boolean; current: boolean; locked: boolean; prunable: boolean }
interface Submodule { path: string; sha: string | null; state: 'ok' | 'modified' | 'uninitialized' | 'conflict' }
interface Refs { head: string | null; default_branch: string | null; branches: Branch[]; remotes: Remote[]; tags: Tag[]; stashes: Stash[]; worktrees: WorktreeRef[]; submodules: Submodule[] }

// GET log
// bisect-*: a mark, named by its word (good, bad, skipped, or the person's own terms)
interface RefLabel { kind: 'head' | 'branch' | 'remote' | 'tag' | 'stash' | 'bisect-good' | 'bisect-bad' | 'bisect-skip'; name: string; current: boolean }
interface LogCommit {
  sha: string; parents: string[];
  author: string; email: string; time: number;
  subject: string; refs: RefLabel[];
  ai: boolean;                        // has a note in refs/notes/ai
}
// One row per commit: the node's lane and colour, and the lines to draw.
// line = [kind, from_lane, to_lane, colour]; kind 0 = through (top to bottom),
// 1 = into the node (top of from_lane to the node), 2 = out of the node (node to bottom of to_lane).
type Line = [0 | 1 | 2, number, number, number];
interface GraphRow { lane: number; color: number; lines: Line[] }
interface Log {
  commits: LogCommit[]; graph: GraphRow[] | null; width: number; more: boolean;
  skip: number;                       // newer commits left out above the first one listed
  found: string | null;               // the commit `at` or a SHA in `q` named, always in the list
  push: string[]; pull: string[];     // listed commits only HEAD has, and only its upstream has
}

// GET commit/{sha}?parent=   files are the changes against the parent'th parent (default 1)
interface ChangedFile { path: string; orig: string | null; status: 'A' | 'M' | 'D' | 'R' | 'C' | 'T'; added: number | null; removed: number | null; binary: boolean }
interface Signature { status: 'good' | 'bad' | 'unknown' | 'expired' | 'revoked' | 'error' | 'none'; signer: string | null; key: string | null }
// Lines the commit adds, by who wrote them. grade: the weakest evidence behind a claim, null without one.
interface CommitAuthorship { ai: number; mixed: number; human: number; unknown: number; agents: string[]; people: string[]; sessions: number; grade: Grade | null }
interface CommitDetail {
  sha: string; parents: string[]; children: string[];
  author: string; email: string; time: number;
  committer: string; committer_email: string; commit_time: number;
  subject: string; body: string; refs: RefLabel[];
  files: ChangedFile[]; signature: Signature; authorship: CommitAuthorship | null;
}

// GET map?from=&sha=&base=&index=&parent= → OnMap   (`from` as for diff, or `branch` with its ref in `sha`)
interface OnMap {
  nodes: [string, number, number][];  // node, lines changed, files changed; containers summed up to the workspace
  lines: number; files: number;
  gone: string[]; gone_count: number; // changed files not on the map now, counted in the nearest folder; at most 50 named
  against: string | null;             // for a branch: the default branch it is measured from
}

// GET compare?from=&to= → { from: string; to: string; only_from: number; only_to: number }   (SHAs, commit counts)
// GET diff?from=tree&base=: base against the files on disk, staged or not, new files included.
// GET diff?from=work|index|commit|range|tree|stash|stash-work&path=&orig=&sha=&base=&index=&parent=&ws=none|all|change|eol&context=3
//   work: index → working tree (untracked files diff against nothing)
//   index: HEAD → index
//   commit: sha's parent (parent=N, default 1) → sha
//   range: base → sha
//   stash: stash@{index}'s base → stash@{index}
//   stash-work: the files stash@{index} changed, as it has them → on disk
//   orig: a renamed file's old path; without it git sees only a new file at `path`
interface DiffLine { k: ' ' | '+' | '-' | '\\'; o: number | null; n: number | null; t: string }
interface Hunk { header: string; old_start: number; old_lines: number; new_start: number; new_lines: number; lines: DiffLine[] }
interface SubmoduleCommit { sha: string; subject: string; author: string; time: number }
// added: the commits the move brings in; removed: those it leaves behind; at most 100 each, else `more`.
// missing: this clone hasn't both commits. dirty: uncommitted changes inside it.
interface SubmoduleMove { old: string | null; new: string | null; added: SubmoduleCommit[]; removed: SubmoduleCommit[]; more: boolean; missing: boolean; dirty: boolean }
interface DiffFile {
  path: string; orig: string | null; status: 'A' | 'M' | 'D' | 'R' | 'C' | 'T';
  binary: boolean; image: boolean;
  old_mode: string | null; new_mode: string | null;
  old_size: number | null; new_size: number | null;   // bytes, for binary files
  submodule: SubmoduleMove | null;
  hunks: Hunk[];
  truncated: boolean;                 // over 5,000 lines: ask again with full=1
  key: string;                        // hash of this file's diff text, for `lines`
}
interface Diff { files: DiffFile[] }

// GET blob?rev=<sha>|INDEX|WORK&path=  → raw bytes, image/* by extension, else application/octet-stream

// GET blame?path=&rev=
interface BlameLine {
  line: number; text: string;
  sha: string | null;                 // null for lines not committed yet
  author: string | null; time: number | null; summary: string | null;
  kind: 'human' | 'ai' | 'mixed' | 'unknown';
  grade: 'A' | 'B' | 'C' | 'D' | 'U';
  agent: string | null;               // tool name, e.g. "Claude Code"
}
interface Blame { path: string; lines: BlameLine[] }

// GET history?path=&limit=
interface History { commits: (LogCommit & { path: string })[] }

// GET reflog?ref=HEAD&limit=
interface ReflogEntry { selector: string; sha: string; old: string | null; action: string; message: string; time: number }
interface Reflog { entries: ReflogEntry[] }

// GET conflict?path=
interface Conflict {
  path: string; kind: string;         // 'UU', 'AA', 'DU', ...
  base: string | null; ours: string | null; theirs: string | null;
  merged: string | null;              // the file on disk, with markers
  diff3: string | null;               // merged again from the index, with the base's lines in each conflict; one here can cover several in `merged`
  ours_label: string; theirs_label: string;
  binary: boolean;
  has_ours: boolean; has_theirs: boolean;   // false: that side deleted the file
}

// GET rebase/plan?onto=
interface RebasePlan { onto: string; commits: LogCommit[]; moves: boolean }   // oldest first; moves: replaying them as they are still changes the branch
type StepAction = 'pick' | 'reword' | 'edit' | 'squash' | 'fixup' | 'drop';
interface Step { sha: string; action: StepAction; message?: string }

// POST bodies are listed in the Writes table; every write answers WriteResult.

// GET /v1/activity?ws=     and stream frame { t: 'activity', ws, activity }
interface Activity {
  id: string; ws: string; repo: string; title: string;
  command: string;                    // the commands that ran, one a line, passwords in URLs hidden
  can_cancel: boolean;                // removing a worktree runs to its end, a clone can be stopped
  state: 'running' | 'ok' | 'failed' | 'cancelled';
  started: number; ended: number | null;   // Unix ms
  progress: number | null;            // 0..1 from git's progress lines
  output: string;                     // the last 16 KB
}

// stream frame { t: 'repo', ws, repo }: refetch what you show for this repo.

// GET /v1/repos/{ws}[?repo=<id>] → { repos: RepoBrief[] }: every repo of the workspace
// (or one), read from git now, for the repo tabs.
interface RepoBrief {
  id: string; name: string;
  branch: string | null; sha: string | null;
  changed: number; conflicted: number;     // paths, new files included
  ahead: number; behind: number;
  error: string | null;
}

// GET /v1/repos/{ws}/{repo}/undo → the latest entries, newest first
interface UndoEntry {
  id: string; title: string; time: number;
  available: boolean;     // each entry by itself, not only the newest
  why: string | null;     // why it can't be undone now
}
```

## Appendix: G6 and G7 wire types

Added 18 Dec 2026 when G6 and G7 were built. Routes are under `/v1/repos/{ws}/{repo}/` unless they start with `/v1/`. Writes answer `WriteResult`, which gains an optional `url` (a created PR, a URL command).

```ts
// --- G6: Git LFS (through `git lfs` when installed) ---
// GET lfs
interface Lfs {
  installed: boolean; version: string | null;
  patterns: string[];                 // from .gitattributes (filter=lfs)
  files: { path: string; oid: string; downloaded: boolean }[];
}
// GET lfs/locks: asks the LFS server (a network call), so only on request
interface LfsLock { id: string; path: string; owner: string; locked_at: string }
// → { locks: LfsLock[] }
// POST lfs { action: 'install' | 'track' | 'untrack' | 'lock' | 'unlock' | 'prune' | 'pull', pattern?, path?, force? }

// --- G6: Git Flow, built in (no git-flow binary); uses git-flow's own config keys ---
// GET flow
interface Flow {
  initialized: boolean;
  main: string; develop: string;
  prefixes: { feature: string; release: string; hotfix: string };
  version_tag: string;
  active: { kind: 'feature' | 'release' | 'hotfix'; name: string; branch: string }[];
}
// POST flow/init   { main, develop, feature, release, hotfix, version_tag }
// POST flow/start  { kind, name, base? }            → checks out the new branch
// POST flow/finish { kind, name, tag_message?, keep_branch?: bool }
//   feature: merge into develop. release, hotfix: merge into main, tag, merge into develop.
//   Steps already done are skipped, so after resolving a conflict, finish again.

// --- G6: custom commands ---
// From ~/.braid/commands.toml (the person's own) and the repo's .braid/commands.toml,
// which runs only after the person has read and trusted that exact file.
interface CommandInput { id: string; label: string; kind: 'text' | 'checkbox' | 'choice'; options: string[]; default: string }
interface CustomCommand {
  id: string; name: string;
  run: string | null;                 // a shell command, run in the checkout
  url: string | null;                 // or a URL to open
  on: 'repo' | 'commit' | 'branch' | 'file';
  confirm: boolean;
  inputs: CommandInput[];
  source: 'user' | 'repo';
}
// GET commands
interface Commands {
  user: CustomCommand[]; repo: CustomCommand[];
  user_file: string; repo_file: string | null;
  repo_trusted: boolean; repo_hash: string | null;  // trust is for this exact content
  repo_text: string | null;                         // shown before trusting
  errors: string[];
}
// POST commands/trust { hash }
// POST commands/run { id, source, sha?, branch?, file?, inputs?: Record<string, string> }
//   Variables in `run` and `url`: ${repo} ${root} ${branch} ${sha} ${file} ${remote} ${input:<id>},
//   each shell-quoted in `run` and URL-encoded in `url`.

// --- G6: statistics ---
// GET stats?days=<n>   (no days: all history)
interface Stats {
  commits: number; ai_commits: number;
  first: number | null; last: number | null;        // Unix seconds
  authors: { name: string; email: string; commits: number }[];   // most first
  weekdays: number[];                 // 7, Monday first, author's local time
  hours: number[];                    // 24, author's local time
  months: { month: string; commits: number; ai: number }[];      // 'YYYY-MM', oldest first
}

// --- G6: open in, external tools, line history, stale branches, conflict prediction ---
// POST open { what: 'files' | 'terminal' | 'editor', path?: string, line?: number } → { ok, message }
// GET editor → Editors; POST editor { editor: string | null } → Editors (one of `editors`, null: Braid picks)
//   Order: `editor` in ~/.braid/settings.toml (a known one, or a command with {file} and {line} written there by
//   hand), git's core.editor and $VISUAL when they name a graphical editor, then the first one installed.
// GET message → MessageHelp, for the commit box
interface MessageHelp {
  template: { path: string; text: string; notes: string; problem: string | null } | null;   // commit.template; notes: its comment lines
  recent: string[];                   // whole messages of past commits, newest first, no merges
}
interface PatchCheck {
  files: { path: string; added: number | null; removed: number | null }[];   // null: binary
  problem: string | null;             // git's words when it doesn't fit
  here: boolean;                      // because its changes are here already
}
interface EditorUse { id: string | null; name: string; why: 'setting' | 'core.editor' | 'VISUAL' | 'installed' }
interface Editors { setting: string | null; uses: EditorUse | null; automatic: EditorUse | null; problem: string | null; file: string; editors: { id: string; name: string; installed: boolean }[] }
// POST external { kind: 'diff' | 'merge', path, from?: 'work' | 'index' | 'commit', sha? }
//   Answers once the tool is open; its activity runs until it's closed, and holds no lock.
//   git difftool / mergetool with the tool git config names; 422 when none is set.
// GET history?path=&lines=<start>,<end>&rev=   → History: the commits that changed those
//   lines, counted in the file at rev (a commit, WORK, INDEX; default HEAD)
// GET branches/stale?into=<branch>        → { into: string; merged: string[]; gone: string[] }
// GET push/submodules?remote=&branches=main,feat → { submodules: { path: string; commits: number }[] }
//   The submodules whose commits these branches would bring to the remote without those being on the
//   submodule's own remote, as far as this clone knows. One that isn't checked out says nothing.
// GET predict?op=merge|rebase|cherry-pick|revert&rev=<rev>&revs=<sha>,<sha>&mainline=<n>
//   rev: what's merged, picked or reverted, or what a rebase lands on (none: from the first
//   commit). revs: several commits, or the ones a rebase plan keeps, in its order.
//   → { supported, clean, conflicts: string[], at: { sha, subject, step } | null, total, checked }
//   git merge-tree, one commit on the result of the one before, up to the first that conflicts
//   (at) or 100 commits (checked < total). No ref, index or file changes.
// POST stash/rename { index, message }
// POST /v1/init { path, ws? } → { ok, path, added }

// --- G6/G7: the forge behind a repo ---
// GET forge
interface Forge {
  kind: 'github' | 'gitlab' | 'other' | null;
  host: string | null; owner: string | null; name: string | null;
  web_url: string | null; remote: string | null;
  cli: 'gh' | 'glab' | null; installed: boolean; signed_in: boolean | null;
  links: { pattern: string; url: string }[];   // issue references: a JS regex source and a URL with $1
}

// --- G7: pull and merge requests, through gh or glab ---
interface PullRequest {
  number: number; title: string; head: string; base: string;
  author: string; state: string; draft: boolean; url: string;
  updated: string; review: string | null;
}
// GET prs?state=open|closed|merged|all → { prs: PullRequest[] }
// POST pr/create { title, body, base, head, draft } → WriteResult with url
// POST pr/checkout { number }

// --- G7: AI steps, through the person's own agent CLI (ADR-008) ---
// GET /v1/ai/agents → { agents: { id: 'claude' | 'codex'; name: string; installed: boolean }[] }
// POST ai/message { agent, amend?: bool } → { message: string; activity: string }
//   Reads the staged diff (or the last commit's, to amend); never commits.
// POST ai/review { agent, base?, branch? } → { review: string; activity: string }
//   Reviews branch (default: the one checked out) against where it forked from
//   base (default: the default branch).
// The agent runs with tools off (Claude Code) or a read-only sandbox (Codex), and
// BRAID_NO_CAPTURE=1, so Braid's own hooks don't record it as a session.
```

## Appendix: the last open rows

Added 18 Dec 2026.

```ts
// Collapsing merges in the graph (Fork: collapse merges, collapse all).
// GET log?…&collapse=<sha,sha,…>|all
//   Each collapsed merge hides the commits only its second and later parents bring in
//   (in the returned window), and the lanes are laid out without them.
interface LogCommit { /* … as before … */ collapsed: number }   // commits hidden behind this merge; 0 if none
//   `parents` stays complete; only the graph leaves the hidden side out.

// GET files?q=&limit=20 → { files: string[] }: the checkout's files, new ones too, whose path has every word of q; names before folders

// Ignoring by a pattern: GET ignore/match?pattern= → what it matches at the top of the checkout
interface IgnoreMatch {
  files: string[];                    // new files it hides, or shows again for a pattern with `!`: the first 50
  count: number;                      // how many there are
  tracked: number;                    // matching files git tracks already: ignoring leaves them alone
}

// Ignore-file templates (Fork: .gitignore template picker), written for Braid.
// GET ignore/templates → { templates: { id: string; name: string; lines: string[] }[] }
// POST ignore/template { id, where?: 'gitignore' | 'exclude' }
//   Adds the template's lines that aren't there yet, under a `# <name>` header.

// Drag a branch onto another to merge or rebase: UI only, through the existing
// merge, rebase and checkout routes; the same actions stay on keys and in the palette.
```
