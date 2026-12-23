//! Undo in the git client against real git: whole operations that stop on
//! conflicts, whoever started or finished them, and that Braid never offers
//! an undo it can't do right.

#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Daemon, git_stops};
use serde_json::{Value, json};

/// `feat` two commits ahead of `second`, the first of which conflicts with
/// `main`'s newest; `feat` is checked out. Returns its tip.
fn diverge(d: &Daemon) -> String {
    d.git(&["switch", "-qc", "feat"]);
    d.commit("src/cart.ts", "a\nfeat\nc\n", "feat one");
    let tip = d.commit("feat.ts", "two\n", "feat two");
    d.git(&["switch", "-q", "main"]);
    d.commit("src/cart.ts", "a\nmain\nc\n", "main three");
    d.git(&["switch", "-q", "feat"]);
    tip
}

async fn resolve(d: &Daemon, content: &str) {
    d.ok(
        "resolve",
        json!({ "path": "src/cart.ts", "content": content }),
    )
    .await;
}

async fn titles(d: &Daemon) -> Vec<String> {
    d.get("undo")
        .await
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rebase_that_stops_on_its_first_commit_is_undone_whole() {
    let d = Daemon::start().await;
    let tip = diverge(&d);
    d.stops("rebase", json!({ "onto": "main" })).await;
    assert!(
        titles(&d).await.is_empty(),
        "a rebase in progress is aborted, not undone"
    );
    let op = d.get("state").await["op"].clone();
    assert_eq!(
        (&op["head_name"], &op["label"]),
        (&json!("feat"), &json!("main"))
    );
    resolve(&d, "a\nboth\nc\n").await;
    let done = d.ok("op", json!({ "action": "continue" })).await;
    assert!(done["undo"].is_string(), "{done}");
    assert_eq!(d.branch(), "feat");
    assert_ne!(d.tip("feat"), tip);
    d.undo("Rebase feat onto main").await;
    assert_eq!((d.branch(), d.tip("HEAD")), ("feat".into(), tip));
    assert_eq!(d.dirt(), "");
    assert!(titles(&d).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn skipping_through_a_rebase_is_undone_whole_and_aborting_needs_no_undo() {
    let d = Daemon::start().await;
    let tip = diverge(&d);
    d.stops("rebase", json!({ "onto": "main" })).await;
    d.ok("op", json!({ "action": "skip" })).await;
    assert_eq!(d.git(&["log", "--format=%s", "-2"]), "feat two\nmain three");
    d.undo("Rebase feat onto main").await;
    assert_eq!(d.tip("feat"), tip);

    d.stops("rebase", json!({ "onto": "main" })).await;
    let done = d.ok("op", json!({ "action": "abort" })).await;
    assert_eq!(done["undo"], Value::Null);
    assert_eq!((d.branch(), d.tip("HEAD")), ("feat".into(), tip));
    assert!(titles(&d).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rebase_that_stops_twice_records_one_undo() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    d.commit("src/cart.ts", "a\nfeat\nc\n", "feat one");
    d.commit("other.ts", "feat\n", "feat two");
    let tip = d.commit("last.ts", "x\n", "feat three");
    d.git(&["switch", "-q", "main"]);
    d.write("other.ts", "main\n");
    d.commit("src/cart.ts", "a\nmain\nc\n", "main three");
    d.git(&["switch", "-q", "feat"]);

    d.stops("rebase", json!({ "onto": "main" })).await;
    resolve(&d, "a\nboth\nc\n").await;
    let second = d.stops("op", json!({ "action": "continue" })).await;
    assert_eq!(second["conflicts"], json!(["other.ts"]));
    assert_eq!(second["undo"], Value::Null, "still going: nothing to undo");
    d.ok("resolve", json!({ "path": "other.ts", "take": "theirs" }))
        .await;
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(titles(&d).await, ["Rebase feat onto main"]);
    d.undo("Rebase feat onto main").await;
    assert_eq!(d.tip("feat"), tip);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_stop_is_still_in_progress() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    let one = d.commit("one.ts", "1\n", "one");
    let two = d.commit("two.ts", "2\n", "two");
    let stopped = d
        .stops(
            "rebase",
            json!({ "onto": "main", "steps": [
                { "sha": one, "action": "edit" },
                { "sha": two, "action": "edit" },
            ] }),
        )
        .await;
    assert_eq!(stopped["undo"], Value::Null);
    let again = d.post("op", json!({ "action": "continue" })).await.1;
    assert_eq!(again["ok"], false, "stopped at the second edit: {again}");
    assert_eq!(again["undo"], Value::Null, "{again}");
    d.write("two.ts", "2 changed\n");
    d.ok("stage", json!({ "all": true })).await;
    d.ok(
        "commit",
        json!({ "message": "two, changed", "amend": true }),
    )
    .await;
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(d.git(&["log", "-1", "--format=%s"]), "two, changed");
    d.undo("Rebase feat onto main").await;
    assert_eq!(d.tip("feat"), two);
    assert_eq!(d.read("two.ts"), "2\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn cherry_picks_and_reverts_that_stop_are_undone_whole() {
    let d = Daemon::start().await;
    let tip = diverge(&d);
    d.git(&["switch", "-q", "main"]);
    let main = d.tip("main");
    let picked = json!({ "shas": [d.tip("feat~1"), tip] });

    d.stops("cherry-pick", picked.clone()).await;
    resolve(&d, "a\nboth\nc\n").await;
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(d.git(&["rev-list", "--count", "main..HEAD"]), "0");
    assert_eq!(
        d.git(&["log", "--format=%s", "-3"]),
        "feat two\nfeat one\nmain three"
    );
    d.undo("Cherry-pick 2 commits").await;
    assert_eq!((d.branch(), d.tip("HEAD")), ("main".into(), main.clone()));
    assert_eq!(d.dirt(), "");

    // The first is picked, the second stops, and that one is skipped.
    let (one, two) = (d.tip("feat"), d.tip("feat~1"));
    d.git(&["switch", "-qc", "swapped", "main"]);
    d.git(&["cherry-pick", &one]);
    d.stops("cherry-pick", json!({ "shas": [two] })).await;
    let start = d.tip("HEAD");
    d.ok("op", json!({ "action": "skip" })).await;
    assert_eq!(d.tip("HEAD"), start);
    assert!(
        titles(&d).await.is_empty(),
        "skipping the only commit moved nothing"
    );

    // Reverting two commits where the older one conflicts.
    d.git(&["switch", "-q", "main"]);
    let extra = d.commit("extra.ts", "x\n", "extra");
    let second = d.tip("HEAD~2");
    d.stops("revert", json!({ "shas": [second, extra] })).await;
    assert_eq!(d.git(&["log", "-1", "--format=%s"]), "Revert \"extra\"");
    resolve(&d, "a\nb\nc\n").await;
    d.ok("op", json!({ "action": "continue" })).await;
    d.undo("Revert 2 commits").await;
    assert_eq!((d.tip("HEAD"), d.dirt()), (extra, String::new()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_finished_from_the_commit_box_is_undone_whole() {
    let d = Daemon::start().await;
    diverge(&d);
    d.git(&["switch", "-q", "main"]);
    let main = d.tip("main");
    d.stops("merge", json!({ "rev": "feat" })).await;
    resolve(&d, "a\nboth\nc\n").await;
    d.ok("commit", json!({ "message": "Merge feat by hand" }))
        .await;
    assert_eq!(
        d.git(&["rev-list", "--parents", "-1", "HEAD"])
            .split(' ')
            .count(),
        3
    );
    d.undo("Merge feat").await;
    assert_eq!((d.tip("main"), d.dirt()), (main.clone(), String::new()));

    d.stops("merge", json!({ "rev": "feat" })).await;
    resolve(&d, "a\nboth\nc\n").await;
    d.ok("op", json!({ "action": "continue" })).await;
    d.undo("Merge feat").await;
    assert_eq!(d.tip("main"), main);
}

#[tokio::test(flavor = "multi_thread")]
async fn operations_shared_with_a_terminal_are_undone_right_or_not_offered() {
    let d = Daemon::start().await;
    let tip = diverge(&d);
    // Started outside, finished here.
    git_stops(&d.web, &["rebase", "main"]);
    resolve(&d, "a\nboth\nc\n").await;
    d.ok("op", json!({ "action": "continue" })).await;
    d.undo("Rebase feat onto main").await;
    assert_eq!(d.tip("feat"), tip);

    // Started here, finished outside: Braid didn't see it end.
    d.stops("rebase", json!({ "onto": "main" })).await;
    d.write("src/cart.ts", "a\nboth\nc\n");
    d.git(&["add", "-A"]);
    d.git(&["rebase", "--continue"]);
    let rebased = d.tip("feat");
    assert!(titles(&d).await.is_empty());
    // A commit made next undoes to the rebased tip, never into the rebase.
    d.write("new.ts", "n\n");
    d.ok("stage", json!({ "all": true })).await;
    d.ok("commit", json!({ "message": "After" })).await;
    d.undo("Commit: After").await;
    assert_eq!(d.tip("feat"), rebased);
    d.git(&["reset", "-q", "--hard"]);

    // A commit by hand in the middle of several cherry-picks: the rest are
    // still to come, and undo still goes back to before the first.
    d.git(&["switch", "-qc", "other", "main"]);
    let start = d.tip("HEAD");
    git_stops(&d.web, &["cherry-pick", &format!("{tip}~1"), &tip]);
    d.write("src/cart.ts", "a\nby hand\nc\n");
    d.git(&["add", "-A"]);
    d.git(&["commit", "-qm", "by hand"]);
    let state = d.get("state").await;
    assert_eq!(state["op"]["kind"], "cherry-pick", "{state}");
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(d.git(&["log", "--format=%s", "-2"]), "feat two\nby hand");
    d.undo("Cherry-pick 2 commits").await;
    assert_eq!(d.tip("HEAD"), start);
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_rebase_puts_the_branches_it_moved_back() {
    let d = Daemon::start().await;
    let tip = diverge(&d);
    d.git(&["branch", "part", "feat~1"]);
    d.git(&["branch", "untouched", "main"]);
    let part = d.tip("part");
    let onto = json!({ "onto": "main", "update_refs": true });

    d.stops("rebase", onto.clone()).await;
    resolve(&d, "a\nboth\nc\n").await;
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(d.tip("part"), d.tip("feat~1"), "git moved part along");
    d.undo("Rebase feat onto main").await;
    assert_eq!((d.tip("feat"), d.tip("part")), (tip.clone(), part.clone()));

    // One that doesn't stop.
    d.git(&["switch", "-q", "main"]);
    d.git(&["reset", "-q", "--hard", "HEAD~1"]);
    d.commit("main.ts", "m\n", "main without a conflict");
    d.git(&["switch", "-q", "feat"]);
    let done = d.ok("rebase", onto).await;
    assert!(done["undo"].is_string());
    assert_ne!(d.tip("part"), part);
    d.undo("Rebase onto main").await;
    assert_eq!((d.tip("feat"), d.tip("part")), (tip, part));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_undone_in_the_middle_of_an_operation() {
    let d = Daemon::start().await;
    diverge(&d);
    d.git(&["switch", "-q", "main"]);
    d.write("mine.ts", "m\n");
    d.ok("stage", json!({ "all": true })).await;
    let made = d.ok("commit", json!({ "message": "Mine" })).await;
    let head = d.tip("HEAD");
    d.stops("cherry-pick", json!({ "shas": [d.tip("feat~1")] }))
        .await;
    let list = d.get("undo").await;
    assert_eq!(list[0]["available"], false, "{list}");
    let (status, v) = d.post("undo", json!({ "id": made["undo"] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(
        v["error"],
        "Finish or abort the cherry-pick first, then undo this."
    );
    assert_eq!(d.tip("HEAD"), head);
    d.ok("op", json!({ "action": "abort" })).await;
    d.undo("Commit: Mine").await;
}
