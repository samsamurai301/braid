//! Writes that reach a remote, against real bare repos on disk: what goes
//! there, what stays, and that nothing goes when Braid's view is old.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::Path;

use axum::http::StatusCode;
use common::{Daemon, git};
use serde_json::json;

/// The remote's branches (or tags), each with its commit's subject.
fn there(bare: &Path, kind: &str) -> String {
    git(
        bare,
        &[
            "for-each-ref",
            "--format=%(refname:short) %(subject)",
            &format!("refs/{kind}"),
        ],
    )
}

fn tracks(d: &Daemon, branch: &str) -> String {
    let r = format!("refs/heads/{branch}");
    d.git(&["for-each-ref", "--format=%(upstream:short)", &r])
}

/// Someone else pushes a commit to `branch`, which Braid hasn't fetched.
fn someone_pushes(d: &Daemon, bare: &Path, branch: &str) {
    let clone = d.root.join("someone");
    git(&d.root, &["clone", "-q", bare.to_str().unwrap(), "someone"]);
    common::pin(&clone);
    git(&clone, &["switch", "-q", branch]);
    std::fs::write(clone.join("theirs.ts"), "x\n").unwrap();
    git(&clone, &["add", "-A"]);
    git(&clone, &["commit", "-qm", "someone's"]);
    git(&clone, &["push", "-q"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_is_renamed_here_and_on_its_remote() {
    let d = Daemon::start().await;
    let bare = d.origin();
    d.git(&["switch", "-qc", "old"]);
    d.commit("a.ts", "1\n", "pushed");
    d.git(&["push", "-qu", "origin", "old"]);
    d.commit("a.ts", "2\n", "not pushed");
    let tip = d.tip("HEAD");
    d.ok(
        "branch/rename",
        json!({ "from": "old", "to": "new", "on_remote": "origin/old" }),
    )
    .await;
    // The commit that wasn't pushed still isn't.
    assert_eq!(there(&bare, "heads"), "main second\nnew pushed");
    assert_eq!((d.branch(), d.tip("HEAD")), ("new".into(), tip.clone()));
    assert_eq!(tracks(&d, "new"), "origin/new");
    assert_eq!(d.git(&["rev-list", "--count", "@{upstream}.."]), "1");
    // Undo renames it back here, where it tracks what's on the remote now.
    d.undo("Rename old to new").await;
    assert_eq!((d.branch(), d.tip("HEAD")), ("old".into(), tip));
    assert_eq!(tracks(&d, "old"), "origin/new");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_the_remote_refuses_changes_nothing() {
    let d = Daemon::start().await;
    let bare = d.origin();
    for b in ["old", "taken"] {
        d.git(&["branch", b]);
        d.git(&["push", "-qu", "origin", b]);
    }
    d.git(&["branch", "-D", "taken"]);
    let all = there(&bare, "heads");
    let rename = json!({ "from": "old", "to": "taken", "on_remote": "origin/old" });
    let (status, v) = d.post("branch/rename", rename).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("origin/taken"), "{v}");

    someone_pushes(&d, &bare, "old");
    let rename = json!({ "from": "old", "to": "new", "on_remote": "origin/old" });
    let (status, v) = d.post("branch/rename", rename).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("since the last fetch"),
        "{v}"
    );
    assert_eq!(
        there(&bare, "heads"),
        all.replace("old second", "old someone's")
    );
    assert!(d.at("old").is_some() && d.at("new").is_none());

    // Not what it tracks any more: the page that asked was out of date.
    d.git(&["branch", "--unset-upstream", "old"]);
    let rename = json!({ "from": "old", "to": "new", "on_remote": "origin/old" });
    let (status, _) = d.post("branch/rename", rename).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(d.at("old").is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_that_cannot_do_all_or_nothing_still_renames() {
    let d = Daemon::start().await;
    let bare = d.origin();
    git(&bare, &["config", "receive.advertiseAtomic", "false"]);
    d.git(&["branch", "old"]);
    d.git(&["push", "-qu", "origin", "old"]);
    d.ok(
        "branch/rename",
        json!({ "from": "old", "to": "new", "on_remote": "origin/old" }),
    )
    .await;
    assert_eq!(there(&bare, "heads"), "main second\nnew second");
}

#[tokio::test(flavor = "multi_thread")]
async fn branches_go_here_and_on_their_remotes_together() {
    let d = Daemon::start().await;
    let (origin, fork) = (d.origin(), d.remote("fork"));
    for (b, remote, there) in [
        ("one", "origin", "one"),
        ("two", "fork", "other-name"),
        ("local", "", ""),
    ] {
        d.git(&["branch", b]);
        if !remote.is_empty() {
            d.git(&["push", "-qu", remote, &format!("{b}:{there}")]);
        }
    }
    d.ok(
        "branch/delete",
        json!({ "names": ["one", "two", "local"], "force": false, "on_remotes": ["origin/one", "fork/other-name"] }),
    )
    .await;
    assert_eq!(d.git(&["branch", "--format=%(refname:short)"]), "main");
    assert_eq!(there(&origin, "heads"), "main second");
    assert_eq!(there(&fork, "heads"), "main second");
    // Here they come back; on the remotes they don't.
    d.undo("Delete 3 branches").await;
    assert!(d.at("one").is_some() && d.at("two").is_some());
    assert_eq!(there(&origin, "heads"), "main second");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_both_copies_counts_what_only_they_have() {
    let d = Daemon::start().await;
    let bare = d.origin();
    d.git(&["switch", "-qc", "feat"]);
    d.commit("a.ts", "1\n", "one");
    d.commit("a.ts", "2\n", "two");
    d.git(&["push", "-qu", "origin", "feat"]);
    // Here it's one behind its remote copy, which has "two" too.
    d.git(&["reset", "-q", "--hard", "HEAD~"]);
    d.git(&["switch", "-q", "main"]);
    // On its own the local branch loses nothing: origin/feat has it all.
    let both = json!({ "names": ["feat"], "force": false, "on_remotes": ["origin/feat"] });
    let (status, v) = d.post("branch/delete", both).await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["unmerged"], json!([{ "name": "feat", "commits": 2 }]));
    assert_eq!(there(&bare, "heads"), "feat two\nmain second");
    assert!(d.at("feat").is_some());
    let both = json!({ "names": ["feat"], "force": true, "on_remotes": ["origin/feat"] });
    d.ok("branch/delete", both).await;
    assert_eq!(there(&bare, "heads"), "main second");
    assert_eq!(d.at("feat"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_goes_when_the_remote_moved_or_another_branch_tracks_it() {
    let d = Daemon::start().await;
    let bare = d.origin();
    d.git(&["branch", "--track", "from-main", "origin/main"]);
    let main_too = json!({ "names": ["from-main"], "force": true, "on_remotes": ["origin/main"] });
    let (status, v) = d.post("branch/delete", main_too).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("main tracks"), "{v}");
    assert!(d.at("from-main").is_some());

    d.git(&["branch", "feat"]);
    d.git(&["push", "-qu", "origin", "feat"]);
    someone_pushes(&d, &bare, "feat");
    let both = json!({ "names": ["feat"], "force": true, "on_remotes": ["origin/feat"] });
    let (status, v) = d.post("branch/delete", both).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("origin/feat"), "{v}");
    assert_eq!(there(&bare, "heads"), "feat someone's\nmain second");
    assert!(d.at("feat").is_some(), "it stays here too");
}

#[tokio::test(flavor = "multi_thread")]
async fn several_branches_are_pushed_each_to_its_own_place() {
    let d = Daemon::start().await;
    let (origin, fork) = (d.origin(), d.remote("fork"));
    d.git(&["branch", "fresh"]);
    d.git(&["branch", "one"]);
    d.git(&["push", "-qu", "fork", "one:elsewhere"]);
    d.git(&["switch", "-q", "one"]);
    d.commit("a.ts", "1\n", "more of one");
    d.git(&["switch", "-q", "main"]);
    let done = d
        .ok(
            "push/branches",
            json!({ "branches": [
                { "branch": "one", "remote": "fork", "to": "elsewhere", "track": false },
                { "branch": "fresh", "remote": "origin", "to": "fresh", "track": true },
            ] }),
        )
        .await;
    assert_eq!(there(&fork, "heads"), "elsewhere more of one\nmain second");
    assert_eq!(there(&origin, "heads"), "fresh second\nmain second");
    assert_eq!(tracks(&d, "fresh"), "origin/fresh");
    assert_eq!(tracks(&d, "one"), "fork/elsewhere");
    assert!(done["undo"].is_string(), "what fresh tracks can be undone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_refused_for_one_branch_says_which_went() {
    let d = Daemon::start().await;
    let bare = d.origin();
    for b in ["one", "two"] {
        d.git(&["branch", b]);
        d.git(&["push", "-qu", "origin", b]);
    }
    someone_pushes(&d, &bare, "two");
    for b in ["one", "two"] {
        d.git(&["switch", "-q", b]);
        d.commit(&format!("{b}.ts"), "1\n", &format!("more of {b}"));
    }
    let (status, v) = d
        .post(
            "push/branches",
            json!({ "branches": [
                { "branch": "one", "remote": "origin", "to": "one", "track": false },
                { "branch": "two", "remote": "origin", "to": "two", "track": false },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let why = v["error"].as_str().unwrap();
    assert!(
        why.contains("Pushed one.") && why.contains("origin/two"),
        "{why}"
    );
    assert_eq!(
        there(&bare, "heads"),
        "main second\none more of one\ntwo someone's"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn several_branches_fast_forward_together_or_not_at_all() {
    let d = Daemon::start().await;
    d.origin();
    for b in ["one", "two", "split"] {
        d.git(&["switch", "-qc", b]);
        d.commit(&format!("{b}.ts"), "1\n", b);
        d.git(&["push", "-qu", "origin", b]);
        d.git(&["reset", "-q", "--hard", "HEAD~"]);
    }
    d.commit("other.ts", "1\n", "not on origin");
    d.git(&["switch", "-q", "one"]);
    let before = d.git(&["for-each-ref", "refs/heads"]);
    let (status, v) = d
        .post("branch/ff", json!({ "branches": ["one", "two", "split"] }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("split"), "{v}");
    assert_eq!(d.git(&["for-each-ref", "refs/heads"]), before);

    d.ok("branch/ff", json!({ "branches": ["one", "two"] }))
        .await;
    assert_eq!(d.tip("one"), d.tip("origin/one"));
    assert_eq!(d.tip("two"), d.tip("origin/two"));
    assert!(
        d.web.join("one.ts").exists(),
        "the one checked out, on disk"
    );
    d.undo("Fast-forward 2 branches").await;
    assert_eq!(d.git(&["for-each-ref", "refs/heads"]), before);
    assert_eq!(d.dirt(), "");
    // One, to a place of its own.
    d.ok("branch/ff", json!({ "branch": "two", "to": "origin/two" }))
        .await;
    assert_eq!(d.tip("two"), d.tip("origin/two"));
}

#[tokio::test(flavor = "multi_thread")]
async fn tags_are_pushed_and_deleted_together() {
    let d = Daemon::start().await;
    let bare = d.origin();
    d.ok(
        "tag/create",
        json!({ "name": "v1", "at": "HEAD~", "message": "One", "sign": false }),
    )
    .await;
    for t in ["v2", "v3"] {
        d.ok(
            "tag/create",
            json!({ "name": t, "at": "HEAD", "message": null, "sign": false }),
        )
        .await;
    }
    assert_eq!(d.git(&["cat-file", "-t", "v1"]), "tag");
    d.ok(
        "tag/push",
        json!({ "remote": "origin", "names": ["v1", "v2"] }),
    )
    .await;
    assert_eq!(there(&bare, "tags"), "v1 One\nv2 second");
    // v3 was never pushed: that stops nothing.
    d.ok(
        "tag/delete",
        json!({ "names": ["v1", "v2", "v3"], "remote": "origin" }),
    )
    .await;
    assert_eq!(
        (there(&bare, "tags"), d.git(&["tag"])),
        (String::new(), String::new())
    );
    d.undo("Delete 3 tags").await;
    assert_eq!(d.git(&["tag"]), "v1\nv2\nv3");
    assert_eq!(there(&bare, "tags"), "");

    // When the remote can't be reached, the tags stay here as well.
    std::fs::rename(&bare, d.root.join("away.git")).unwrap();
    let (status, _) = d
        .post("tag/delete", json!({ "names": ["v1"], "remote": "origin" }))
        .await;
    assert!(!status.is_success());
    assert_eq!(d.git(&["tag"]), "v1\nv2\nv3");
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_branches_are_deleted_together_as_last_seen() {
    let d = Daemon::start().await;
    let bare = d.origin();
    for b in ["one", "two", "three"] {
        d.git(&["push", "-q", "origin", &format!("main:{b}")]);
    }
    someone_pushes(&d, &bare, "three");
    let (status, v) = d
        .post(
            "remote/delete-branch",
            json!({ "remote": "origin", "names": ["one", "three"] }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("origin/three"), "{v}");
    assert_eq!(there(&bare, "heads").lines().count(), 4, "one stays too");
    d.ok(
        "remote/delete-branch",
        json!({ "remote": "origin", "names": ["one", "two"] }),
    )
    .await;
    assert_eq!(there(&bare, "heads"), "main second\nthree someone's");
    assert_eq!(
        d.git(&["for-each-ref", "--format=%(refname:short)", "refs/remotes"]),
        "origin/main\norigin/three"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stashes_are_dropped_only_when_they_are_still_the_ones_shown() {
    let d = Daemon::start().await;
    for name in ["one", "two", "three"] {
        d.write("src/cart.ts", &format!("{name}\n"));
        d.git(&["stash", "push", "-qm", name]);
    }
    let shas = [d.tip("stash@{1}"), d.tip("stash@{2}")];
    let drop = json!({ "indexes": [1, 2], "shas": shas });
    // A terminal stashes something: every index moves by one.
    d.write("src/cart.ts", "four\n");
    d.git(&["stash", "push", "-qm", "four"]);
    let (status, _) = d.post("stash/drop", drop).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(d.git(&["stash", "list"]).lines().count(), 4);
    d.ok(
        "stash/drop",
        json!({ "indexes": [3, 2], "shas": [shas[1], shas[0]] }),
    )
    .await;
    assert_eq!(
        d.git(&["stash", "list", "--format=%gs"]),
        "On main: four\nOn main: three"
    );
}
