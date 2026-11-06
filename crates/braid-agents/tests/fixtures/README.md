# Hook payload fixtures

Every agent hook format Braid reads has a fixture here (CLAUDE.md). The tests in
`../adapters.rs` parse each one and check what Braid takes from it.

## How they were made

- `claude-code/2.1.267/*.json` (no `.docs` in the name) were **recorded** on
  6 Nov 2026 from Claude Code 2.1.267: two headless runs (`claude -p`) in a scratch
  repo whose `.claude/settings.json` sent every hook event to a script that saved
  stdin. Paths were then rewritten to `/home/dev/acme/web`; nothing else changed.
- `*.docs.json` were **built from the hook documentation** on the same day, because
  a headless run can't produce them: Claude Code's `PermissionRequest` and
  `Notification` only fire when an interactive session asks a person. They follow
  the documented examples field for field.
- `codex/docs-2026-11-06/` is **built from Codex's hook documentation**
  (learn.chatgpt.com/docs/hooks, read on 6 Nov 2026, Codex CLI 0.146.0
  installed). Codex runs a hook only after a person trusts it in `/hooks`, so a
  headless recording needs a one-off trust bypass; that run hasn't been made yet.
  The `apply_patch` text follows Codex's patch format (`*** Begin Patch`).

When an agent releases a new hook format, add a folder for that version rather
than editing these.
