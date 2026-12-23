//! The git client's write routes against real git, with bodies as the UI
//! sends them: what each does to the repo, what it answers, and how it's
//! undone.

#![allow(clippy::unwrap_used)]

mod common;

use common::Daemon;
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_conflict_keeps_either_side_or_goes() {
    let d = Daemon::start().await;
    let logo = |d: &Daemon, bytes: &[u8], message: &str| {
        std::fs::write(d.web.join("logo.bin"), bytes).unwrap();
        d.git(&["add", "-A"]);
        d.git(&["commit", "-qm", message]);
    };
    logo(&d, b"\0base", "logo");
    d.git(&["switch", "-qc", "feat"]);
    logo(&d, b"\0feat", "logo on feat");
    d.git(&["switch", "-qc", "without", "main"]);
    d.git(&["rm", "-q", "logo.bin"]);
    d.git(&["commit", "-qm", "no logo"]);
    d.git(&["switch", "-q", "main"]);
    logo(&d, b"\0main", "logo on main");

    for (take, bytes) in [("ours", b"\0main"), ("theirs", b"\0feat")] {
        d.stops("merge", json!({ "rev": "feat" })).await;
        let c = d.get("conflict?path=logo.bin").await;
        assert_eq!(c["binary"], true, "{c}");
        assert_eq!(
            (&c["has_ours"], &c["has_theirs"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(
            (&c["ours_label"], &c["theirs_label"]),
            (&json!("main"), &json!("feat"))
        );
        d.ok("resolve", json!({ "path": "logo.bin", "take": take }))
            .await;
        assert_eq!(std::fs::read(d.web.join("logo.bin")).unwrap(), bytes);
        assert_eq!(d.get("state").await["counts"]["conflicted"], 0);
        d.ok("op", json!({ "action": "abort" })).await;
    }

    // One side deleted it: only the other can be kept, or the file goes.
    d.stops("merge", json!({ "rev": "without" })).await;
    let c = d.get("conflict?path=logo.bin").await;
    assert_eq!(c["kind"], "UD");
    assert_eq!(
        (&c["has_ours"], &c["has_theirs"]),
        (&json!(true), &json!(false))
    );
    d.ok("resolve", json!({ "path": "logo.bin", "delete": true }))
        .await;
    assert!(!d.web.join("logo.bin").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn text_that_is_not_utf8_is_never_rewritten_line_by_line() {
    let d = Daemon::start().await;
    let latin1 = |d: &Daemon, word: &[u8], message: &str| {
        let text = [b"caf\xe9\n".as_slice(), word, b"\n"].concat();
        std::fs::write(d.web.join("menu.txt"), text).unwrap();
        d.git(&["add", "-A"]);
        d.git(&["commit", "-qm", message]);
    };
    latin1(&d, b"base", "menu");
    d.git(&["switch", "-qc", "feat"]);
    latin1(&d, b"feat", "menu on feat");
    d.git(&["switch", "-q", "main"]);
    latin1(&d, b"main", "menu on main");
    d.stops("merge", json!({ "rev": "feat" })).await;
    let c = d.get("conflict?path=menu.txt").await;
    assert_eq!(c["binary"], true, "{c}");
    d.ok("resolve", json!({ "path": "menu.txt", "take": "theirs" }))
        .await;
    assert_eq!(
        std::fs::read(d.web.join("menu.txt")).unwrap(),
        b"caf\xe9\nfeat\n"
    );
}
