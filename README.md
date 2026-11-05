# Braid

A live map of your repos and the agents working on them. Local-first: one daemon on your machine, one web UI in the browser or the desktop app. Nothing leaves the machine.

**Status: early.** This build has the map: a workspace down to its files, a layout that stays put as code changes, the Changes lens (lines changed in the last 24 hours) and fly-to search. Agent capture, provenance and change stories come next. The plan is in [`docs/plan/`](docs/plan/), the decisions in [`docs/adr/`](docs/adr/).

## Try it

Needs Rust 1.96, Node 24, pnpm 11 and git, on macOS or Linux.

```bash
pnpm --dir ui install && pnpm --dir ui build
cargo build --release
./target/release/braid init ~/code
./target/release/braid open
```

- `braid init <folder>` finds the git repos in a folder and writes `braid.toml` there.
- `braid open` starts the daemon (`braidd`, on 127.0.0.1:7471) and opens the map.
- `braid status` lists repos, branches and today's changes.
- `braid stop` stops the daemon.

## On the map

| Key | What it does |
| --- | --- |
| ⌘K or `/` | Fly to a file, folder or repo |
| Arrows | Move between regions |
| Enter | Zoom into the selection |
| Esc or Backspace | Go up a level |
| `I` | Show or hide details |
| `F` | Fit the workspace |
| `+` and `−` | Zoom |

## Develop

```bash
cargo test --workspace
pnpm --dir ui test
```

To work on the UI with hot reload, run `braidd --dev` (it accepts the dev server's origin), then `pnpm --dir ui dev`. Get a sign-in link with `braid open --no-browser` and open it with the host changed to `localhost:5173`.

The desktop app needs a release daemon first:

```bash
cargo build --release -p braidd
pnpm --dir desktop install && pnpm --dir desktop build
```

Before a pull request, read [CONTRIBUTING.md](CONTRIBUTING.md): every commit is signed off (`git commit -s`).

## Licence

Crates are `MIT OR Apache-2.0`; the apps (`braidd`, the `braid` CLI, `ui/`, `desktop/`) are Apache-2.0.
