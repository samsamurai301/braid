//! Every hook fixture parses, and each one yields what Braid needs from it.
//! See `fixtures/README.md` for which were recorded and which come from docs.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use braid_agents::{Agent, EditBase, EventKind, HookEvent, Session, State, WaitReason, parse};

/// Recorded fixtures, or docs-based ones where no recording exists.
const FOLDERS: [(Agent, &str, usize); 3] = [
    (Agent::ClaudeCode, "claude-code/2.1.267", 19),
    (Agent::Codex, "codex/0.167.0", 5),
    (Agent::Codex, "codex/docs-2026-11-06", 9),
];

fn folder(sub: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(sub)
}

fn dir(agent: Agent) -> PathBuf {
    folder(match agent {
        Agent::ClaudeCode => "claude-code/2.1.267",
        Agent::Codex => "codex/docs-2026-11-06",
    })
}

fn recorded_codex(name: &str) -> HookEvent {
    let path = folder("codex/0.167.0").join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    parse(Agent::Codex, &bytes).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn load(agent: Agent, name: &str) -> HookEvent {
    let path = dir(agent).join(name);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    parse(agent, &bytes).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn every_fixture_parses() {
    for (agent, sub, at_least) in FOLDERS {
        let mut n = 0;
        for entry in std::fs::read_dir(folder(sub)).unwrap() {
            let path = entry.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            let e = parse(agent, &bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(!e.session_id.is_empty());
            assert_eq!(e.cwd, PathBuf::from("/home/dev/acme/web"));
            n += 1;
        }
        assert!(n >= at_least, "{sub} has only {n} fixtures");
    }
}

#[test]
fn a_recorded_codex_session_parses_and_plays_through() {
    let start = recorded_codex("session-start.json");
    assert_eq!(start.kind, EventKind::SessionStart);
    assert_eq!(start.model.as_deref(), Some("gpt-5.6-luna"));
    assert_eq!(
        recorded_codex("user-prompt-submit.json").kind,
        EventKind::Prompt
    );

    let pre = recorded_codex("pre-tool-use-apply-patch.json");
    assert_eq!(pre.kind, EventKind::ToolStart);
    assert!(pre.edits.is_empty());
    assert_eq!(
        pre.files,
        vec![
            PathBuf::from("/home/dev/acme/web/hello.ts"),
            PathBuf::from("/home/dev/acme/web/cart.ts")
        ]
    );

    // One apply_patch, two files: only what it inserted is claimed.
    let post = recorded_codex("post-tool-use-apply-patch.json");
    assert_eq!(post.kind, EventKind::ToolEnd);
    assert_eq!(post.edits.len(), 2);
    assert_eq!(
        post.edits[0].path,
        PathBuf::from("/home/dev/acme/web/hello.ts")
    );
    assert_eq!(
        post.edits[0].inserted,
        vec!["export function hello(): string { return 'hi'; }"]
    );
    assert_eq!(
        post.edits[1].path,
        PathBuf::from("/home/dev/acme/web/cart.ts")
    );
    assert_eq!(
        post.edits[1].inserted,
        vec!["  return items.reduce((sum, item) => sum + item.price, 0);"]
    );
    assert_eq!(post.edits[1].removed, vec!["  return 0;"]);

    let mut s = Session::new(&start, 0);
    for (i, n) in [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-apply-patch.json",
        "post-tool-use-apply-patch.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&recorded_codex(n), i as i64 * 1000);
    }
    assert_eq!(s.state, State::Working);
    assert_eq!((s.added, s.removed), (2, 1));
    assert_eq!(s.model.as_deref(), Some("gpt-5.6-luna"));
    // A headless run ends without a Stop.
    s.apply(&recorded_codex("session-end.json"), 10_000);
    assert_eq!(s.state, State::Ended);
    assert_eq!(
        s.key,
        braid_prov::session_key("codex", "01a1b072-8aa7-7e91-b5f5-4731a54df856")
    );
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

    // Another call failing isn't the answer; the turn ending is.
    s.apply(
        &load(Agent::ClaudeCode, "post-tool-use-failure-read.json"),
        200_000,
    );
    assert_eq!(s.state, State::Waiting);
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

/// A fixture changed in memory by `change`, parsed. For events no recording
/// has: the change says what differs.
fn derived(agent: Agent, name: &str, change: impl FnOnce(&mut serde_json::Value)) -> HookEvent {
    derived_in(&dir(agent), agent, name, change)
}

fn derived_in(
    dir: &Path,
    agent: Agent,
    name: &str,
    change: impl FnOnce(&mut serde_json::Value),
) -> HookEvent {
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join(name)).unwrap()).unwrap();
    change(&mut v);
    parse(agent, &serde_json::to_vec(&v).unwrap()).unwrap()
}

#[test]
fn lines_the_person_changed_before_accepting_are_not_claimed() {
    // Derived (see the fixtures README): the person added a comment in the
    // IDE's diff before accepting Claude's line.
    let e = load(
        Agent::ClaudeCode,
        "post-tool-use-edit-user-modified.derived.json",
    );
    assert_eq!(
        e.edits[0].inserted,
        vec!["  return items.reduce((sum, item) => sum + item.price, 0);"]
    );
    assert_eq!(e.edits[0].removed, vec!["  return 0;"]);

    // The same edit with Claude's line itself changed: nothing is Claude's.
    let changed = derived(
        Agent::ClaudeCode,
        "post-tool-use-edit-user-modified.derived.json",
        |v| {
            v["tool_response"]["structuredPatch"][0]["lines"][3] =
                "+  return items.reduce((sum, item) => sum + item.cents, 0);".into();
        },
    );
    assert!(changed.edits[0].inserted.is_empty());
    assert_eq!(changed.edits[0].removed, vec!["  return 0;"]);

    // A Write the person trimmed: the line Claude proposed never landed.
    let trimmed = derived(Agent::ClaudeCode, "post-tool-use-write-update.json", |v| {
        let r = &mut v["tool_response"];
        r["userModified"] = true.into();
        r["content"] = "# demo\n".into();
        r["structuredPatch"] = serde_json::json!([]);
    });
    assert!(trimmed.edits.iter().all(|e| e.inserted.is_empty()));
    // And one they added to: only Claude's line is Claude's.
    let added = derived(Agent::ClaudeCode, "post-tool-use-write-update.json", |v| {
        let r = &mut v["tool_response"];
        r["userModified"] = true.into();
        r["content"] = "# demo\nA small cart module.\nEdited by Ana.\n".into();
    });
    assert_eq!(added.edits[0].inserted, vec!["A small cart module."]);

    // Without the patch, the person's version is in `newString`.
    let fallback = without_patch("post-tool-use-edit-user-modified.derived.json", |_| {});
    assert_eq!(fallback.edits, e.edits);
}

/// A recorded Edit as an agent that sends no `structuredPatch` would.
fn without_patch(name: &str, change: impl FnOnce(&mut serde_json::Value)) -> HookEvent {
    derived(Agent::ClaudeCode, name, |v| {
        v["tool_response"]
            .as_object_mut()
            .unwrap()
            .remove("structuredPatch");
        change(v);
    })
}

#[test]
fn edits_without_a_patch_claim_what_the_patch_would() {
    for name in [
        "post-tool-use-edit-replace-all.json",
        "post-tool-use-edit.json",
    ] {
        let with = load(Agent::ClaudeCode, name);
        let without = without_patch(name, |_| {});
        assert_eq!(without.edits, with.edits, "{name}");
    }
    // MultiEdit: the edits in order, each on the result of the one before.
    let multi = without_patch("post-tool-use-edit.json", |v| {
        v["tool_name"] = "MultiEdit".into();
        v["tool_input"] = serde_json::json!({
            "file_path": "/home/dev/acme/web/cart.ts",
            "edits": [
                {"old_string": "  return 0;", "new_string": "  return items.length;"},
                {"old_string": "items.length", "new_string": "items.length * 2"},
                {"old_string": "items", "new_string": "lines", "replace_all": true},
            ],
        });
    });
    assert_eq!(
        multi.edits[0].inserted,
        vec![
            "export function total(lines) {",
            "  return lines.length * 2;"
        ]
    );
    assert_eq!(
        multi.edits[0].removed,
        vec!["export function total(items) {", "  return 0;"]
    );
}

#[test]
fn a_large_replace_all_costs_no_more_than_its_payload() {
    // Each of 2,000 one-line occurrences replaced by 500 lines: replaying it
    // would make a million lines out of a 5 KB payload.
    let original = "x\n".repeat(2_000);
    let new = "y\n".repeat(500);
    let e = without_patch("post-tool-use-edit-replace-all.json", |v| {
        v["tool_input"]["old_string"] = "x".into();
        v["tool_input"]["new_string"] = new.clone().into();
        v["tool_response"]["originalFile"] = original.clone().into();
    });
    let payload = original.len() + new.len() + 1;
    let lines: usize = e
        .edits
        .iter()
        .map(|x| x.inserted.len() + x.removed.len())
        .sum();
    assert!(
        lines <= payload,
        "{lines} lines from a {payload}-byte payload"
    );
    // What it does claim is in the file: the new lines, once.
    assert_eq!(e.edits[0].inserted.len(), 500);
}

#[test]
fn a_codex_patch_counts_only_when_it_applied() {
    let recorded = |response: serde_json::Value| {
        derived_in(
            &folder("codex/0.167.0"),
            Agent::Codex,
            "post-tool-use-apply-patch.json",
            |v| v["tool_response"] = response,
        )
    };
    let docs = |response: Option<serde_json::Value>| {
        derived(
            Agent::Codex,
            "post-tool-use-apply-patch-add.docs.json",
            |v| match response {
                Some(r) => v["tool_response"] = r,
                None => {
                    v.as_object_mut().unwrap().remove("tool_response");
                }
            },
        )
    };
    // As recorded and as documented: it applied.
    assert_eq!(
        recorded_codex("post-tool-use-apply-patch.json").edits.len(),
        2
    );
    assert_eq!(
        docs(Some(serde_json::json!({"success": true}))).edits.len(),
        1
    );

    // It failed: none of its lines are in the files.
    let failed = recorded(
        "Exit code: 1\nWall time: 0 seconds\nOutput:\nFailed to find expected lines in cart.ts:\n  return 0;\n"
            .into(),
    );
    assert!(failed.edits.is_empty());
    // The marker still shows what it tried.
    assert_eq!(failed.files.len(), 2);
    assert!(
        docs(Some(serde_json::json!({"success": false})))
            .edits
            .is_empty()
    );
    assert!(
        docs(Some(
            serde_json::json!({"success": false, "error": "patch rejected"})
        ))
        .edits
        .is_empty()
    );
    // An outcome Braid can't read claims nothing.
    assert!(docs(None).edits.is_empty());
    assert!(docs(Some(serde_json::Value::Null)).edits.is_empty());
    assert!(recorded("done".into()).edits.is_empty());
}

/// The recorded `PreToolUse` for `npm test`, as the `PostToolUse` (or
/// another hook) that ends the same call.
fn bash_outcome(hook: &str) -> HookEvent {
    derived(Agent::ClaudeCode, "pre-tool-use-bash.json", |v| {
        v["hook_event_name"] = hook.into();
        v["tool_response"] =
            serde_json::json!({"stdout": "ok", "stderr": "", "interrupted": false});
    })
}

/// A Claude Code session waiting for permission to run `npm test`.
fn asking() -> Session {
    let order = [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-bash.json",
        "permission-request-bash.docs.json",
        "notification-permission-prompt.docs.json",
    ];
    let first = load(Agent::ClaudeCode, order[0]);
    let mut s = Session::new(&first, 0);
    for (i, name) in order.iter().enumerate() {
        s.apply(&load(Agent::ClaudeCode, name), i as i64 * 10);
    }
    assert_eq!(s.state, State::Waiting);
    s
}

#[test]
fn a_session_that_ended_stays_ended_until_it_starts_again() {
    let cc = |n| load(Agent::ClaudeCode, n);
    let first = cc("session-start.json");
    let mut s = Session::new(&first, 0);
    for (i, n) in [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-write-create.json",
        "post-tool-use-write-create.json",
        "session-end.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&cc(n), i as i64 * 1000);
    }
    assert_eq!(s.state, State::Ended);
    // Hooks race each other on the way out: late events don't bring it back.
    for (i, n) in [
        "stop.json",
        "notification-idle-prompt.docs.json",
        "notification-permission-prompt.docs.json",
        "permission-request-bash.docs.json",
        "user-prompt-submit.json",
        "post-tool-use-edit.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&cc(n), 10_000 + i as i64 * 1000);
        assert_eq!(s.state, State::Ended, "after {n}");
        assert!(!s.needs_person(), "after {n}");
        assert!(s.waiting.is_none(), "after {n}");
    }
    // What the late edit wrote still counts.
    assert_eq!((s.added, s.removed), (2, 1));
    // Resumed: it lives again.
    s.apply(&cc("session-start.json"), 20_000);
    assert_eq!(s.state, State::Idle);
    s.apply(&cc("user-prompt-submit.json"), 21_000);
    assert_eq!(s.state, State::Working);

    // An end that was only a guess (silence) is undone by any event.
    s.tick(21_000 + braid_agents::session::SILENT_MS + 1);
    assert!(s.state == State::Ended && s.guessed);
    s.apply(&cc("stop.json"), 30_000_000);
    assert_eq!(s.state, State::Ready);
}

#[test]
fn a_permission_wait_ends_only_with_its_own_call() {
    // A parallel call or a subagent (same session ID) finishing, failing or
    // starting is not the person's answer.
    let mut s = asking();
    for (i, name) in [
        "pre-tool-use-read.json",
        "post-tool-use-read.json",
        "post-tool-use-failure-read.json",
        "pre-tool-use-edit.json",
        "post-tool-use-edit.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&load(Agent::ClaudeCode, name), 5_000 + i as i64 * 5_000);
        assert_eq!(s.state, State::Waiting, "after {name}");
        assert_eq!(s.waiting.as_ref().unwrap().summary, "Wants to run npm test");
    }
    // Its own call ending is: the person said yes.
    s.apply(&bash_outcome("PostToolUse"), 60_000);
    assert_eq!(s.state, State::Working);
    assert!(s.waiting.is_none());

    // Failing counts too.
    let mut s = asking();
    s.apply(&bash_outcome("PostToolUseFailure"), 60_000);
    assert_eq!(s.state, State::Working);

    // With only the notification (no PermissionRequest hook), the tool's
    // name is all there is to match.
    let first = load(Agent::ClaudeCode, "session-start.json");
    let mut s = Session::new(&first, 0);
    s.apply(&load(Agent::ClaudeCode, "user-prompt-submit.json"), 0);
    s.apply(
        &load(
            Agent::ClaudeCode,
            "notification-permission-prompt.docs.json",
        ),
        10,
    );
    s.apply(&load(Agent::ClaudeCode, "post-tool-use-read.json"), 20);
    assert_eq!(s.state, State::Waiting);
    s.apply(&bash_outcome("PostToolUse"), 30);
    assert_eq!(s.state, State::Working);

    // So do a denial, a finished turn, a new prompt and the session's end.
    let mut s = asking();
    s.apply(&bash_outcome("PermissionDenied"), 60_000);
    assert_eq!(s.state, State::Working);
    let mut s = asking();
    s.apply(&load(Agent::ClaudeCode, "stop.json"), 60_000);
    assert_eq!(s.state, State::Ready);
    let mut s = asking();
    s.apply(&load(Agent::ClaudeCode, "user-prompt-submit.json"), 60_000);
    assert_eq!(s.state, State::Working);
    let mut s = asking();
    s.apply(&load(Agent::ClaudeCode, "session-end.json"), 60_000);
    assert_eq!(s.state, State::Ended);

    // A different `npm` command isn't the same call.
    let mut s = asking();
    s.apply(
        &derived(Agent::ClaudeCode, "pre-tool-use-bash.json", |v| {
            v["hook_event_name"] = "PostToolUse".into();
            v["tool_use_id"] = "toolu_other".into();
            v["tool_input"]["command"] = "npm run lint".into();
        }),
        60_000,
    );
    assert_eq!(s.state, State::Waiting);
}

#[test]
fn a_codex_permission_wait_ends_only_with_its_own_call() {
    let cx = |n| load(Agent::Codex, n);
    let mut s = Session::new(&cx("session-start.docs.json"), 0);
    for (i, n) in [
        "session-start.docs.json",
        "user-prompt-submit.docs.json",
        "permission-request-bash.docs.json",
        "pre-tool-use-apply-patch-add.docs.json",
        "post-tool-use-apply-patch-add.docs.json",
        "post-tool-use-apply-patch-update.docs.json",
    ]
    .iter()
    .enumerate()
    {
        s.apply(&cx(n), i as i64 * 10_000);
    }
    assert_eq!(s.state, State::Waiting);
    // The request has no call ID and a `"description": null` the outcome
    // leaves out; it's still the same call.
    s.apply(&cx("post-tool-use-bash.docs.json"), 100_000);
    assert_eq!(s.state, State::Working);
}

/// A fixture with its `tool_input` changed, as bytes.
fn with_input(agent: Agent, name: &str, input: serde_json::Value) -> Vec<u8> {
    let mut v: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir(agent).join(name)).unwrap()).unwrap();
    v["tool_input"] = input;
    serde_json::to_vec(&v).unwrap()
}

#[test]
fn permission_requests_never_carry_credentials() {
    for (agent, name) in [
        (Agent::ClaudeCode, "permission-request-bash.docs.json"),
        (Agent::Codex, "permission-request-bash.docs.json"),
    ] {
        for (cmd, secret) in [
            (
                "git clone https://x-access-token:ghs_abc@github.com/o/r.git",
                "ghs_abc",
            ),
            ("mysql -u root -phunter2", "hunter2"),
            ("curl -H 'X-Api-Key: 9f8e7d6c5b4a' u", "9f8e7d6c5b4a"),
        ] {
            let bytes = with_input(agent, name, serde_json::json!({ "command": cmd }));
            let e = parse(agent, &bytes).unwrap();
            let summary = e.summary.unwrap();
            assert!(summary.starts_with("Wants to run "), "{summary}");
            assert!(!summary.contains(secret), "{summary}");
        }
    }
    let bytes = with_input(
        Agent::ClaudeCode,
        "permission-request-bash.docs.json",
        serde_json::json!({ "url": "https://admin:hunter2@intranet.example.com/x" }),
    );
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    v["tool_name"] = "WebFetch".into();
    let e = parse(Agent::ClaudeCode, &serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(
        e.summary.as_deref(),
        Some("Wants to fetch intranet.example.com")
    );
}

#[test]
fn bad_payloads_are_refused_not_guessed() {
    assert!(parse(Agent::ClaudeCode, b"not json").is_err());
    assert!(parse(Agent::ClaudeCode, br#"{"hook_event_name":"Stop"}"#).is_err());
    let big = vec![b' '; braid_agents::MAX_PAYLOAD + 1];
    assert!(parse(Agent::Codex, &big).is_err());
}
