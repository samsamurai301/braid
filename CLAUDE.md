# Braid

Braid is an open-source visual workspace for building software with AI agents: one live map of a developer's repos with their agents working on it, line-level AI provenance, and review as a picture before the diff. Local-first: a Rust daemon (`braidd`) plus one Svelte web UI shown in every shell.

The full plan lives in `docs/plan/` (read the file for the area you touch before changing it):

- `docs/plan/01-vision.md` — what Braid is, principles, idea space, positioning
- `docs/plan/02-product.md` — personas, jobs, journeys, feature catalogue by release, MVP acceptance criteria, metrics
- `docs/plan/03-architecture.md` — Braid Graph, storage, event pipeline, map layout, agents, collision radar, provenance, change story, interfaces, tech choices, budgets, security, testing, ADR list
- `docs/plan/04-design.md` — design system rules, tokens, components, screens
- `docs/plan/05-execution.md` — milestones, next tasks, repo rules, launch plan
- `docs/plan/06-git-client.md` — the git client (Fork parity and beyond): parity matrix, architecture, API and wire types, design, milestones G1–G7
- `docs/plan/06a-git-client-audit.md` — what the git client still lacks or gets wrong, row by row; tick a row only with a test's name
- `docs/plan/07-observability.md` — agent observability (usage and cost, timeline, commit links, overlaps, Agents lens): rules, wire types, milestones O1–O6
- `docs/design/tokens.json`, `docs/design/components.css` — the design system's tokens and `bd-` component classes

## Current state

- v0.1 (the 30 Oct 2026 spike) was lost before it reached GitHub. Braid was rebuilt from `docs/plan/` on 5 Nov 2026, covering M0 Foundations and M1 Map; agent capture and provenance followed on 6 Nov (ADR-012), the worktree lifecycle (CLI, daemon and map) on 10 Dec, the git client (ADR-013, milestones G1–G7 of `docs/plan/06-git-client.md`) on 18 Dec, and agent observability (ADR-014) on 23 Dec.
- Crates:
  - `braid-ws`: `braid.toml`, repo discovery, the `~/.braid` registry, `~/.braid/settings.toml` (`settings`: every setting is a typed field there), and the worktree lifecycle (`<repo>.worktrees/<name>` on `braid/<name>`, setup, park, removal that loses nothing unless forced; Braid's record of each worktree sits in its folder under `.git/worktrees/`);
  - `braid-git`: git reads and writes through the CLI (notes, added lines, blame, reflog, worktrees), and the git client's: status, refs, the log with graph lanes (`lanes`), structured diffs and partial patches (`diff`), every write (`ops`, `rebase`, `remote`, `show`), the working copy as trees so it can be put back exactly (`work`), temporary indexes so the person's own is never touched (`index`: the only place that makes one), stashes of picked files (`stash`), patches (`patch`), submodule moves (`submodule`), conflict prediction (`predict`), and what two checkouts both change (`overlap`: diffs and a trial merge, nothing written to the repo's refs or files), all run through `run::Live` (output as it arrives, cancel kills git's process group);
  - `braid-graph`: stable IDs, SQLite, the indexer, the Changes lens;
  - `braid-map`: the layout, wasm-buildable, with a stability and shape test on a recorded corpus;
  - `braid-stream`: the protocol (map nodes with authorship counts, and `sessions`, `worktrees`, `repo` and `activity` frames);
  - `braid-prov`: the ledger of agent-written lines (`~/.braid/ledger.db`, hashes only), sealing into `refs/notes/ai` (Git AI Standard v3) and `refs/notes/braid` (grades, mixed lines), carrying through amend, rebase, squash, cherry-pick, reset and `merge --squash`, blame, and the links both ways between commits and sessions (`links`; a rewritten commit's Braid note names those it `replaces`, so a pushed branch that is rebased counts once);
  - `braid-agents`: Claude Code and Codex hook payloads (fixtures in `crates/braid-agents/tests/fixtures/`), session states, the redacted event log (`~/.braid/events.db`), token usage read from the agents' own session files (`usage`: counts only), list prices (`prices`, extended by `~/.braid/prices.toml`), and a session's log as turns and steps (`timeline`);
  - `braidd`: the daemon on 127.0.0.1:7471, with `/hooks/claude-code`, `/hooks/codex` and `/hooks/git`, the fleet, the authorship overlay, worktrees (`/v1/worktrees`: create with setup, park, remove; the list is pushed live) observability (`usage`, `sessions`, `overlaps`, `edits`: `/v1/sessions/{id}`, its `/timeline`, `/v1/usage`, `/v1/overlaps`, and the `overlaps` and `heat` frames), adding or forgetting workspaces from the app (`/v1/folders/suggest`, `/v1/folders/preview`, `POST /v1/workspaces`, `/v1/workspaces/forget`), and the git client (`/v1/repos/{ws}/{repo}/…` reads and writes, `POST /v1/clone`, `POST /v1/init`, `/v1/activity`, `/v1/ai/agents`; writes run under a per-checkout lock as activities, with undo kept in `~/.braid/undo/`; custom commands from `~/.braid/commands.toml`, and a repo's `.braid/commands.toml` only once trusted in `~/.braid/trusted-commands.json`; PRs through `gh` or `glab`; AI steps through the person's Claude Code or Codex with `BRAID_NO_CAPTURE=1`);
  - `braid-cli`: `braid init`, `status`, `open`, `stop`, `blame`, `install`, `uninstall`, `wt` (`new`, `list`, `park`, `unpark`, `setup`, `rm`), and the hidden shims `braid hook` and `braid git-hook`; `braid ws init` stays as an alias.
- Also: `ui/` is the Svelte 5 map app with Braid's own WebGL2 renderer (ADR-006): the first-run screen (map a folder of repos), the Changes, AI share and Agents lenses (`1` `2` `3`), agent markers, overlap rings, the agents panel (`A`: inbox, fleet, usage and worktrees; `U` opens usage), a page per session (timeline, files, commits, usage), and the Repository view (`ui/src/lib/repo/`, a lazily loaded chunk: graph, details, diffs with syntax highlighting, line staging, commit box, conflicts, interactive rebase, blame, history, reflog, activity, undo, statistics, LFS, Git Flow, custom commands, PRs and AI steps; `g r` and `g m` switch views); `desktop/` is the Tauri 2 shell (its own Cargo workspace).
- CI checks fmt, clippy and tests on macOS and Linux, cargo-deny, an npm licence gate, the wasm build, DCO sign-off, the 500 KB budget, Playwright screenshots in both themes and the desktop build.
- Releases: a `v*` tag runs `.github/workflows/release.yml`, which builds, smoke-tests and publishes the command line and desktop app for macOS (arm64) and Linux (x86-64), with notes from `CHANGELOG.md`; a `release/**` branch is the dry run. The Mac app is signed ad hoc, not notarised.
- Not built yet: the watcher's grade B fill for edits made through shell commands, notes push/fetch refspecs, `braid carry` for forge squash-merges, `braid diff` (Oxc), symbol-level collision checks, the MCP server, the Claude Code plugin package, Cursor. The git client's audit (`docs/plan/06a-git-client-audit.md`) has its action and view rows done; it lists what is known and not fixed, and nobody has used it on a real repo for a day yet. Its AI steps and PR routes are tested without a live `gh`, `glab` or agent run, so try them on a real repo before calling G7 done. Hook fixtures for Claude Code 2.1.267 and Codex 0.167.0 are recorded; events a headless run can't produce come from the docs (see the fixtures README).
- Tasks and dates are in `docs/plan/05-execution.md`. Decisions that changed the plan: ADR-006 (own renderer instead of deck.gl), ADR-011 (git CLI, in-memory search, HTTP for the CLI), ADR-012 (capture and the provenance ledger), ADR-013 (Braid is a full git client, milestones G1–G7 in `docs/plan/06-git-client.md`) and ADR-014 (agent observability reads counts, never contents; milestones O1–O6 in `docs/plan/07-observability.md`).

## Architecture in brief

- One local daemon per machine owns git, file watching, parsing, provenance and storage. Every surface (desktop app, browser tab, VS Code, CLI) is a thin client.
- Everything is a node or edge in the **Braid Graph** (code, work, people and tools). Nodes have random stable IDs (ULID) that survive renames and moves; never derive an ID from a path.
- Storage: derived data in SQLite under `~/.braid` (rebuildable); sealed provenance in `refs/notes/ai` (Git AI compatible); Braid's own links in `refs/notes/braid`; intents and tasks as Markdown files in `.braid/intents/` in the repo; shared map anchors in `.braid/map.json`.
- Updates flow: source event → append-only event log → incremental graph update (salsa) → derived views → versioned diffs over one WebSocket stream.
- The map is a containment map (nested regions), anchored at the top tiers, ordered strip treemap inside repos. Links are drawn on demand. Rendering: Braid's own WebGL2 renderer (ADR-006); WebGPU only as a later upgrade.
- Crates still to come: `braid-story` (change stories), `braid-intent` (v1), and provenance capture rebuilt from v0.1.

## Rules

- Rust edition 2024. `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` must pass before every commit. No `unwrap` outside tests.
- Anything touching git history gets an end-to-end test against real git. Every agent hook format gets a recorded payload fixture.
- Agent hooks must answer in under 20 ms: log the event, reply, do the work afterwards.
- The daemon binds 127.0.0.1 only, checks the Host header and requires the per-install token. No network calls the user did not configure. Telemetry is opt-in and counts only.
- Never auto-approve or answer an agent's permission prompt. The inbox routes requests; the agent decides.
- Braid holds no AI API keys. AI steps (sketch to plan, ask the map) run through the user's own agent CLI.
- Unknown authorship stays unknown: never count it as human. Every authorship claim carries an evidence grade (A captured, B observed, C imported, D weak signal, U unknown).
- UI: Svelte 5 and TypeScript. Colours, type, spacing, radii and shadows come only from `docs/design/tokens.json` (as CSS variables); reuse the `bd-` classes from `docs/design/components.css`. Authorship is always colour plus pattern (human solid, AI hatched, mixed dotted, unknown hollow). Every view works in light and dark and from the keyboard. Fonts (Archivo, IBM Plex Sans, IBM Plex Mono, all SIL OFL) are bundled as local files; the product never loads Google Fonts or any other remote asset, so don't copy the `@import` from the design system's previews.
- Licences: apps Apache-2.0, crates `MIT OR Apache-2.0`. Never add tldraw, `@cosmograph/*`, AGPL or other copyleft dependencies; EPL or MPL libraries only unmodified. `cargo-deny` gates Rust crates and a JavaScript licence checker gates npm packages in CI (tldraw and `@cosmograph/*` are npm packages, so `cargo-deny` alone never sees them).
- Commits carry a DCO sign-off (`git commit -s`). One change per commit, with the why in the message.
- An architecture change gets a new ADR in `docs/adr/`; don't rewrite old ones.
- Scope follows the release column in `docs/plan/02-product.md`, plus the git client's G milestones (ADR-013) and the observability O milestones (ADR-014). Don't build v1 or v2 features during MVP milestones; open an issue instead.

## Definition of done

The feature's acceptance criterion in `docs/plan/02-product.md` passes, tests cover it, a person can reach it in the running app and someone has looked at it there, the budgets in `docs/plan/03-architecture.md` still hold, it works in both themes and by keyboard, and it has been used on a real repo for a day.
