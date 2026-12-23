//! MessagePack frames the UI's tests decode too (ui/tests/protocol.test.ts),
//! so the two sides can't drift apart. Set BRAID_WRITE_FIXTURES=1 to rewrite them.

#![allow(clippy::unwrap_used)]

use braid_stream::{
    ServerMsg, WireActivity, WireHeat, WireNode, WireOverlap, WireOverlapFile, WireSession,
    WireSide, WireTouch, WireUsage, WireWorktree, decode_server, encode,
};

fn node(id: &str, kind: &str, parent: Option<&str>, name: &str, rect: [f32; 4]) -> WireNode {
    WireNode {
        id: id.into(),
        kind: kind.into(),
        parent: parent.map(str::to_string),
        name: name.into(),
        path: if kind == "repo" {
            name.into()
        } else {
            format!("src/{name}")
        },
        lines: 120,
        files: u64::from(kind == "file"),
        changes: 14,
        binary: false,
        kids: if kind == "file" { 0 } else { 1 },
        rect,
        ai: if kind == "file" { 40 } else { 0 },
        mixed: if kind == "file" { 4 } else { 0 },
        human: 0,
    }
}

fn check(name: &str, msg: &ServerMsg) {
    let bytes = encode(msg).unwrap();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    if std::env::var_os("BRAID_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &bytes).unwrap();
    }
    let committed = std::fs::read(&path).unwrap();
    assert_eq!(
        committed, bytes,
        "protocol changed: rerun with BRAID_WRITE_FIXTURES=1 and update the UI"
    );
    assert_eq!(&decode_server(&committed).unwrap(), msg);
}

#[test]
fn snapshot_fixture_matches() {
    let msg = ServerMsg::Snapshot {
        ws: "01J0WS".into(),
        version: 3,
        root: "W".into(),
        world: [1600.0, 1000.0],
        nodes: vec![
            node("W", "workspace", None, "acme", [0.0, 0.0, 1600.0, 1000.0]),
            node("G", "group", Some("W"), "acme", [0.0, 0.0, 1600.0, 1000.0]),
            node("R", "repo", Some("G"), "web", [10.0, 10.0, 800.0, 500.0]),
            node(
                "F",
                "file",
                Some("R"),
                "useCart.ts",
                [20.0, 40.0, 100.0, 50.0],
            ),
        ],
    };
    check("snapshot.msgpack", &msg);
}

#[test]
fn sessions_fixture_matches() {
    let msg = ServerMsg::Sessions {
        ws: "01J0WS".into(),
        sessions: vec![
            WireSession {
                id: "01JSESSION1".into(),
                agent: "claude-code".into(),
                name: "Claude Code".into(),
                monogram: "CC".into(),
                model: Some("claude-opus-5".into()),
                state: "waiting".into(),
                reason: Some("permission".into()),
                summary: Some("Wants to run npm test".into()),
                inbox: true,
                repo: Some("R".into()),
                repo_name: Some("web".into()),
                branch: Some("braid/cart".into()),
                worktree: Some("cart".into()),
                cwd: "/home/dev/acme/web.worktrees/cart".into(),
                target: vec!["W".into(), "G".into(), "R".into(), "F".into()],
                file: Some("src/useCart.ts".into()),
                files: vec!["src/useCart.ts".into()],
                edited: 1,
                added: 12,
                removed: 3,
                started: 1_793_900_000_000,
                since: 1_793_900_060_000,
                last: 1_793_900_060_000,
                focusable: true,
                usage: Some(WireUsage {
                    input: 1_200,
                    output: 34_500,
                    cache_read: 2_400_000,
                    cache_write: 81_000,
                    requests: 41,
                    cost: Some(1_880_000),
                    unpriced: 2,
                }),
                overlaps: 1,
                ..WireSession::default()
            },
            WireSession {
                id: "01JSESSION2".into(),
                agent: "codex".into(),
                name: "Codex".into(),
                monogram: "CX".into(),
                state: "working".into(),
                cwd: "/home/dev/acme/web".into(),
                target: vec!["W".into(), "G".into(), "R".into()],
                started: 1_793_900_000_000,
                since: 1_793_900_000_000,
                last: 1_793_900_030_000,
                ..WireSession::default()
            },
        ],
    };
    check("sessions.msgpack", &msg);
}

#[test]
fn worktrees_fixture_matches() {
    let msg = ServerMsg::Worktrees {
        ws: "01J0WS".into(),
        worktrees: vec![
            WireWorktree {
                id: "01JWORKTREE1".into(),
                repo: "R".into(),
                repo_name: "web".into(),
                name: "cart".into(),
                path: "/home/dev/acme/web.worktrees/cart".into(),
                branch: Some("braid/cart".into()),
                base: Some("main".into()),
                braid: true,
                setup: Some("failed".into()),
                setup_code: Some(1),
                setup_log: Some("/home/dev/.braid/logs/setup/web/cart.log".into()),
                changed: 3,
                ahead: Some(2),
                behind: Some(0),
                created: 1_793_900_000,
                ..WireWorktree::default()
            },
            WireWorktree {
                id: "/home/dev/acme/web/.claude/worktrees/probe".into(),
                repo: "R".into(),
                repo_name: "web".into(),
                name: "probe".into(),
                path: "/home/dev/acme/web/.claude/worktrees/probe".into(),
                branch: Some("probe".into()),
                parked: true,
                ..WireWorktree::default()
            },
        ],
    };
    check("worktrees.msgpack", &msg);
}

#[test]
fn overlaps_fixture_matches() {
    let side = |name: &str, session: &str| WireSide {
        checkout: format!("/home/dev/acme/web.worktrees/{name}"),
        name: name.into(),
        branch: Some(format!("braid/{name}")),
        main: false,
        sessions: vec![session.into()],
    };
    let msg = ServerMsg::Overlaps {
        ws: "01J0WS".into(),
        overlaps: vec![WireOverlap {
            id: "ovl_00c0ffee00c0ffee".into(),
            repo: "R".into(),
            repo_name: "web".into(),
            level: "conflict".into(),
            a: side("cart", "01JSESSION1"),
            b: side("checkout", "01JSESSION2"),
            files: vec![WireOverlapFile {
                path: "src/useCart.ts".into(),
                level: "conflict".into(),
                target: vec!["W".into(), "G".into(), "R".into(), "F".into()],
                a: vec![[40, 58]],
                b: vec![[41, 44], [57, 57]],
            }],
            count: 1,
            since: 1_793_900_060_000,
            dismissed: false,
        }],
    };
    check("overlaps.msgpack", &msg);
}

#[test]
fn heat_fixture_matches() {
    let msg = ServerMsg::Heat {
        ws: "01J0WS".into(),
        all: true,
        nodes: vec![WireHeat {
            id: "F".into(),
            at: 1_793_900_060_000,
            added: 12,
            removed: 3,
            sessions: 1,
            by: vec![WireTouch {
                session: "01JSESSION1".into(),
                name: "Claude Code".into(),
                place: "cart-retry".into(),
                at: 1_793_900_060_000,
            }],
        }],
    };
    check("heat.msgpack", &msg);
}

#[test]
fn repo_fixture_matches() {
    let msg = ServerMsg::Repo {
        ws: "01J0WS".into(),
        repo: "01JREPO".into(),
    };
    check("repo.msgpack", &msg);
}

#[test]
fn activity_fixture_matches() {
    let msg = ServerMsg::Activity {
        ws: "01J0WS".into(),
        activity: WireActivity {
            id: "01JACT".into(),
            ws: "01J0WS".into(),
            repo: "01JREPO".into(),
            title: "Push main to origin".into(),
            command: "git push --progress origin refs/heads/main:refs/heads/main".into(),
            can_cancel: true,
            state: "running".into(),
            started: 1_793_900_000_000,
            ended: None,
            progress: Some(0.5),
            output: "Writing objects:  50% (1/2)\n".into(),
        },
    };
    check("activity.msgpack", &msg);
}
