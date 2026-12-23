# Braid

A live map of your repos and the agents working on them. Local-first: one daemon on your machine, one web UI in the browser or the desktop app. Nothing leaves the machine.

**Status: early.** This build has the map (a workspace down to its files, a layout that stays put as code changes, fly-to search) with Claude Code and Codex sessions on it: an inbox of what's waiting on you, the fleet, and line-level provenance that survives rebase, amend, squash and cherry-pick, shown by the AI share lens and `braid blame`. It is also a git client that sets out to match Fork, still to be proven by daily use: the Repository view (`g r`) has the commit graph, diffs, staging down to single lines, commits, branches, tags, stashes, merge, rebase (interactive too), cherry-pick, revert, reset, a conflict resolver, fetch, pull and push, blame with who or what wrote each line, undo for the last action, statistics, Git LFS, Git Flow, your own commands, pull requests through `gh` or `glab`, and commit messages or reviews written by your own Claude Code or Codex (shown for you to edit, never committed). Change stories come next. The plan is in [`docs/plan/`](docs/plan/), the decisions in [`docs/adr/`](docs/adr/).

## Try it

Needs Rust 1.96, Node 24, pnpm 11 and git 2.38 or later, on macOS or Linux.

```bash
pnpm --dir ui install && pnpm --dir ui build
cargo build --release
./target/release/braid init ~/code
./target/release/braid install
./target/release/braid open
```

- `braid init <folder>` finds the git repos in a folder and writes `braid.toml` there. You can also skip it: `braid open` with no workspace opens the app on "Map a folder of repos", which suggests folders where code usually lives (never Documents, Desktop or Downloads unless you name them), shows what it found, then does the same. "Add a workspace" in the top bar's workspace menu maps another folder; "Stop mapping" in the palette forgets one and leaves its folder and `braid.toml` alone.
- `braid install` adds Braid's hooks to Claude Code, Codex and your repos' git hooks. It shows every change first and keeps the originals; `braid uninstall` puts them back. Codex asks you to trust new hooks: run `/hooks` in Codex once.
- `braid open` starts the daemon (`braidd`, on 127.0.0.1:7471) and opens the map.
- `braid blame <file>` says who or what wrote each line, with the evidence grade (A captured from the agent's hook, C imported from another tool, U unknown, never counted as human).
- `braid status` lists repos, branches and today's changes.
- `braid wt new "fix cart totals"` gives a task its own worktree, `web.worktrees/fix-cart-totals` on the branch `braid/fix-cart-totals`, and runs the repo's `setup` command from `braid.toml` (e.g. `setup = "pnpm install"`). `--branch feat` (or `origin/feat`) checks out a branch that exists instead, and leaves it in place afterwards. `braid wt list` shows each worktree's changes; `braid wt park` keeps one on disk but off the map; `braid wt rm` removes it with its branch, and refuses while that would lose uncommitted changes, or commits that no other branch or remote has. The map's Worktrees tab (`W`) does the same, and follows worktrees made from the command line.
- `braid stop` stops the daemon.

## On the map

| Key | What it does |
| --- | --- |
| ⌘K or `/` | Fly to a file, folder or repo |
| Arrows | Move between regions |
| Enter | Zoom into the selection |
| Esc or Backspace | Go up a level |
| `I` | Show or hide details |
| `A` | Show or hide agents: the inbox and the fleet |
| `W` | Worktrees: create, park and remove one per task |
| `1`, `2` | Changes lens, AI share lens |
| `F` | Fit the workspace |
| `+` and `−` | Zoom |

## In the Repository view

| Key | What it does |
| --- | --- |
| `g r`, `g m` | Repository view, back to the map |
| `g c`, `g h` | Local changes, history |
| ⌘K | Every git action, branch and tag |
| `j` `k` or arrows | Move in the commit list; Space for a quick look |
| `s`, `u`, `x` | Stage, unstage, discard the selected file, hunk or lines |
| `c`, ⌘Enter | Write the commit message, commit (⌘⇧Enter commits and pushes) |
| `b`, `t`, `m`, `r` | New branch, new tag, merge, rebase onto |
| `f`, `l`, `p` | Fetch, pull, push |
| ⌘Z | Undo the last git action |

## Develop

```bash
cargo test --workspace
pnpm --dir ui test
```

Braid never answers an agent: the inbox only shows what's waiting and brings the agent's terminal forward. Hooks reply in well under a millisecond and, when the daemon isn't running, record edits and seal commits themselves.

To work on the UI with hot reload, run `braidd --dev` (it accepts the dev server's origin), then `pnpm --dir ui dev`. Get a sign-in link with `braid open --no-browser` and open it with the host changed to `localhost:5173`.

The desktop app needs a release daemon first:

```bash
cargo build --release -p braidd
pnpm --dir desktop install && pnpm --dir desktop build
```

Before a pull request, read [CONTRIBUTING.md](CONTRIBUTING.md): every commit is signed off (`git commit -s`).

## Licence

Crates are `MIT OR Apache-2.0`; the apps (`braidd`, the `braid` CLI, `ui/`, `desktop/`) are Apache-2.0.
