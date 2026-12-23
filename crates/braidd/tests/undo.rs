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

/// Every file on disk, what's staged, what isn't, and the stash list: what
/// an undo has to put back exactly.
fn all(d: &Daemon) -> [String; 4] {
    let mut files: Vec<String> = d
        .git(&["ls-files", "-co", "--exclude-standard"])
        .lines()
        .filter(|f| d.web.join(f).exists())
        .map(|f| format!("{f}: {:?}", d.read(f)))
        .collect();
    files.sort();
    files.dedup();
    [
        files.join("\n"),
        d.git(&["diff", "--cached"]),
        d.git(&["diff"]),
        d.git(&["stash", "list", "--format=%H %gs"]),
    ]
}

/// A tracked file changed both in the index and on disk after that, a
/// deleted file and a new one in a new folder.
fn make_a_mess(d: &Daemon) {
    d.commit("gone.ts", "soon\n", "one to delete");
    d.write("src/cart.ts", "a\nstaged\nc\n");
    d.git(&["add", "src/cart.ts"]);
    d.write("src/cart.ts", "a\nstaged\nnot staged\n");
    std::fs::remove_file(d.web.join("gone.ts")).unwrap();
    d.write("fresh/new.ts", "new\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stash_push_comes_back_as_it_was() {
    let d = Daemon::start().await;
    make_a_mess(&d);
    let before = all(&d);
    for body in [
        json!({ "message": "wip", "untracked": true, "keep_index": false }),
        json!({ "message": "", "untracked": false, "keep_index": true }),
        json!({ "message": "some", "paths": ["src/cart.ts"], "untracked": false, "keep_index": false }),
        json!({ "message": "new", "paths": ["fresh/new.ts"], "untracked": true, "keep_index": false }),
    ] {
        let done = d.ok("stash/push", body.clone()).await;
        assert!(done["undo"].is_string(), "{body}: {done}");
        assert_ne!(all(&d), before, "{body}");
        let title = titles(&d).await[0].clone();
        d.undo(&title).await;
        assert_eq!(all(&d), before, "{body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn applying_and_popping_a_stash_are_undone() {
    let d = Daemon::start().await;
    make_a_mess(&d);
    d.git(&["stash", "push", "-qu", "-m", "older"]);
    d.write("src/cart.ts", "a\nb\nc\nd\n");
    d.git(&["stash", "push", "-qm", "newer"]);
    // Something else is going on when the stash comes back.
    d.write("notes.md", "mine\n");
    let before = all(&d);
    for (body, title) in [
        (json!({ "index": 1, "pop": false }), "Apply stash 1"),
        (
            json!({ "index": 1, "pop": true, "reinstate_index": true }),
            "Pop stash 1",
        ),
    ] {
        d.ok("stash/apply", body).await;
        assert!(d.web.join("fresh/new.ts").exists());
        d.undo(title).await;
        assert_eq!(all(&d), before, "{title}");
        assert!(!d.web.join("fresh").exists(), "the folder it made goes too");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stash_that_conflicts_is_undone_too() {
    let d = Daemon::start().await;
    d.write("src/cart.ts", "a\nstashed\nc\n");
    d.git(&["stash", "push", "-qm", "wip"]);
    d.commit("src/cart.ts", "a\ncommitted\nc\n", "in the way");
    let before = all(&d);
    let out = d
        .stops("stash/apply", json!({ "index": 0, "pop": true }))
        .await;
    assert_eq!(out["conflicts"], json!(["src/cart.ts"]));
    assert!(d.read("src/cart.ts").contains("<<<<<<<"));
    d.undo("Pop stash 0").await;
    assert_eq!(all(&d), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn renaming_and_dropping_stashes_are_undone_in_place() {
    let d = Daemon::start().await;
    for name in ["one", "two", "three", "four"] {
        d.write("src/cart.ts", &format!("{name}\n"));
        d.git(&["stash", "push", "-qm", name]);
    }
    let before = all(&d);
    d.ok("stash/rename", json!({ "index": 2, "message": "better" }))
        .await;
    assert_ne!(all(&d), before);
    d.undo("Rename stash 2").await;
    assert_eq!(all(&d), before);
    d.ok("stash/drop", json!({ "indexes": [1, 3] })).await;
    assert_eq!(d.git(&["stash", "list"]).lines().count(), 2);
    d.undo("Drop 2 stashes").await;
    assert_eq!(all(&d), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stash_is_not_put_back_over_newer_work() {
    let d = Daemon::start().await;
    make_a_mess(&d);
    let stash = json!({ "message": "wip", "untracked": true, "keep_index": false });
    let done = d.ok("stash/push", stash).await;
    d.write("src/cart.ts", "a\nafterwards\nc\n");
    let later = all(&d);
    let entry = d.get("undo").await[0].clone();
    assert_eq!(entry["available"], false);
    assert!(entry["why"].as_str().unwrap().contains("changed since"));
    let (status, _) = d.post("undo", json!({ "id": done["undo"] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(all(&d), later);
    // Back as the stash left it, it can be undone again.
    d.git(&["restore", "src/cart.ts"]);
    let entry = d.get("undo").await[0].clone();
    assert_eq!(
        (&entry["available"], &entry["why"]),
        (&json!(true), &Value::Null)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_brought_in_without_a_commit_are_undone() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    let made = d.commit("feat.ts", "two\n", "feat two");
    d.git(&["switch", "-q", "main"]);
    d.write("notes.md", "mine\n");
    let before = all(&d);
    d.ok("merge", json!({ "rev": "feat", "squash": true }))
        .await;
    assert!(d.web.join("feat.ts").exists());
    d.undo("Merge feat").await;
    assert_eq!(all(&d), before);
    d.ok(
        "cherry-pick",
        json!({ "shas": [made], "x": false, "no_commit": true }),
    )
    .await;
    assert!(d.web.join("feat.ts").exists());
    d.undo("Cherry-pick 1 commit").await;
    assert_eq!(all(&d), before);
    let patch = d.git(&["format-patch", "-1", "--stdout", "feat"]) + "\n";
    d.ok("patch/apply", json!({ "patch": patch, "index": false }))
        .await;
    assert!(d.web.join("feat.ts").exists());
    d.undo("Apply a patch").await;
    assert_eq!(all(&d), before);
}

fn tracks(d: &Daemon, branch: &str) -> String {
    d.git(&[
        "for-each-ref",
        "--format=%(upstream:short)",
        &format!("refs/heads/{branch}"),
    ])
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_branch_tracks_is_undone() {
    let d = Daemon::start().await;
    d.origin();
    d.git(&["branch", "feat"]);
    d.ok(
        "branch/upstream",
        json!({ "branch": "feat", "upstream": "origin/main" }),
    )
    .await;
    d.undo("Track origin/main from feat").await;
    assert_eq!(tracks(&d, "feat"), "");
    d.ok(
        "branch/upstream",
        json!({ "branch": "main", "upstream": null }),
    )
    .await;
    assert_eq!(tracks(&d, "main"), "");
    d.undo("Stop tracking for main").await;
    assert_eq!(tracks(&d, "main"), "origin/main");
    // A push can't be taken back; what it made the branch track can.
    d.ok(
        "push",
        json!({ "remote": "origin", "branch": "feat", "set_upstream": true }),
    )
    .await;
    assert_eq!(tracks(&d, "feat"), "origin/feat");
    d.undo("Track origin/feat from feat").await;
    assert_eq!(tracks(&d, "feat"), "");
    // A deleted branch comes back tracking what it did.
    d.git(&["branch", "-u", "origin/main", "feat"]);
    d.ok("branch/delete", json!({ "names": ["feat"] })).await;
    let title = titles(&d).await[0].clone();
    d.undo(&title).await;
    assert_eq!(tracks(&d, "feat"), "origin/main");
}

/// Where every branch and tag is, and which one is checked out.
fn places(d: &Daemon) -> String {
    d.git(&["for-each-ref", "refs/heads", "refs/tags"]) + &d.branch()
}

async fn flow(d: &Daemon) {
    d.ok(
        "flow/init",
        json!({
            "main": "main", "develop": "develop", "feature": "feature/",
            "release": "release/", "hotfix": "hotfix/", "version_tag": "v"
        }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn git_flow_is_undone_step_by_step() {
    let d = Daemon::start().await;
    let start = places(&d);
    flow(&d).await;
    let ready = places(&d);
    d.ok("flow/start", json!({ "kind": "release", "name": "1.0" }))
        .await;
    assert_eq!(d.branch(), "release/1.0");
    d.commit("version.ts", "1.0\n", "bump");
    let bumped = places(&d);
    d.ok("flow/finish", json!({ "kind": "release", "name": "1.0" }))
        .await;
    assert_eq!((d.branch(), d.at("release/1.0")), ("develop".into(), None));
    d.git(&["rev-parse", "v1.0"]);
    d.undo("Finish release 1.0").await;
    assert_eq!(places(&d), bumped, "main, develop, the tag and the branch");
    assert_eq!(d.dirt(), "");

    // The start can't be undone while its branch has a commit of its own.
    assert_eq!(d.get("undo").await[0]["available"], false);
    d.git(&["reset", "-q", "--hard", "HEAD~"]);
    d.undo("Start release 1.0").await;
    assert_eq!(places(&d), ready);
    d.undo("Set up Git Flow").await;
    assert_eq!(places(&d), start);
    assert_eq!(d.get("flow").await["initialized"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flow_that_stops_on_conflicts_is_undone_once_it_is_aborted() {
    let d = Daemon::start().await;
    flow(&d).await;
    d.ok("flow/start", json!({ "kind": "hotfix", "name": "1.1" }))
        .await;
    d.commit("src/cart.ts", "a\nhotfix\nc\n", "fix");
    d.git(&["switch", "-q", "develop"]);
    d.commit("src/cart.ts", "a\ndevelop\nc\n", "meanwhile");
    d.git(&["switch", "-q", "hotfix/1.1"]);
    let before = places(&d);
    // main and the tag are done; develop conflicts.
    d.stops("flow/finish", json!({ "kind": "hotfix", "name": "1.1" }))
        .await;
    let entry = d.get("undo").await[0].clone();
    assert_eq!(entry["title"], "Finish hotfix 1.1");
    assert!(entry["why"].as_str().unwrap().contains("abort the merge"));
    d.ok("op", json!({ "action": "abort" })).await;
    d.undo("Finish hotfix 1.1").await;
    assert_eq!(places(&d), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_flow_undo_with_changes_in_the_way_moves_nothing() {
    let d = Daemon::start().await;
    flow(&d).await;
    d.ok("flow/start", json!({ "kind": "feature", "name": "x" }))
        .await;
    d.commit("x.ts", "feature\n", "feature");
    d.git(&["switch", "-q", "develop"]);
    d.commit("dev.ts", "develop\n", "only on develop");
    d.git(&["switch", "-q", "feature/x"]);
    let before = places(&d);
    d.ok("flow/finish", json!({ "kind": "feature", "name": "x" }))
        .await;
    let finished = places(&d);
    // feature/x has no dev.ts, so git won't switch to it and lose this.
    d.write("dev.ts", "changed\n");
    let id = d.get("undo").await[0]["id"].clone();
    let (status, v) = d.post("undo", json!({ "id": id })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("dev.ts"), "{v}");
    assert_eq!(places(&d), finished);
    assert_eq!(d.read("dev.ts"), "changed\n");
    d.git(&["restore", "dev.ts"]);
    d.undo("Finish feature x").await;
    assert_eq!(places(&d), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn older_actions_are_undone_too_when_nothing_moved_them() {
    let d = Daemon::start().await;
    d.git(&["branch", "old"]);
    let was = d.tip("old");
    d.ok("branch/delete", json!({ "names": ["old"] })).await;
    d.write("a.ts", "1\n");
    d.ok("stage", json!({ "all": true })).await;
    d.ok("commit", json!({ "message": "Later" })).await;
    let list = d.get("undo").await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(list[1]["available"], true, "{list}");
    d.ok("undo", json!({ "id": list[1]["id"] })).await;
    assert_eq!(d.at("old"), Some(was));
    // The commit is still there, and still undoable.
    assert_eq!(d.git(&["log", "-1", "--format=%s"]), "Later");
    assert_eq!(titles(&d).await, ["Commit: Later"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_git_has_cleaned_up_is_not_offered() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "old"]);
    d.commit("a.ts", "1\n", "only here");
    d.git(&["switch", "-q", "main"]);
    d.ok("branch/delete", json!({ "names": ["old"], "force": true }))
        .await;
    d.git(&["reflog", "expire", "--expire=now", "--all"]);
    d.git(&["gc", "-q", "--prune=now"]);
    let entry = d.get("undo").await[0].clone();
    assert_eq!(entry["available"], false);
    assert!(entry["why"].as_str().unwrap().contains("cleaned up"));
}

/// Discarding changes to links, scripts and new files, then undoing it.
/// Nothing a link points at is ever written to.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn discarded_links_and_scripts_come_back_as_they_were() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let d = Daemon::start().await;
    let at = |p: &str| d.web.join(p);
    let relink = |to: &str, p: &str| {
        let _ = std::fs::remove_file(at(p));
        symlink(to, at(p)).unwrap();
    };
    let chmod = |p: &str, mode: u32| {
        std::fs::set_permissions(at(p), std::fs::Permissions::from_mode(mode)).unwrap();
    };
    let looks = || -> Vec<String> {
        [
            "a.txt", "b.txt", "link", "was-file", "was-link", "new-link", "run.sh", "new.sh",
        ]
        .iter()
        .map(|p| {
            let Ok(m) = at(p).symlink_metadata() else {
                return format!("{p}: gone");
            };
            match std::fs::read_link(at(p)) {
                Ok(to) => format!("{p} -> {}", to.display()),
                Err(_) => format!("{p}: {:o} {:?}", m.permissions().mode() & 0o777, d.read(p)),
            }
        })
        .collect()
    };
    d.write("a.txt", "a\n");
    d.write("b.txt", "b\n");
    d.write("was-file", "file\n");
    relink("a.txt", "link");
    relink("a.txt", "was-link");
    d.commit("run.sh", "echo 1\n", "links and a script");

    relink("b.txt", "link");
    relink("b.txt", "was-file");
    std::fs::remove_file(at("was-link")).unwrap();
    d.write("was-link", "now a file\n");
    relink("nowhere", "new-link");
    d.write("run.sh", "echo 2\n");
    chmod("run.sh", 0o755);
    d.write("new.sh", "echo new\n");
    chmod("new.sh", 0o755);
    let before = looks();

    let paths = [
        "link", "was-file", "was-link", "new-link", "run.sh", "new.sh",
    ];
    d.ok("discard", json!({ "paths": paths })).await;
    assert_eq!(d.git(&["status", "--porcelain"]), "");
    let title = titles(&d).await[0].clone();
    d.undo(&title).await;
    assert_eq!(looks(), before);
}
