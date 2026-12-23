//! Worktree per task against real git: create, set up, park and remove,
//! and removal leaves no worktree, branch or folder behind (Phase 2's
//! acceptance criterion for "Worktree per task").

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use braid_ws::Error;
use braid_ws::worktree::{self, BRANCH_PREFIX};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "init.defaultBranch=main",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn commit(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", msg]);
}

/// A workspace folder holding one repo, `web`, with an ignored folder.
fn workspace() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let web = tmp.path().canonicalize().unwrap().join("web");
    std::fs::create_dir_all(&web).unwrap();
    git(&web, &["init", "-q"]);
    write(&web, "src/cart.ts", "export const total = 1;\n");
    write(&web, ".gitignore", "node_modules/\n");
    commit(&web, "first");
    (tmp, web)
}

fn branches(repo: &Path) -> Vec<String> {
    git(repo, &["branch", "--format=%(refname:short)"])
        .lines()
        .map(str::to_string)
        .collect()
}

fn quiet() -> (Stdio, Stdio) {
    (Stdio::null(), Stdio::null())
}

#[test]
fn create_set_up_park_and_remove_leaves_nothing_behind() {
    let (_tmp, web) = workspace();

    let wt = worktree::create(&web, "Fix cart totals", None).unwrap();
    assert_eq!(wt.name, "fix-cart-totals");
    let expected = web.with_file_name("web.worktrees").join("fix-cart-totals");
    assert_eq!(wt.path.canonicalize().unwrap(), expected);
    assert_eq!(wt.branch.as_deref(), Some("braid/fix-cart-totals"));
    assert!(!wt.main && !wt.missing && !wt.parked());
    let meta = wt.meta.clone().unwrap();
    assert!(ulid::Ulid::from_string(&meta.id).is_ok());
    assert_eq!(meta.base.as_deref(), Some("main"));
    assert_eq!(meta.branch.as_deref(), Some("braid/fix-cart-totals"));
    assert!(meta.created > 0);
    assert!(expected.join("src/cart.ts").is_file());

    let list = worktree::list(&web).unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].main && list[0].meta.is_none());
    assert_eq!(list[1], wt);

    // Setup runs in the worktree with its names; ignored output is fine.
    let (out, err) = quiet();
    let script = r#"mkdir -p node_modules && printf '%s|%s|%s' "$BRAID_WORKTREE_NAME" "$(basename "$BRAID_REPO")" "$(basename "$PWD")" > node_modules/setup.out"#;
    let run = worktree::run_setup(&web, "fix-cart-totals", script, out, err).unwrap();
    assert!(run.ok());
    assert_eq!(
        std::fs::read_to_string(expected.join("node_modules/setup.out")).unwrap(),
        "fix-cart-totals|web|fix-cart-totals"
    );
    // A failing setup keeps the worktree and records the exit code.
    let (out, err) = quiet();
    let failed = worktree::run_setup(&web, "fix-cart-totals", "exit 3", out, err).unwrap();
    assert_eq!(failed.code, Some(3));
    let listed = &worktree::list(&web).unwrap()[1];
    assert_eq!(listed.meta.as_ref().unwrap().setup, Some(failed));
    assert_eq!(listed.meta.as_ref().unwrap().id, meta.id);

    // Park, then bring back; the record and its ID stay.
    assert!(
        worktree::set_parked(&web, "fix-cart-totals", true)
            .unwrap()
            .parked()
    );
    assert!(worktree::list(&web).unwrap()[1].parked());
    let back = worktree::set_parked(&web, "braid/fix-cart-totals", false).unwrap();
    assert!(!back.parked());
    assert_eq!(back.meta.unwrap().id, meta.id);

    let status = worktree::status(&worktree::list(&web).unwrap()[1]).unwrap();
    assert_eq!(status.changed, 0);
    assert_eq!(status.ahead_behind, Some((0, 0)));

    // Nothing would be lost, so removal needs no force, ignored files and all.
    assert!(worktree::loss(&web, "fix-cart-totals").unwrap().is_empty());
    let removed = worktree::remove(&web, "fix-cart-totals", false).unwrap();
    assert_eq!(
        removed.deleted_branch.as_deref(),
        Some("braid/fix-cart-totals")
    );
    assert_eq!(removed.kept_branch, None);
    assert!(!expected.exists());
    assert!(!web.with_file_name("web.worktrees").exists());
    assert_eq!(worktree::list(&web).unwrap().len(), 1);
    assert_eq!(branches(&web), ["main"]);
    let admin = web.join(".git/worktrees");
    assert!(!admin.exists() || std::fs::read_dir(admin).unwrap().next().is_none());
}

/// A park made while setup runs survives setup recording how it went.
#[test]
fn parking_during_setup_is_kept() {
    let (_tmp, web) = workspace();
    let wt = worktree::create(&web, "slow setup", None).unwrap();
    let (started, go) = (wt.path.join(".started"), wt.path.join(".go"));
    let setup = std::thread::spawn({
        let web = web.clone();
        move || {
            let (out, err) = quiet();
            let script = r#"touch .started; while [ ! -f .go ]; do sleep 0.02; done"#;
            worktree::run_setup(&web, "slow-setup", script, out, err).unwrap()
        }
    });
    while !started.exists() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    worktree::set_parked(&web, "slow-setup", true).unwrap();
    std::fs::write(&go, "").unwrap();
    assert!(setup.join().unwrap().ok());

    let listed = worktree::list(&web).unwrap();
    let wt = listed.iter().find(|w| w.name == "slow-setup").unwrap();
    assert!(wt.parked(), "setup put the park back");
    assert!(wt.meta.as_ref().unwrap().setup.is_some());
}

#[test]
fn removal_is_refused_while_work_would_be_lost() {
    let (_tmp, web) = workspace();
    let wt = worktree::create(&web, "task", None).unwrap();

    write(&wt.path, "src/cart.ts", "export const total = 2;\n");
    write(&wt.path, "src/new.ts", "x\n");
    let err = worktree::remove(&web, "task", false).unwrap_err();
    let Error::WouldLoseWork { name, loss } = &err else {
        panic!("{err}");
    };
    assert_eq!(name, "task");
    assert_eq!(loss.uncommitted, ["src/cart.ts", "src/new.ts"]);
    assert_eq!(loss.commits, 0);
    assert_eq!(err.to_string(), "task has 2 uncommitted changes.");
    let status = worktree::status(&worktree::list(&web).unwrap()[1]).unwrap();
    assert_eq!(status.changed, 2);

    commit(&wt.path, "work");
    let loss = worktree::loss(&web, "task").unwrap();
    assert_eq!((loss.uncommitted.len(), loss.commits), (0, 1));
    assert!(worktree::remove(&web, "task", false).is_err());
    assert!(wt.path.exists());

    // Once main has the commit, nothing is lost.
    git(&web, &["merge", "-q", "--ff-only", "braid/task"]);
    let removed = worktree::remove(&web, "task", false).unwrap();
    assert_eq!(removed.deleted_branch.as_deref(), Some("braid/task"));
    assert_eq!(branches(&web), ["main"]);

    // Force loses the work on purpose.
    let scratch = worktree::create(&web, "scratch", None).unwrap();
    write(&scratch.path, "a.ts", "a\n");
    commit(&scratch.path, "scratch");
    write(&scratch.path, "b.ts", "b\n");
    let removed = worktree::remove(&web, "scratch", true).unwrap();
    assert_eq!(removed.deleted_branch.as_deref(), Some("braid/scratch"));
    assert!(!scratch.path.exists());
    assert_eq!(branches(&web), ["main"]);
}

#[test]
fn a_detached_head_with_its_own_commits_is_work_too() {
    let (_tmp, web) = workspace();
    let wt = worktree::create(&web, "detached", None).unwrap();
    git(&wt.path, &["checkout", "-q", "--detach"]);
    write(&wt.path, "a.ts", "a\n");
    commit(&wt.path, "on a detached head");
    let loss = worktree::loss(&web, "detached").unwrap();
    assert_eq!(loss.commits, 1);
}

#[test]
fn the_main_checkout_and_other_tools_worktrees_are_handled_with_care() {
    let (tmp, web) = workspace();
    let err = worktree::remove(&web, "web", false).unwrap_err();
    assert!(matches!(err, Error::MainCheckout(_)), "{err}");
    assert!(worktree::set_parked(&web, "web", true).is_err());

    // A worktree an agent made itself, on its own branch.
    let agent = tmp.path().canonicalize().unwrap().join("elsewhere/agent-x");
    git(
        &web,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent-x",
            agent.to_str().unwrap(),
        ],
    );
    let list = worktree::list(&web).unwrap();
    assert_eq!(list[1].name, "agent-x");
    assert_eq!(list[1].meta, None);
    let parked = worktree::set_parked(&web, "agent-x", true).unwrap();
    assert!(parked.parked());
    assert_eq!(parked.meta.as_ref().unwrap().branch, None);
    let removed = worktree::remove(&web, "agent-x", false).unwrap();
    assert_eq!(removed.deleted_branch, None);
    assert_eq!(removed.kept_branch.as_deref(), Some("agent-x"));
    assert_eq!(branches(&web), ["agent-x", "main"]);

    let err = worktree::remove(&web, "nope", false).unwrap_err();
    assert!(matches!(err, Error::NoSuchWorktree { .. }), "{err}");
}

#[test]
fn create_refuses_clashes_and_starts_where_asked() {
    let (_tmp, web) = workspace();
    let first = worktree::create(&web, "dup", None).unwrap();
    assert!(matches!(
        worktree::create(&web, "dup", None).unwrap_err(),
        Error::WorktreeExists(_)
    ));
    git(&web, &["branch", &format!("{BRANCH_PREFIX}taken")]);
    assert!(matches!(
        worktree::create(&web, "taken", None).unwrap_err(),
        Error::BranchExists(_)
    ));
    assert!(matches!(
        worktree::create(&web, "!!!", None).unwrap_err(),
        Error::BadWorktreeName(_)
    ));
    assert!(matches!(
        worktree::create(&web, "x", Some("no-such-branch")).unwrap_err(),
        Error::NoBase(_)
    ));
    assert!(matches!(
        worktree::create(&web, "x", Some("--orphan")).unwrap_err(),
        Error::NoBase(_)
    ));

    // From a feature branch, asked for from inside another worktree: it
    // still goes beside the main checkout.
    git(&web, &["branch", "feature"]);
    write(&first.path, "f.ts", "f\n");
    commit(&first.path, "on dup");
    let wt = worktree::create(&first.path, "from-feature", Some("feature")).unwrap();
    assert_eq!(
        wt.path.canonicalize().unwrap(),
        web.with_file_name("web.worktrees").join("from-feature")
    );
    assert_eq!(wt.meta.unwrap().base.as_deref(), Some("feature"));
    assert_eq!(worktree::main_root(&first.path).unwrap(), web);
}

#[test]
fn a_worktree_folder_deleted_by_hand_is_cleaned_up() {
    let (_tmp, web) = workspace();
    let wt = worktree::create(&web, "gone", None).unwrap();
    worktree::set_parked(&web, "gone", true).unwrap();
    std::fs::remove_dir_all(&wt.path).unwrap();
    let list = worktree::list(&web).unwrap();
    assert!(list[1].missing);
    // Its record is still found, so Braid knows the branch is its own.
    assert!(list[1].parked());
    let removed = worktree::remove(&web, "gone", false).unwrap();
    assert_eq!(removed.deleted_branch.as_deref(), Some("braid/gone"));
    assert_eq!(worktree::list(&web).unwrap().len(), 1);
    assert_eq!(branches(&web), ["main"]);
    assert!(!web.with_file_name("web.worktrees").exists());
}

#[test]
fn a_branch_that_exists_is_checked_out_and_stays_when_the_worktree_goes() {
    let (_tmp, web) = workspace();
    git(&web, &["branch", "feat/login"]);
    let wt = worktree::check_out(&web, None, "feat/login").unwrap();
    assert_eq!(wt.name, "feat-login");
    assert_eq!(wt.path, worktree::worktree_dir(&web, "feat-login"));
    assert_eq!(wt.branch.as_deref(), Some("feat/login"));
    assert_eq!(
        wt.meta.as_ref().and_then(|m| m.base.as_deref()),
        Some("main")
    );
    write(&wt.path, "login.ts", "x\n");
    commit(&wt.path, "login");
    let now = &worktree::list(&web).unwrap()[1];
    assert_eq!(
        worktree::status(now).unwrap().ahead_behind,
        Some((1, 0)),
        "of main"
    );

    // Not twice, and what's there names where.
    let err = worktree::check_out(&web, Some("again"), "feat/login").unwrap_err();
    assert!(
        matches!(&err, Error::BranchInUse { path, .. } if *path == wt.path),
        "{err}"
    );
    let err = worktree::check_out(&web, Some("again"), "main").unwrap_err();
    assert!(
        matches!(&err, Error::BranchInUse { path, .. } if *path == web),
        "{err}"
    );
    assert!(matches!(
        worktree::check_out(&web, None, "nope").unwrap_err(),
        Error::NoSuchBranch(_)
    ));
    assert!(matches!(
        worktree::check_out(&web, None, "--detach").unwrap_err(),
        Error::NoSuchBranch(_)
    ));
    assert!(!worktree::worktree_dir(&web, "again").exists());

    // Its commit is on a branch that stays, so nothing is lost.
    let removed = worktree::remove(&web, "feat-login", false).unwrap();
    assert_eq!(removed.deleted_branch, None);
    assert_eq!(removed.kept_branch.as_deref(), Some("feat/login"));
    assert_eq!(branches(&web), ["feat/login", "main"]);
}

#[test]
fn a_remote_branch_gets_a_worktree_on_a_local_branch_that_tracks_it() {
    let (tmp, web) = workspace();
    let origin = tmp.path().canonicalize().unwrap().join("origin.git");
    git(&web, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    git(&web, &["remote", "add", "origin", origin.to_str().unwrap()]);
    git(&web, &["push", "-q", "origin", "main:feat"]);
    let wt = worktree::check_out(&web, Some("Review feat"), "origin/feat").unwrap();
    assert_eq!(
        (wt.name.as_str(), wt.branch.as_deref()),
        ("review-feat", Some("feat"))
    );
    assert_eq!(
        git(&wt.path, &["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/feat"
    );
    write(&wt.path, "a.ts", "a\n");
    commit(&wt.path, "not pushed");
    // Braid made that branch: it goes too, but not with work only it has.
    assert!(matches!(
        worktree::remove(&web, "review-feat", false).unwrap_err(),
        Error::WouldLoseWork { loss, .. } if loss.commits == 1
    ));
    git(&wt.path, &["push", "-q", "origin", "feat"]);
    let removed = worktree::remove(&web, "review-feat", false).unwrap();
    assert_eq!(removed.deleted_branch.as_deref(), Some("feat"));

    // With a local branch of that name, that one is checked out, and kept.
    git(&web, &["branch", "--track", "feat", "origin/feat"]);
    let wt = worktree::check_out(&web, None, "origin/feat").unwrap();
    assert_eq!(wt.branch.as_deref(), Some("feat"));
    let removed = worktree::remove(&web, "feat", false).unwrap();
    assert_eq!(removed.kept_branch.as_deref(), Some("feat"));
}
