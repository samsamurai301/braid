//! Every hook fixture parses, and each one yields what Braid needs from it.
//! See `fixtures/README.md` for which were recorded and which come from docs.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use braid_agents::{Agent, EditBase, EventKind, HookEvent, Session, State, WaitReason, parse};

fn dir(agent: Agent) -> PathBuf {
    let sub = match agent {
        Agent::ClaudeCode => "claude-code/2.1.267",
        Agent::Codex => "codex/docs-2026-11-06",
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(sub)
}

fn load(agent: Agent, name: &str) -> HookEvent {
    let path = dir(agent).join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    parse(agent, &bytes).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn every_fixture_parses() {
    for agent in [Agent::ClaudeCode, Agent::Codex] {
        let mut n = 0;
        for entry in std::fs::read_dir(dir(agent)).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            let e = parse(agent, &bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(!e.session_id.is_empty());
            assert_eq!(e.cwd, PathBuf::from("/home/dev/acme/web"));
            n += 1;
        }
        assert!(n >= 9, "{agent:?} has only {n} fixtures");
    }
}

#[test]
fn claude_code_events_map_to_kinds() {
    let cc = |n| load(Agent::ClaudeCode, n);
    assert_eq!(cc("session-start.json").kind, EventKind::SessionStart);
    assert_eq!(cc("user-prompt-submit.json").kind, EventKind::Prompt);
    assert_eq!(cc("pre-tool-use-edit.json").kind, EventKind::ToolStart);
    assert_eq!(cc("post-tool-use-edit.json").kind, EventKind::ToolEnd);
    assert_eq!(
        cc("post-tool-use-failure-read.json").kind,
        EventKind::ToolFailed
    );
    assert_eq!(cc("stop.json").kind, EventKind::TurnEnd);
    assert_eq!(cc("session-end.json").kind, EventKind::SessionEnd);

    let ask = cc("permission-request-bash.docs.json");
    assert_eq!(ask.kind, EventKind::PermissionRequest);
    assert_eq!(ask.summary.as_deref(), Some("Wants to run npm test"));
    let note = cc("notification-permission-prompt.docs.json");
    assert_eq!(note.kind, EventKind::PermissionRequest);
    assert_eq!(note.summary.as_deref(), Some("Wants to use Bash"));
    let idle = cc("notification-idle-prompt.docs.json");
    assert_eq!(idle.kind, EventKind::NeedsInput);
    assert_eq!(idle.summary.as_deref(), Some("Waiting for your input"));

    // The prompt's text is never carried past the parser.
    let prompt = cc("user-prompt-submit.json");
    assert!(prompt.summary.is_none() && prompt.edits.is_empty());
}

#[test]
fn claude_code_edits_claim_only_inserted_lines() {
    let cc = |n| load(Agent::ClaudeCode, n);
    let pre = cc("pre-tool-use-edit.json");
    assert_eq!(pre.files, vec![PathBuf::from("/home/dev/acme/web/cart.ts")]);
    assert!(pre.edits.is_empty());

    let created = cc("post-tool-use-write-create.json");
    assert_eq!(created.edits.len(), 1);
    assert_eq!(
        created.edits[0].inserted,
        vec!["export function hello(): string { return 'hi'; }"]
    );
    assert_eq!(created.edits[0].base, EditBase::Exact);

    let edit = cc("post-tool-use-edit.json");
    assert_eq!(
        edit.edits[0].inserted,
        vec!["  return items.reduce((sum, item) => sum + item.price, 0);"]
    );
    assert_eq!(edit.edits[0].removed, vec!["  return 0;"]);

    // An overwrite claims the new line, not the heading it kept.
    let update = cc("post-tool-use-write-update.json");
    assert_eq!(update.edits[0].inserted, vec!["A small cart module."]);
    assert!(update.edits[0].removed.is_empty());

    // replace_all: every occurrence, from the structured patch.
    let all = cc("post-tool-use-edit-replace-all.json");
    assert_eq!(
        all.edits[0].inserted,
        vec![
            "export function total(lines) {",
            "  return lines.reduce((sum, line) => sum + line.price, 0);"
        ]
    );
    assert_eq!(all.edits[0].removed.len(), 2);

    // Reads and failures write nothing.
    assert!(cc("post-tool-use-read.json").edits.is_empty());
    assert!(cc("post-tool-use-failure-read.json").edits.is_empty());
}

#[test]
fn a_recorded_claude_code_session_plays_through_its_states() {
    let order = [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-read.json",
        "post-tool-use-read.json",
        "pre-tool-use-write-create.json",
        "post-tool-use-write-create.json",
        "pre-tool-use-edit.json",
        "post-tool-use-edit.json",
        "pre-tool-use-bash.json",
        "permission-request-bash.docs.json",
        "notification-permission-prompt.docs.json",
    ];
    let first = load(Agent::ClaudeCode, order[0]);
    let mut s = Session::new(&first, 0);
    for (i, name) in order.iter().enumerate() {
        s.apply(&load(Agent::ClaudeCode, name), i as i64 * 10_000);
    }
    assert_eq!(s.state, State::Waiting);
    let w = s.waiting.clone().unwrap();
    assert_eq!(w.reason, WaitReason::Permission);
    assert_eq!(w.summary, "Wants to run npm test");
    assert!(s.needs_person());
    assert_eq!((s.added, s.removed), (2, 1));
    assert_eq!(s.edited.len(), 2);

    s.apply(
        &load(Agent::ClaudeCode, "post-tool-use-failure-read.json"),
        200_000,
    );
    assert_eq!(s.state, State::Working);
    s.apply(&load(Agent::ClaudeCode, "stop.json"), 210_000);
    assert_eq!(s.state, State::Ready);
    s.apply(&load(Agent::ClaudeCode, "session-end.json"), 220_000);
    assert_eq!(s.state, State::Ended);
}

#[test]
fn codex_patches_become_edits_and_requests_become_waits() {
    let cx = |n| load(Agent::Codex, n);
    let add = cx("post-tool-use-apply-patch-add.docs.json");
    assert_eq!(add.model.as_deref(), Some("gpt-5.5-codex"));
    assert_eq!(add.edits.len(), 1);
    assert_eq!(
        add.edits[0].path,
        PathBuf::from("/home/dev/acme/web/hello.ts")
    );
    assert_eq!(add.edits[0].inserted.len(), 3);
    let pre = cx("pre-tool-use-apply-patch-add.docs.json");
    assert_eq!(pre.kind, EventKind::ToolStart);
    assert!(pre.edits.is_empty());
    assert_eq!(pre.files.len(), 1);

    let update = cx("post-tool-use-apply-patch-update.docs.json");
    let paths: Vec<_> = update.edits.iter().map(|e| e.path.clone()).collect();
    assert_eq!(
        paths,
        vec![
            PathBuf::from("/home/dev/acme/web/cart.ts"),
            PathBuf::from("/home/dev/acme/web/src/new-name.ts")
        ]
    );
    assert_eq!(
        update.edits[0].inserted,
        vec!["  return items.reduce((sum, item) => sum + item.price, 0);"]
    );
    // The deleted file still counts as touched, for the marker.
    assert_eq!(update.files.len(), 3);

    let ask = cx("permission-request-bash.docs.json");
    assert_eq!(ask.kind, EventKind::PermissionRequest);
    assert_eq!(ask.summary.as_deref(), Some("Wants to run npm test"));
    assert_eq!(cx("stop.docs.json").kind, EventKind::TurnEnd);
    assert_eq!(cx("session-end.docs.json").kind, EventKind::SessionEnd);

    let mut s = Session::new(&cx("session-start.docs.json"), 0);
    for (i, n) in [
        "session-start.docs.json",
        "user-prompt-submit.docs.json",
        "pre-tool-use-apply-patch-add.docs.json",
        "post-tool-use-apply-patch-add.docs.json",
        "permission-request-bash.docs.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&cx(n), i as i64 * 10_000);
    }
    assert_eq!(s.state, State::Waiting);
    s.apply(&cx("post-tool-use-bash.docs.json"), 100_000);
    assert_eq!(s.state, State::Working);
    s.apply(&cx("stop.docs.json"), 110_000);
    assert!(s.needs_person());
    assert_eq!(s.key, braid_prov::session_key("codex", "thr_6e2f0b1c9a"));
}

#[test]
fn bad_payloads_are_refused_not_guessed() {
    assert!(parse(Agent::ClaudeCode, b"not json").is_err());
    assert!(parse(Agent::ClaudeCode, br#"{"hook_event_name":"Stop"}"#).is_err());
    let big = vec![b' '; braid_agents::MAX_PAYLOAD + 1];
    assert!(parse(Agent::Codex, &big).is_err());
}
