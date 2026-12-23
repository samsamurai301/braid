//! The git client's write routes against real git, with bodies as the UI
//! sends them: what each does to the repo, what it answers, and how it's
//! undone.

#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Daemon, git_stops};
use serde_json::{Value, json};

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

#[tokio::test(flavor = "multi_thread")]
async fn an_interactive_rebase_moves_other_branches_along() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    let mut shas = Vec::new();
    for name in ["one", "two", "three", "four", "five"] {
        shas.push(d.commit(&format!("{name}.ts"), name, name));
        d.git(&["branch", &format!("at-{name}")]);
    }
    let elsewhere = d.root.join("elsewhere");
    d.git(&[
        "worktree",
        "add",
        "-q",
        "-b",
        "in-worktree",
        elsewhere.to_str().unwrap(),
        "feat~2",
    ]);
    d.git(&["switch", "-q", "main"]);
    let main = d.commit("main.ts", "m", "main moved");
    d.git(&["switch", "-q", "feat"]);
    let tip = d.tip("feat");
    let step = |i: usize, action: &str| json!({ "sha": shas[i], "action": action });
    let subjects = |rev: &str| d.git(&["log", "--format=%s", &format!("main..{rev}")]);

    // Reordered, folded, dropped: each branch follows the commit its own
    // commit ended up in, or the one before when its commit is dropped.
    let mut squash = step(1, "squash");
    squash["message"] = json!("two and one");
    let steps = json!([
        step(2, "pick"),
        step(0, "pick"),
        squash,
        step(3, "drop"),
        step(4, "pick"),
    ]);
    d.ok(
        "rebase",
        json!({ "onto": "main", "steps": steps, "autostash": true, "update_refs": true }),
    )
    .await;
    assert_eq!(subjects("feat"), "five\ntwo and one\nthree");
    assert_eq!(subjects("at-three"), "three");
    assert_eq!(subjects("at-one"), "two and one\nthree");
    assert_eq!(d.tip("at-two"), d.tip("at-one"));
    assert_eq!(d.tip("at-four"), d.tip("at-one"), "its commit was dropped");
    assert_eq!(d.tip("at-five"), d.tip("feat"));
    assert_eq!(
        d.tip("in-worktree"),
        shas[2],
        "a branch checked out elsewhere stays"
    );
    d.undo("Rebase interactively onto main").await;
    for (name, sha) in ["one", "two", "three", "four", "five"].iter().zip(&shas) {
        assert_eq!(d.tip(&format!("at-{name}")), *sha);
    }
    assert_eq!(d.tip("feat"), tip);

    // Not asked for, even where git's own config says otherwise: only the
    // branch itself moves.
    d.git(&["config", "rebase.updateRefs", "true"]);
    d.ok("rebase", json!({ "onto": "main", "update_refs": false }))
        .await;
    assert_eq!(d.tip("at-one"), shas[0]);
    assert_eq!(d.git(&["merge-base", "feat", "main"]), main);
}

/// The subjects and paths `history` answers with.
async fn line_history(d: &Daemon, path: &str, lines: &str, rev: &str) -> Vec<(String, String)> {
    let v = d
        .get(&format!(
            "history?path={path}&lines={lines}&rev={rev}&limit=50"
        ))
        .await;
    v["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["subject"].as_str().unwrap().to_string(),
                c["path"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn line_history_reads_the_lines_where_they_were_picked() {
    let d = Daemon::start().await;
    let subjects = |v: Vec<(String, String)>| v.into_iter().map(|(s, _)| s).collect::<Vec<_>>();
    d.commit("l.txt", "one\ntwo\nthree\n", "base");
    let old = d.commit("l.txt", "one\nTWO\nthree\n", "two");
    d.git(&["mv", "l.txt", "moved.txt"]);
    d.git(&["commit", "-qm", "moved"]);
    d.commit(
        "moved.txt",
        "zero\nzero\none\nTWO\nTHREE\n",
        "on top, and three",
    );

    // Line 2 of an older revision isn't line 2 now.
    assert_eq!(
        subjects(line_history(&d, "l.txt", "2,2", &old).await),
        ["two", "base"]
    );
    // At HEAD, back through the rename: each commit names its own path.
    let at = |s: &str, p: &str| (s.to_string(), p.to_string());
    assert_eq!(
        line_history(&d, "moved.txt", "5,5", "").await,
        [at("on top, and three", "moved.txt"), at("base", "l.txt")]
    );

    // In the working tree, lines above and a change to the line itself.
    d.write("moved.txt", "new\nzero\nzero\none\nTwo!\nTHREE\n");
    assert_eq!(
        subjects(line_history(&d, "moved.txt", "5,5", "WORK").await),
        ["two", "base"],
        "a changed line has the history of what it replaces"
    );
    assert_eq!(
        subjects(line_history(&d, "moved.txt", "6,6", "WORK").await),
        ["on top, and three", "base"]
    );
    assert!(
        line_history(&d, "moved.txt", "1,1", "WORK")
            .await
            .is_empty(),
        "a new line has no history yet"
    );
    // Staged, renamed again, and changed on disk since.
    d.git(&["mv", "moved.txt", "again.txt"]);
    d.git(&["add", "-A"]);
    d.write("again.txt", "TWO\n");
    assert_eq!(
        subjects(line_history(&d, "again.txt", "5,5", "INDEX").await),
        ["two", "base"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn branches_are_deleted_together_or_not_at_all() {
    let d = Daemon::start().await;
    let base = d.tip("main");
    for name in ["merged/a", "merged/b", "only/x"] {
        d.git(&["branch", name]);
    }
    d.git(&["switch", "-q", "only/x"]);
    d.commit("x.txt", "1\n", "x one");
    let x = d.commit("x.txt", "2\n", "x two");
    // On a branch that doesn't have main's newest commit: "merged" is about
    // any other branch, not the one checked out.
    d.git(&["switch", "-qc", "here", "main"]);
    d.git(&["switch", "-q", "main"]);
    let newer = d.commit("m.txt", "m\n", "newer main");
    d.git(&["branch", "merged/c"]);
    d.git(&["switch", "-q", "here"]);

    let names = json!(["merged/a", "only/x", "merged/b", "merged/c"]);
    let (status, v) = d
        .post("branch/delete", json!({ "names": names, "force": false }))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert_eq!(
        v["unmerged"],
        json!([{ "name": "only/x", "commits": 2 }]),
        "{v}"
    );
    assert_eq!(d.tip("merged/a"), base, "nothing went");

    d.ok(
        "branch/delete",
        json!({ "names": ["merged/a", "merged/b", "merged/c"], "force": false }),
    )
    .await;
    assert_eq!(d.at("merged/c"), None);
    d.undo("Delete 3 branches").await;
    assert_eq!(d.at("merged/a"), Some(base.clone()));
    assert_eq!(d.at("merged/c"), Some(newer));

    d.ok("branch/delete", json!({ "names": names, "force": true }))
        .await;
    assert_eq!(d.at("only/x"), None);
    d.undo("Delete 4 branches").await;
    assert_eq!(d.at("only/x"), Some(x));

    // Two that share commits nothing else has: deleting one is safe,
    // deleting both loses them.
    d.git(&["branch", "only/y", "only/x"]);
    let (_, v) = d
        .post(
            "branch/delete",
            json!({ "names": ["only/x", "only/y"], "force": false }),
        )
        .await;
    assert_eq!(v["unmerged"].as_array().unwrap().len(), 2, "{v}");
    d.ok(
        "branch/delete",
        json!({ "names": ["only/y"], "force": false }),
    )
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_delete_git_does_only_in_part_says_so_and_can_be_undone() {
    let d = Daemon::start().await;
    d.git(&["branch", "free"]);
    let free = d.tip("free");
    // Another worktree is in the middle of rebasing `held`: git keeps it.
    d.git(&["switch", "-qc", "held"]);
    d.commit("a.txt", "held\n", "held");
    d.git(&["switch", "-q", "main"]);
    d.commit("a.txt", "main\n", "main");
    let wt = d.root.join("web.worktrees/held");
    d.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "held"]);
    git_stops(&wt, &["rebase", "main"]);

    let (status, v) = d
        .post(
            "branch/delete",
            json!({ "names": ["free", "held"], "force": true }),
        )
        .await;
    assert_ne!(status, StatusCode::OK);
    let said = v["error"].as_str().unwrap();
    assert!(
        said.starts_with("Deleted free, but git kept held"),
        "{said}"
    );
    assert_eq!(d.at("free"), None);
    d.undo("Delete 2 branches").await;
    assert_eq!(d.at("free"), Some(free));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rename_is_unstaged_and_stashed_whole() {
    let d = Daemon::start().await;
    d.commit("old name.txt", "one\ntwo\nthree\nfour\n", "a file");
    d.commit("other.txt", "other\n", "another");
    d.git(&["mv", "old name.txt", "new.txt"]);
    d.write("other.txt", "changed\n");
    d.git(&["add", "other.txt"]);

    // As the UI sends it: the file's name now.
    d.ok("unstage", json!({ "paths": ["new.txt"] })).await;
    let counts = d.get("state").await["counts"].clone();
    assert_eq!(
        counts["staged"],
        1,
        "only other.txt is still staged: {}",
        d.dirt()
    );
    assert_eq!(d.git(&["diff", "--cached", "--name-only"]), "other.txt");

    d.ok("stage", json!({ "paths": ["old name.txt", "new.txt"] }))
        .await;
    d.write("new.txt", "one\ntwo\nthree\nfour\nfive\n");
    d.ok(
        "stash/push",
        json!({ "message": "the rename", "paths": ["new.txt"] }),
    )
    .await;
    assert_eq!(d.read("old name.txt"), "one\ntwo\nthree\nfour\n");
    assert_eq!(d.dirt(), "M  other.txt");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_with_brackets_is_that_file_only() {
    let d = Daemon::start().await;
    // How Next.js and SvelteKit name routes; to git, `[id].tsx` is also a
    // pattern that matches `i.tsx`.
    d.commit("app/[id].tsx", "one\n", "a route");
    d.commit("app/i.tsx", "one\n", "a page");
    let change = |d: &Daemon| {
        d.write("app/[id].tsx", "two\n");
        d.write("app/i.tsx", "two\n");
    };
    let only = json!({ "paths": ["app/[id].tsx"] });
    let staged = |d: &Daemon| d.git(&["diff", "--cached", "--name-only"]);

    change(&d);
    d.ok("stage", only.clone()).await;
    assert_eq!(staged(&d), "app/[id].tsx");
    d.ok("stage", json!({ "paths": ["app/i.tsx"] })).await;
    d.ok("unstage", only.clone()).await;
    assert_eq!(staged(&d), "app/i.tsx");
    d.ok("unstage", json!({ "paths": ["app/i.tsx"] })).await;

    d.ok("discard", only.clone()).await;
    assert_eq!(
        (d.read("app/[id].tsx"), d.read("app/i.tsx")),
        ("one\n".into(), "two\n".into())
    );

    change(&d);
    d.ok(
        "stash/push",
        json!({ "message": "", "paths": ["app/[id].tsx"] }),
    )
    .await;
    assert_eq!(
        (d.read("app/[id].tsx"), d.read("app/i.tsx")),
        ("one\n".into(), "two\n".into())
    );

    let before = d.tip("HEAD~2");
    d.ok(
        "reset-file",
        json!({ "path": "app/[id].tsx", "rev": before }),
    )
    .await;
    assert!(!d.web.join("app/[id].tsx").exists() && d.web.join("app/i.tsx").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_diff_or_merge_tool_holds_nothing_up() {
    let d = Daemon::start().await;
    d.commit("a.txt", "one\n", "a file");
    d.git(&["switch", "-qc", "feat"]);
    d.commit("a.txt", "feat\n", "on feat");
    d.git(&["switch", "-q", "main"]);
    d.commit("a.txt", "main\n", "on main");

    let (status, v) = d
        .post(
            "external",
            json!({ "kind": "diff", "path": "a.txt", "from": "work", "sha": null }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .starts_with("No diff tool is set")
    );

    // One that can't start says so.
    d.git(&["config", "diff.tool", "gone"]);
    d.git(&["config", "difftool.gone.cmd", "exit 127"]);
    d.git(&["config", "difftool.trustExitCode", "true"]);
    d.write("a.txt", "changed\n");
    let diff = json!({ "kind": "diff", "path": "a.txt", "from": "work", "sha": null });
    let (status, v) = d.post("external", diff.clone()).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{v}");

    // A tool that stays open until the test closes it.
    let closed = d.home.join("closed");
    let wait = format!("while [ ! -e '{}' ]; do sleep 0.05; done", closed.display());
    d.git(&["config", "diff.tool", "slow"]);
    d.git(&["config", "difftool.slow.cmd", &wait]);
    d.git(&["config", "merge.tool", "slow"]);
    d.git(&["config", "mergetool.keepBackup", "false"]);
    let merge = format!("{wait}; echo merged > \"$MERGED\"");
    d.git(&["config", "mergetool.slow.cmd", &merge]);
    d.git(&["config", "mergetool.slow.trustExitCode", "true"]);
    let running = async |d: &Daemon| {
        let (_, acts) = d
            .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
            .await;
        acts.as_array()
            .unwrap()
            .iter()
            .filter(|a| a["state"] == "running")
            .count()
    };
    let ended = async |d: &Daemon| {
        for _ in 0..200 {
            if running(d).await == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("the tool never ended");
    };

    d.write("b.txt", "new\n");
    d.ok("external", diff).await;
    assert_eq!(running(&d).await, 1, "the tool is still open");
    d.ok("stage", json!({ "paths": ["a.txt"] })).await;
    d.ok("commit", json!({ "message": "while it's open" }))
        .await;
    std::fs::write(&closed, "").unwrap();
    ended(&d).await;

    std::fs::remove_file(&closed).unwrap();
    d.stops("merge", json!({ "rev": "feat" })).await;
    d.ok(
        "external",
        json!({ "kind": "merge", "path": "a.txt", "from": null, "sha": null }),
    )
    .await;
    d.ok("stage", json!({ "paths": ["b.txt"] })).await;
    std::fs::write(&closed, "").unwrap();
    ended(&d).await;
    assert_eq!(d.read("a.txt"), "merged\n");
    assert_eq!(d.get("state").await["counts"]["conflicted"], 0);
}

/// Checking out `slow` waits in a filter until `go` exists, with git's
/// index lock held.
fn slow_checkout(d: &Daemon) -> std::path::PathBuf {
    let go = d.home.join("go");
    d.git(&["switch", "-qc", "slow"]);
    d.commit(".gitattributes", "*.big filter=slow\n", "a filter");
    d.commit("x.big", "big\n", "a big file");
    d.git(&["switch", "-q", "main"]);
    let smudge = format!(
        "while [ ! -e '{}' ]; do sleep 0.05; done; cat",
        go.display()
    );
    d.git(&["config", "filter.slow.smudge", &smudge]);
    d.git(&["config", "filter.slow.clean", "cat"]);
    go
}

async fn locked(d: &Daemon) {
    for _ in 0..400 {
        if d.web.join(".git/index.lock").exists() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("git never took the index lock");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_git_and_leaves_no_lock_behind() {
    let d = Daemon::start().await;
    slow_checkout(&d);
    let stop = async |d: &Daemon, id: &str| {
        let path = format!("/v1/activity/{id}/cancel");
        let (status, v) = d.call("POST", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{v}");
    };
    // The client picks the ID, so it can cancel before it has an answer.
    let first = d.post_as("act-checkout", "checkout", json!({ "rev": "slow" }));
    // A second write waits for the first; cancelled, it never starts.
    let second = async {
        locked(&d).await;
        let queued = d.post_as(
            "act-queued",
            "branch/create",
            json!({ "name": "never", "at": "HEAD" }),
        );
        let cancel = async {
            let a = d.wait_for("act-queued", "running").await;
            assert!(a["output"].as_str().unwrap().contains("Waiting"), "{a}");
            stop(&d, "act-queued").await;
        };
        let (answer, ()) = tokio::join!(queued, cancel);
        assert_eq!(answer.1["cancelled"], true, "{}", answer.1);
        assert!(
            d.web.join(".git/index.lock").exists(),
            "the first still runs"
        );
        stop(&d, "act-checkout").await;
    };
    let ((status, v), ()) = tokio::join!(first, second);
    assert_eq!(
        (status, &v["cancelled"]),
        (StatusCode::CONFLICT, &json!(true)),
        "{v}"
    );
    assert_eq!(
        d.activity("act-checkout").await.unwrap()["state"],
        "cancelled"
    );
    assert!(!d.web.join(".git/index.lock").exists());
    assert_eq!(d.branch(), "main");
    assert_eq!(d.at("never"), None);
    d.ok("branch/create", json!({ "name": "after", "at": "HEAD" }))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_finishes_and_can_be_undone_when_its_page_is_closed() {
    let d = Daemon::start().await;
    let go = slow_checkout(&d);
    {
        let page = d.post_as("act-1", "checkout", json!({ "rev": "slow" }));
        tokio::pin!(page);
        tokio::select! {
            _ = &mut page => panic!("the checkout should still be running"),
            () = locked(&d) => {}
        }
        // The page goes away with its request.
    }
    let other = d.post_as("act-2", "stage", json!({ "all": true, "paths": [] }));
    let finish = async {
        d.wait_for("act-2", "running").await;
        std::fs::write(&go, "").unwrap();
    };
    let ((status, v), ()) = tokio::join!(other, finish);
    assert_eq!(status, StatusCode::OK, "it waited for the first: {v}");
    assert_eq!(d.wait_for("act-1", "ok").await["title"], "Check out slow");
    assert_eq!(d.branch(), "slow");
    d.undo("Check out slow").await;
    assert_eq!(d.branch(), "main");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_does_what_its_choice_says() {
    let d = Daemon::start().await;
    // As a person who never wants fast-forwards has it.
    d.git(&["config", "merge.ff", "false"]);
    let main = d.tip("main");
    d.git(&["switch", "-qc", "feat"]);
    let feat = d.commit("feat.txt", "feat\n", "feat");
    d.git(&["switch", "-q", "main"]);
    let body = |ff: &str, squash: bool, no_commit: bool| json!({ "rev": "feat", "ff": ff, "squash": squash, "no_commit": no_commit, "message": null });

    d.ok("merge", body("auto", false, false)).await;
    assert_eq!(d.tip("main"), feat, "fast-forwarded");
    d.undo("Merge feat").await;
    assert_eq!(d.tip("main"), main);

    d.ok("merge", body("auto", true, false)).await;
    assert_eq!(
        (d.tip("main"), d.dirt()),
        (main.clone(), "A  feat.txt".into())
    );
    d.git(&["reset", "-q", "--hard"]);

    let (status, v) = d.post("merge", body("no", true, false)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // Stops before committing, where a fast-forward would have been possible.
    d.ok("merge", body("no", false, true)).await;
    assert_eq!(d.tip("main"), main);
    assert_eq!(d.get("state").await["op"]["kind"], "merge");
    let (status, v) = d.post("merge", body("only", false, true)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_rebase_onto_a_base_that_moved_is_offered() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    d.commit("feat.txt", "feat\n", "feat");
    let plan = async |d: &Daemon, onto: &str| {
        d.get(&format!("rebase/plan?onto={onto}")).await["moves"].clone()
    };
    assert_eq!(plan(&d, "main").await, false, "nothing would change");
    d.git(&["switch", "-q", "main"]);
    let main = d.commit("main.txt", "main\n", "main moves");
    d.git(&["switch", "-q", "feat"]);
    assert_eq!(plan(&d, "main").await, true);
    let v = d.get("rebase/plan?onto=main").await;
    let steps = json!([{ "sha": v["commits"][0]["sha"], "action": "pick" }]);
    d.ok(
        "rebase",
        json!({ "onto": "main", "steps": steps, "autostash": true, "update_refs": false }),
    )
    .await;
    assert_eq!(d.tip("feat~1"), main);

    // Replaying a merged history as it is drops the merge.
    let side = d.tip("feat");
    d.git(&["switch", "-qc", "side", "main"]);
    d.commit("side.txt", "side\n", "side");
    d.git(&["switch", "-q", "feat"]);
    d.git(&["merge", "-q", "--no-ff", "-m", "merge side", "side"]);
    assert_eq!(plan(&d, "main").await, true);
    assert_eq!(plan(&d, "side").await, true);
    assert_eq!(plan(&d, &side).await, true);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stash_survives_a_rename_that_fails_anywhere() {
    let d = Daemon::start().await;
    for (i, name) in ["first", "second", "third"].into_iter().enumerate() {
        d.write("src/cart.ts", &format!("stash {i}\n"));
        d.git(&["stash", "push", "-q", "-m", name]);
    }
    let kept = |d: &Daemon| {
        let list = d.git(&["stash", "list", "--format=%H"]);
        let mut texts: Vec<String> = list
            .lines()
            .map(|sha| d.git(&["show", &format!("{sha}:src/cart.ts")]))
            .collect();
        texts.sort();
        texts.dedup();
        texts
    };
    let all = ["stash 0", "stash 1", "stash 2"];
    // git asks this hook before each ref it changes; the nth time it says no.
    let hook = d.web.join(".git/hooks/reference-transaction");
    let calls = d.home.join("calls");
    for index in [0, 1] {
        for nth in 1..=8 {
            let _ = std::fs::remove_file(&calls);
            let script = format!(
                "#!/bin/sh\n[ \"$1\" = prepared ] || exit 0\necho x >> '{0}'\n[ $(wc -l < '{0}') -ne {nth} ]\n",
                calls.display()
            );
            std::fs::write(&hook, script).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            d.post(
                "stash/rename",
                json!({ "index": index, "message": format!("try {index} {nth}") }),
            )
            .await;
            assert_eq!(kept(&d), all, "stash@{{{index}}}, call {nth}");
        }
    }
    std::fs::remove_file(&hook).unwrap();
    while d.git(&["stash", "list"]).lines().count() > 3 {
        d.git(&["stash", "drop", "-q"]);
    }

    let when = d.git(&["log", "-1", "--format=%ct", "stash@{1}"]);
    let text = d.git(&["show", "stash@{1}:src/cart.ts"]);
    d.ok(
        "stash/rename",
        json!({ "index": 1, "message": "its new name" }),
    )
    .await;
    assert_eq!(d.git(&["stash", "list"]).lines().count(), 3);
    assert!(
        d.git(&["stash", "list", "--format=%gs", "-1"])
            .ends_with("its new name")
    );
    assert_eq!(d.git(&["show", "stash@{0}:src/cart.ts"]), text);
    assert_eq!(d.git(&["log", "-1", "--format=%ct", "stash@{0}"]), when);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_rebase_can_start_from_the_first_commit() {
    let d = Daemon::start().await;
    d.git(&["branch", "at-second"]);
    d.commit("c.ts", "c", "third");
    let before = d.tip("main");
    let plan = d.get("rebase/plan").await;
    let shas: Vec<&str> = plan["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["sha"].as_str().unwrap())
        .collect();
    assert_eq!(shas.len(), 3, "{plan}");
    let step = |sha: &str, action: &str| json!({ "sha": sha, "action": action });
    let mut first = step(shas[0], "reword");
    first["message"] = json!("the very first");
    let body = |steps: Value| json!({ "root": true, "steps": steps, "autostash": true, "update_refs": true });
    let subjects = || d.git(&["log", "--format=%s", "main"]);
    d.ok(
        "rebase",
        body(json!([
            first,
            step(shas[1], "pick"),
            step(shas[2], "fixup")
        ])),
    )
    .await;
    assert_eq!(subjects(), "second\nthe very first");
    assert_eq!(d.tip("at-second"), d.tip("main"));
    d.undo("Rebase from the first commit").await;
    assert_eq!(d.tip("main"), before);
    assert_eq!(d.tip("at-second"), shas[1]);

    // The first one can go, and the next starts the branch. The second
    // changes a file the first added, so it stops, and the banner names no
    // commit it lands on: there is none.
    d.stops(
        "rebase",
        body(json!([
            step(shas[0], "drop"),
            step(shas[1], "pick"),
            step(shas[2], "pick")
        ])),
    )
    .await;
    let op = d.get("state").await["op"].clone();
    assert_eq!(
        (&op["kind"], &op["onto"], &op["label"]),
        (&json!("rebase"), &Value::Null, &Value::Null)
    );
    let sides = d.get("conflict?path=src/cart.ts").await;
    assert_eq!(
        (&sides["ours_label"], &sides["theirs_label"]),
        (&json!("the commits before"), &json!("main"))
    );
    d.git(&["add", "src/cart.ts"]);
    d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(subjects(), "third\nsecond");
    d.undo("Rebase main from the first commit").await;
    assert_eq!(d.tip("main"), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn conflicts_are_foreseen_before_a_rebase_or_several_picks() {
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat"]);
    let one = d.commit("one.ts", "one", "one");
    let two = d.commit("src/cart.ts", "feat", "two");
    d.git(&["switch", "-q", "main"]);
    d.commit("src/cart.ts", "main", "main moved");
    let before = (d.dirt(), d.git(&["for-each-ref"]));
    let picks = d
        .get(&format!("predict?op=cherry-pick&revs={two},{one}"))
        .await;
    let stop = json!({ "sha": two, "subject": "two", "step": 2 });
    assert_eq!(
        (&picks["at"], &picks["total"]),
        (&stop, &json!(2)),
        "{picks}"
    );
    assert_eq!(picks["conflicts"], json!(["src/cart.ts"]));
    d.git(&["switch", "-q", "feat"]);
    let rebase = d.get("predict?op=rebase&rev=main").await;
    assert_eq!(rebase["at"], stop);
    let plan = d
        .get(&format!("predict?op=rebase&rev=main&revs={one}"))
        .await;
    assert_eq!(plan["clean"], true, "{plan}");
    let all = d.get("predict?op=rebase").await;
    assert_eq!((&all["clean"], &all["total"]), (&json!(true), &json!(4)));
    assert_eq!(
        (d.dirt(), d.git(&["for-each-ref"])),
        before,
        "nothing moved"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tag_says_who_made_it_and_whether_its_signature_holds() {
    let d = Daemon::start().await;
    let head = d.tip("main");
    d.ok("tag/create", json!({ "name": "v1", "at": "HEAD" }))
        .await;
    let light = d.get("tag?name=v1").await;
    assert_eq!(
        (&light["sha"], &light["subject"]),
        (&json!(head), &json!("second"))
    );
    assert_eq!(
        (&light["tagger"], &light["object"], &light["message"]),
        (&Value::Null, &Value::Null, &Value::Null)
    );

    let public = new_key(&d.root.join("key"));
    let signers = d.root.join("signers");
    d.git(&["config", "gpg.format", "ssh"]);
    d.git(&[
        "config",
        "user.signingKey",
        d.root.join("key").to_str().unwrap(),
    ]);
    let words = "Second\n\nWith a list:\n- of things";
    d.ok(
        "tag/create",
        json!({ "name": "rel/v2", "at": "main", "message": words, "sign": true }),
    )
    .await;
    // Nobody said who may sign: it can't be checked, which isn't "bad".
    let tag = d.get("tag?name=rel/v2").await;
    assert_eq!(tag["signature"]["status"], "error", "{tag}");
    assert_eq!(tag["message"], words);
    assert_eq!(
        (&tag["sha"], &tag["kind"]),
        (&json!(head), &json!("commit"))
    );
    assert!(tag["tagger"].is_string() && tag["time"].as_i64().unwrap() > 0);
    let email = tag["email"].as_str().unwrap();

    std::fs::write(&signers, format!("{email} {public}")).unwrap();
    d.git(&[
        "config",
        "gpg.ssh.allowedSignersFile",
        signers.to_str().unwrap(),
    ]);
    let signature = d.get("tag?name=rel/v2").await["signature"].clone();
    assert_eq!(
        (&signature["status"], &signature["signer"]),
        (&json!("good"), &json!(email)),
        "{signature}"
    );
    assert!(signature["key"].as_str().unwrap().contains("SHA256:"));
    // Signed, but not by anyone on the list.
    std::fs::write(
        &signers,
        format!("other@example.com {}", new_key(&d.root.join("other"))),
    )
    .unwrap();
    let signature = d.get("tag?name=rel/v2").await["signature"].clone();
    assert_eq!(signature["status"], "unknown", "{signature}");
    // Changed after it was signed.
    let text = d.git(&["cat-file", "tag", "rel/v2"]);
    std::fs::write(
        d.root.join("forged"),
        format!("{}\n", text.replace("Second", "Third")),
    )
    .unwrap();
    let forged = d.root.join("forged");
    let sha = d.git(&["hash-object", "-t", "tag", "-w", forged.to_str().unwrap()]);
    d.git(&["update-ref", "refs/tags/forged", &sha]);
    assert_eq!(d.get("tag?name=forged").await["signature"]["status"], "bad");

    let (status, v) = d.call("GET", &d.url("tag?name=nope"), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert_eq!(v["error"], "There is no tag nope.");
}

/// Makes an SSH key at `path`; its public half.
fn new_key(path: &std::path::Path) -> String {
    let made = std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-C", "", "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(made.success());
    std::fs::read_to_string(path.with_extension("pub")).unwrap()
}

/// `main` and `feat` differ in the last line of `list.txt`; the working copy
/// of `main` has it changed too, on the line `mine` says.
async fn changes_in_the_way(d: &Daemon, mine: usize) -> String {
    let list = |marks: &[(usize, &str)]| -> String {
        (1..=9)
            .map(|i| match marks.iter().find(|m| m.0 == i) {
                Some((_, word)) => format!("{word}\n"),
                None => format!("{i}\n"),
            })
            .collect()
    };
    d.commit("list.txt", &list(&[]), "list");
    d.git(&["switch", "-qc", "feat"]);
    d.commit("list.txt", &list(&[(9, "feat")]), "feat's line");
    d.git(&["switch", "-q", "main"]);
    let text = list(&[(mine, "mine")]);
    d.write("list.txt", &text);
    d.git(&["add", "list.txt"]);
    d.write("src/cart.ts", "unstaged\n");
    d.write("new.txt", "new\n");
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn local_changes_move_along_with_a_checkout_when_asked() {
    let d = Daemon::start().await;
    let mine = changes_in_the_way(&d, 1).await;
    let before = (d.dirt(), d.tip("main"));

    // git refuses, and says which files are in the way.
    let (status, v) = d.post("checkout", json!({ "rev": "feat" })).await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["in_the_way"], json!(["list.txt"]));
    assert_eq!((d.branch(), d.dirt()), ("main".into(), before.0.clone()));

    d.ok("checkout", json!({ "rev": "feat", "stash": true }))
        .await;
    assert_eq!(d.branch(), "feat");
    assert_eq!(d.read("list.txt"), mine.replace("9\n", "feat\n"));
    assert_eq!(d.read("src/cart.ts"), "unstaged\n");
    assert_eq!(d.dirt(), before.0, "staged and unstaged as they were");
    assert_eq!(d.git(&["stash", "list"]), "");
    d.undo("Check out feat").await;
    assert_eq!((d.branch(), d.dirt()), ("main".into(), before.0.clone()));
    assert_eq!((d.read("list.txt"), d.tip("main")), (mine, before.1));

    // A branch made on the way goes again with it.
    let body = json!({ "rev": "feat", "create": "next", "stash": true });
    d.ok("checkout", body).await;
    assert_eq!(d.branch(), "next");
    d.undo("Check out feat as next").await;
    assert_eq!((d.branch(), d.at("next")), ("main".into(), None));
    assert_eq!(d.dirt(), before.0);
    let body = json!({ "name": "again", "at": "feat", "checkout": true, "stash": true });
    d.ok("branch/create", body).await;
    assert_eq!((d.branch(), d.dirt()), ("again".into(), before.0));
}

#[tokio::test(flavor = "multi_thread")]
async fn changes_that_dont_fit_the_other_branch_are_never_lost() {
    let d = Daemon::start().await;
    let mine = changes_in_the_way(&d, 9).await;
    let before = d.dirt();
    let done = d
        .stops("checkout", json!({ "rev": "feat", "stash": true }))
        .await;
    assert_eq!(done["conflicts"], json!(["list.txt"]));
    assert_eq!(d.branch(), "feat");
    assert!(d.read("list.txt").contains("<<<<<<<"));
    let sides = d.get("conflict?path=list.txt").await;
    assert_eq!(
        (&sides["ours_label"], &sides["theirs_label"]),
        (&json!("feat"), &json!("the stash"))
    );
    assert_eq!(d.git(&["show", "stash@{0}:list.txt"]), mine.trim_end());
    d.undo("Check out feat").await;
    assert_eq!((d.branch(), d.dirt()), ("main".into(), before.clone()));
    assert_eq!(d.read("list.txt"), mine);
    assert_eq!(d.git(&["stash", "list"]), "");

    // A new file git doesn't have can't be put back over the branch's own,
    // so Braid says which it is and touches nothing.
    d.git(&["stash", "push", "-q", "-u"]);
    d.git(&["switch", "-q", "feat"]);
    d.commit("new.txt", "feat's\n", "new on feat");
    d.git(&["switch", "-q", "main"]);
    d.git(&["stash", "pop", "-q", "--index"]);
    assert_eq!(d.dirt(), before);
    for stash in [false, true] {
        let body = json!({ "rev": "feat", "stash": stash });
        let (status, v) = d.post("checkout", body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{v}");
        assert!(v["error"].as_str().unwrap().contains("new.txt"), "{v}");
        assert_eq!(v["in_the_way"], Value::Null, "stashing won't help");
        assert_eq!((d.branch(), d.dirt()), ("main".into(), before.clone()));
        assert_eq!(d.git(&["stash", "list"]), "");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stash_is_compared_with_the_files_on_disk() {
    let d = Daemon::start().await;
    d.commit("gone.txt", "gone\n", "gone");
    d.commit("kept.txt", "kept\n", "kept");
    d.write("src/cart.ts", "stashed\n");
    d.write("new.txt", "stashed\n");
    d.write("same.txt", "same\n");
    std::fs::remove_file(d.web.join("gone.txt")).unwrap();
    d.git(&["stash", "push", "-q", "-u"]);
    // Since then: another commit, a change to one of its files, one like
    // it, and a new file of the same name.
    d.commit("later.txt", "later\n", "later");
    d.write("src/cart.ts", "local\n");
    d.write("new.txt", "local\n");
    d.write("same.txt", "same\n");
    d.write("kept.txt", "changed\n");
    let before = d.dirt();
    let diff = d.get("diff?from=stash-work&index=0").await;
    let files: Vec<(&str, &str)> = diff["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["path"].as_str().unwrap(), f["status"].as_str().unwrap()))
        .collect();
    assert_eq!(
        files,
        [("gone.txt", "A"), ("new.txt", "M"), ("src/cart.ts", "M")],
        "only what the stash changed"
    );
    let lines: Vec<&str> = diff["files"][2]["hunks"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l["t"].as_str().unwrap())
        .collect();
    assert_eq!(lines, ["stashed", "local"]);
    let patch = d
        .get("patch?from=stash-work&index=0&paths=%5B%22new.txt%22%5D")
        .await;
    let patch = patch.as_str().unwrap();
    assert!(patch.contains("-stashed\n+local\n"), "{patch}");
    assert!(!patch.contains("cart.ts"), "{patch}");
    let map = d.get("map?from=stash-work&index=0").await;
    assert_eq!(map["files"], 3, "{map}");
    assert_eq!(d.dirt(), before, "looking changes nothing");
    d.git(&["checkout", "-q", "--", "kept.txt", "src/cart.ts"]);
    d.git(&["stash", "drop", "-q"]);
    let (status, _) = d
        .call("GET", &d.url("diff?from=stash-work&index=0"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conflict_comes_with_what_was_there_before() {
    let d = Daemon::start().await;
    let list =
        |first: &str, middle: &str, last: &str| format!("top\n{first}\n{middle}\n{last}\nend\n");
    let was = list("one", "a\nb\nc\nd\ne", "five");
    d.commit("list.txt", &was, "a list");
    d.git(&["switch", "-qc", "feat"]);
    d.commit("list.txt", &list("uno", "a\nb\nc\nd\ne", "cinq"), "feat's");
    d.commit("new.txt", "same\nfeat\n", "feat's file");
    d.git(&["rm", "-q", "src/cart.ts"]);
    d.git(&["commit", "-qm", "no cart"]);
    d.git(&["switch", "-q", "main"]);
    d.commit("list.txt", &list("ONE", "a\nb\nc\nd\ne", "FIVE"), "main's");
    d.commit("new.txt", "same\nmain\n", "main's file");
    d.commit("src/cart.ts", "changed\n", "a cart");
    d.stops("merge", json!({ "rev": "feat" })).await;

    let c = d.get("conflict?path=list.txt").await;
    assert!(!c["merged"].as_str().unwrap().contains("|||||||"), "{c}");
    // Some versions of git put a space after a marker without a name.
    let diff3 = |c: &Value| c["diff3"].as_str().unwrap().replace(" \n", "\n");
    assert_eq!(
        diff3(&c),
        "top\n<<<<<<<\nONE\n|||||||\none\n=======\nuno\n>>>>>>>\na\nb\nc\nd\ne\n\
         <<<<<<<\nFIVE\n|||||||\nfive\n=======\ncinq\n>>>>>>>\nend\n"
    );
    // Both made the file: there was nothing before.
    let c = d.get("conflict?path=new.txt").await;
    assert_eq!(c["kind"], "AA");
    let whole = "<<<<<<<\nsame\nmain\n|||||||\n=======\nsame\nfeat\n>>>>>>>\n";
    assert_eq!(diff3(&c), whole);
    // One deleted it: there are no lines to compare.
    let c = d.get("conflict?path=src/cart.ts").await;
    assert_eq!((&c["kind"], &c["diff3"]), (&json!("UD"), &Value::Null));
    // The index and the file are as git left them.
    d.ok("resolve", json!({ "path": "list.txt", "content": was }))
        .await;
    assert_eq!(d.read("list.txt"), was);
}

/// The commits with bisect marks in the graph, by subject.
async fn marked(d: &Daemon) -> Vec<String> {
    let log = d.get("log?limit=50").await;
    let mut out = Vec::new();
    for c in log["commits"].as_array().unwrap() {
        for l in c["refs"].as_array().unwrap() {
            if let Some(kind) = l["kind"].as_str().unwrap().strip_prefix("bisect-") {
                out.push(format!(
                    "{} {kind} {}",
                    c["subject"].as_str().unwrap(),
                    l["name"].as_str().unwrap()
                ));
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bisect_shows_its_marks_and_what_it_found() {
    let d = Daemon::start().await;
    let mut shas = Vec::new();
    for i in 0..8 {
        shas.push(d.commit("n.txt", &i.to_string(), &format!("c{i}")));
    }
    let mark = async |action: &str, i: Option<usize>| {
        let rev = i.map(|i| shas[i].clone());
        d.ok("bisect", json!({ "action": action, "rev": rev }))
            .await
    };
    let at = |d: &Daemon| {
        shas.iter()
            .position(|s| *s == d.git(&["rev-parse", "HEAD"]))
    };
    mark("start", None).await;
    assert_eq!(d.get("state").await["op"]["kind"], "bisect");
    assert!(marked(&d).await.is_empty());
    mark("bad", None).await;
    mark("good", Some(0)).await;
    assert_eq!(marked(&d).await, ["c7 bad bad", "c0 good good"]);
    // Between them git picks; one is skipped, then it narrows down to c5.
    let first = at(&d).unwrap();
    mark("skip", None).await;
    let skipped = format!("c{first} skip skipped");
    assert!(marked(&d).await.contains(&skipped));
    let detail = d.get(&format!("commit/{}", shas[first])).await;
    assert_eq!(detail["refs"][0]["kind"], "bisect-skip");
    while d.get("state").await["op"]["onto"].is_null() {
        let i = at(&d).unwrap();
        mark(if i >= 5 { "bad" } else { "good" }, None).await;
    }
    let op = d.get("state").await["op"].clone();
    assert_eq!(
        (&op["onto"], &op["message"]),
        (&json!(shas[5]), &json!("c5"))
    );
    assert!(marked(&d).await.contains(&"c5 bad bad".to_string()));
    mark("reset", None).await;
    assert_eq!(d.get("state").await["op"], Value::Null);
    assert_eq!((d.branch(), at(&d)), ("main".to_string(), Some(7)));
    assert!(marked(&d).await.is_empty());

    // Everything between is skipped: git can't tell, and Braid says so.
    mark("start", None).await;
    mark("bad", Some(3)).await;
    mark("good", Some(1)).await;
    mark("skip", None).await;
    let op = d.get("state").await["op"].clone();
    assert_eq!((&op["onto"], &op["total"]), (&Value::Null, &json!(2)));
    mark("reset", None).await;

    // Words of the person's own, chosen in a terminal.
    d.git(&[
        "bisect",
        "start",
        "--term-new=slow",
        "--term-old=fast",
        &shas[7],
        &shas[0],
    ]);
    assert_eq!(marked(&d).await, ["c7 bad slow", "c0 good fast"]);
    let (status, _) = d.post("bisect", json!({ "action": "explode" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bisect_mark_git_cant_follow_leaves_nothing_behind() {
    let d = Daemon::start().await;
    let shas: Vec<String> = (0..6)
        .map(|i| d.commit("n.txt", &format!("{i}\n"), &format!("c{i}")))
        .collect();
    let mark = async |action: &str, rev: Option<&str>| {
        d.post("bisect", json!({ "action": action, "rev": rev }))
            .await
    };
    let waits = async || d.get("state").await["op"]["waits_for"].clone();
    d.write("n.txt", "mine\n");
    assert_eq!(mark("start", None).await.0, StatusCode::OK);
    assert_eq!(waits().await, Value::Null);
    assert_eq!(mark("bad", None).await.0, StatusCode::OK);
    assert_eq!(waits().await, "good", "HEAD has its mark");

    // The next commit to try is other than the file on disk.
    let (status, v) = mark("good", Some(&shas[0])).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(v["in_the_way"], json!(["n.txt"]));
    assert_eq!(marked(&d).await, ["c5 bad bad"]);
    assert_eq!(
        (d.read("n.txt").as_str(), waits().await),
        ("mine\n", json!("good"))
    );

    // A commit is one or the other: git would keep both and be stuck.
    let (status, v) = mark("good", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let why = v["error"].as_str().unwrap();
    assert!(why.contains("is marked bad already"), "{why}");
    assert_eq!(marked(&d).await, ["c5 bad bad"]);

    // Out of the way, the same mark goes through.
    d.git(&["stash", "push", "-q"]);
    assert_eq!(mark("good", Some(&shas[0])).await.0, StatusCode::OK);
    assert_eq!(waits().await, Value::Null);
    while d.get("state").await["op"]["onto"].is_null() {
        let at = d.git(&["rev-parse", "HEAD"]);
        let i = shas.iter().position(|s| *s == at).unwrap();
        // A mark that moves the bad end fails as harmlessly.
        d.write("n.txt", "mine again\n");
        let action = if i >= 2 { "bad" } else { "good" };
        let before = marked(&d).await;
        if mark(action, None).await.0 != StatusCode::OK {
            assert_eq!(marked(&d).await, before);
        }
        d.git(&["checkout", "-q", "--", "."]);
        if marked(&d).await == before {
            assert_eq!(mark(action, None).await.0, StatusCode::OK);
        }
    }
    assert_eq!(d.get("state").await["op"]["onto"], json!(shas[2]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reset_keeps_what_its_kind_keeps_and_is_undone() {
    let d = Daemon::start().await;
    let old = d.commit("n.txt", "one\n", "one");
    let tip = d.commit("n.txt", "two\n", "two");
    // Work on top: one file staged, one in part, one not.
    d.write("staged.txt", "s\n");
    d.write("part.txt", "staged\n");
    d.git(&["add", "staged.txt", "part.txt"]);
    d.write("part.txt", "staged\nand not\n");
    d.write("src/cart.ts", "loose\n");
    let before = d.dirt();
    for (mode, after) in [
        (
            "soft",
            "M  n.txt\nAM part.txt\n M src/cart.ts\nA  staged.txt",
        ),
        (
            "mixed",
            "M n.txt\n M src/cart.ts\n?? part.txt\n?? staged.txt",
        ),
        ("hard", ""),
    ] {
        d.ok("reset", json!({ "to": old, "mode": mode })).await;
        assert_eq!(d.tip("main"), old, "{mode}");
        assert_eq!(d.dirt(), after, "{mode}");
        assert_eq!(
            d.read("n.txt"),
            if mode == "hard" { "one\n" } else { "two\n" }
        );
        d.undo(&format!("Reset to {old}")).await;
        assert_eq!(
            (d.tip("main"), d.dirt()),
            (tip.clone(), before.clone()),
            "{mode}"
        );
        assert_eq!(d.read("src/cart.ts"), "loose\n", "{mode}");
        assert_eq!(d.git(&["show", ":part.txt"]), "staged", "{mode}");
        assert_eq!(d.read("part.txt"), "staged\nand not\n", "{mode}");
    }
    // Something was staged since: undoing would throw that away.
    d.ok("reset", json!({ "to": old, "mode": "mixed" })).await;
    d.git(&["add", "src/cart.ts"]);
    let list = d.get("undo").await;
    assert_eq!(list[0]["available"], false, "{list}");
    let (status, _) = d
        .post("reset", json!({ "to": "nope", "mode": "soft" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Every write the daemon offers has to be called by a test here. What each
/// call proves is up to that test.
#[test]
fn every_write_route_is_called_by_a_test() {
    let tests = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut calls = String::new();
    for f in std::fs::read_dir(tests).unwrap() {
        let path = f.unwrap().path();
        if path.extension().is_some_and(|e| e == "rs") {
            let text = std::fs::read_to_string(path).unwrap();
            calls.extend(text.split_whitespace());
        }
    }
    let routes = include_str!("../src/repo/mod.rs").split(".route(").skip(1);
    let mut count = 0;
    for r in routes.filter(|r| r.contains("post(")) {
        let path = r.split('"').nth(1).unwrap();
        let named = match path.strip_prefix("{r}/") {
            // `ok("stage", …)`, or `post_as("an-id", "stage", …)`.
            Some(rest) => ["(\"", ",\""]
                .iter()
                .any(|before| calls.contains(&format!("{before}{rest}\","))),
            // An ID in the middle: the end says which one it is.
            None => calls.contains(&format!("{}\"", path.rsplit('}').next().unwrap())),
        };
        assert!(named, "no test calls {path}");
        count += 1;
    }
    assert!(count > 50, "{count} routes");
}
