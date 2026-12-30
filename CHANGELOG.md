# Changelog

## 0.2.0 — 30 December 2026

The first release of Braid: a live map of your repos and the agents working on them. It is an early preview. Expect rough edges, and try the git client on a repo you can afford to mess up first.

**What's in it**

- **The map.** Your repos, folders and files as one map that keeps its layout as code changes, with fly-to search and lenses for changes, AI share and agents.
- **Agents.** Claude Code and Codex sessions on the map, an inbox of what's waiting on you, token usage with list-price costs, a timeline per session, and warnings when two agents change the same files. Braid never answers an agent for you.
- **Who wrote each line.** Line-level authorship recorded from the agents' own hooks and kept in git notes. It survives amend, rebase, squash and cherry-pick. What Braid can't prove stays "unknown", never "human".
- **A git client.** Commit graph, diffs, staging down to single lines, branches, stashes, merge and interactive rebase, conflicts, blame, undo for the last action, and pull requests through `gh` or `glab`.
- **A worktree per task**, from the map or with `braid wt`.

Everything runs on your machine, with no account and no telemetry.

**Downloads**

| | macOS (Apple silicon) | Linux (x86-64, Ubuntu 22.04 or later) |
| --- | --- | --- |
| Command line | `braid-0.2.0-aarch64-apple-darwin.tar.gz` | `braid-0.2.0-x86_64-unknown-linux-gnu.tar.gz` |
| Desktop app | `Braid-0.2.0-macos-arm64.zip` | `.deb` or `.AppImage` |

You need git 2.38 or later. Recording agents and authorship needs the command line: run `braid init <folder>`, then `braid install`, which shows every change before making it.

**Good to know**

- The Mac app isn't notarised by Apple yet, so macOS blocks it the first time. Open it once, then choose Open Anyway in System Settings › Privacy & Security.
- Pull requests and the AI-written commit messages and reviews haven't been tried against live services yet.
- Edits an agent makes through shell commands are recorded as unknown.
- There are no builds for Intel Macs or Windows. Intel Macs can build from source.

`SHA256SUMS` lists the checksums. To check that a file was built by this repo's release workflow: `gh attestation verify <file> --repo samsamurai301/braid`.
