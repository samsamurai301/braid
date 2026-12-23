# Hook payload fixtures

Every agent hook format Braid reads has a fixture here (CLAUDE.md). The tests in
`../adapters.rs` parse each one and check what Braid takes from it.

## How they were made

- `claude-code/2.1.267/*.json` (no `.docs` or `.derived` in the name) were **recorded** on
  6 Nov 2026 from Claude Code 2.1.267: two headless runs (`claude -p`) in a scratch
  repo whose `.claude/settings.json` sent every hook event to a script that saved
  stdin. Paths were then rewritten to `/home/dev/acme/web`; nothing else changed.
- `*.docs.json` were **built from the hook documentation** on the same day, because
  a headless run can't produce them: Claude Code's `PermissionRequest` and
  `Notification` only fire when an interactive session asks a person. They follow
  the documented examples field for field.
- `*.derived.json` were **derived by hand from a recorded fixture**, for what
  neither a headless run nor the documentation shows.
  `post-tool-use-edit-user-modified.derived.json` is `post-tool-use-edit.json`
  with `userModified: true` and the result changed as if the person had added
  a comment line in their editor's diff before accepting Claude's line: the
  response's `newString` and `structuredPatch` hold what they accepted, while
  `tool_input` keeps Claude's proposal. Replace it with a recording when one
  is made from an interactive session with an IDE.
- `codex/0.167.0/` was **recorded** on 6 Nov 2026 from Codex CLI 0.167.0: one
  headless run (`codex exec -m gpt-5.6-luna`) in a scratch repo whose
  `.codex/hooks.json` sent every event to the same saving script, after the person
  trusted the folder and its hooks in Codex (`/hooks`). Paths were rewritten as
  above. A headless run asks for no permission and ends with `SessionEnd`, not
  `Stop`.
- `codex/docs-2026-11-06/` is **built from Codex's hook documentation**
  (learn.chatgpt.com/docs/hooks, read the same day) for what a headless run can't
  produce: `PermissionRequest`, `Stop`, a Bash `PostToolUse`, and a patch that
  moves and deletes files. The recording confirmed its `apply_patch` shape: the
  patch text is in `tool_input.command`, paths are relative to `cwd`.

## Session files (`transcripts/`)

`transcripts/claude-code.jsonl` and `transcripts/codex.jsonl` are entries from the
session files the agents write for themselves, which is where token counts are
(ADR-014). They come from this project's own sessions, December 2026: every
prompt, reply, thought, tool input and tool result was replaced by `(removed)`,
and only the shape, the IDs, the times and the counts were kept. Neither vendor
documents these files, so the reader skips any entry it can't read, and
`src/usage.rs` tests what a changed or half-written one does.

When an agent releases a new hook format, add a folder for that version rather
than editing these.
