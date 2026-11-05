//! A MessagePack snapshot the UI's tests decode too (ui/tests/protocol.test.ts),
//! so the two sides can't drift apart. Set BRAID_WRITE_FIXTURES=1 to rewrite it.

#![allow(clippy::unwrap_used)]

use braid_stream::{ServerMsg, WireNode, decode_server, encode};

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
    }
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
    let bytes = encode(&msg).unwrap();
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/snapshot.msgpack");
    if std::env::var_os("BRAID_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &bytes).unwrap();
    }
    let committed = std::fs::read(&path).unwrap();
    assert_eq!(
        committed, bytes,
        "protocol changed: rerun with BRAID_WRITE_FIXTURES=1 and update the UI"
    );
    assert_eq!(decode_server(&committed).unwrap(), msg);
}
