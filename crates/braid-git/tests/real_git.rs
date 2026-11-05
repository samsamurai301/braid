//! End-to-end tests against real git, as CLAUDE.md requires for anything
//! touching git history.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use braid_git::{LineChange, Repo};

/// Runs git in `dir` with a clean, fixed identity and no user config.
fn git(dir: &Path, args: &[&str]) {
    git_at(dir, args, None);
}

/// Like `git`, with the author and committer date set to `date`.
fn git_at(dir: &Path, args: &[&str], date: Option<&str>) {
    let mut cmd = Command::new("git");
    if let Some(date) = date {
        cmd.env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
    }
    let out = cmd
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
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn lines(n: usize, tag: &str) -> String {
    (0..n).map(|i| format!("{tag} line {i}\n")).collect()
}

fn new_repo() -> (tempfile::TempDir, Repo) {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q"]);
    let repo = Repo::open(tmp.path()).unwrap();
    (tmp, repo)
}

#[test]
fn empty_repo_has_no_head_but_lists_untracked_files() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "x\n");
    let head = repo.head().unwrap();
    assert_eq!(head.branch.as_deref(), Some("main"));
    assert_eq!(head.sha, None);
    let files = repo.list_files().unwrap();
    assert_eq!(files.len(), 1);
    assert!(!files[0].tracked);
    assert!(repo.changes_since("24 hours ago").unwrap().is_empty());
    assert!(repo.log_path("a.ts", 5).unwrap().is_empty());
}

#[test]
fn lists_tracked_and_untracked_but_not_ignored_files() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), ".gitignore", "dist/\n*.log\n");
    write(tmp.path(), "src/app.ts", "a\n");
    write(tmp.path(), "src/with space.ts", "b\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    write(tmp.path(), "src/new.ts", "c\n");
    write(tmp.path(), "dist/out.js", "d\n");
    write(tmp.path(), "debug.log", "e\n");

    let files = repo.list_files().unwrap();
    let got: Vec<(&str, bool)> = files.iter().map(|f| (f.path.as_str(), f.tracked)).collect();
    assert_eq!(
        got,
        vec![
            (".gitignore", true),
            ("src/app.ts", true),
            ("src/new.ts", false),
            ("src/with space.ts", true),
        ]
    );

    let ignored = repo
        .ignored(&["dist/out.js".into(), "src/app.ts".into(), "x.log".into()])
        .unwrap();
    assert!(ignored.contains("dist/out.js") && ignored.contains("x.log"));
    assert!(!ignored.contains("src/app.ts"));
    assert!(repo.ignored(&["src/app.ts".into()]).unwrap().is_empty());
}

#[test]
fn changes_sum_recent_commits_and_uncommitted_edits() {
    let (tmp, repo) = new_repo();
    let three_days_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3 * 24 * 3600;
    let old_date = format!("@{three_days_ago} +0000");

    // An old commit, outside the 24-hour window.
    write(tmp.path(), "a.ts", &lines(10, "a"));
    write(tmp.path(), "b.ts", &lines(3, "b"));
    git(tmp.path(), &["add", "-A"]);
    git_at(tmp.path(), &["commit", "-qm", "first"], Some(&old_date));
    // A recent commit, inside it.
    write(tmp.path(), "a.ts", &(lines(10, "a") + &lines(2, "more")));
    git(tmp.path(), &["commit", "-qam", "second"]);
    // Uncommitted: one more line in a, binary file staged.
    write(tmp.path(), "a.ts", &(lines(10, "a") + &lines(3, "more")));
    std::fs::write(tmp.path().join("img.bin"), [0u8, 1, 2, 0]).unwrap();
    git(tmp.path(), &["add", "img.bin"]);

    let changes = repo.changes_since("24 hours ago").unwrap();
    assert_eq!(
        changes.get("a.ts"),
        Some(&LineChange {
            added: 2 + 1,
            removed: 0,
            binary: false
        })
    );
    assert_eq!(changes.get("b.ts"), None);
    assert!(changes.get("img.bin").unwrap().binary);
}

#[test]
fn detects_renames_between_commits_and_reads_old_content() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "src/cart.ts", &lines(20, "cart"));
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let first = repo.head().unwrap().sha.unwrap();

    std::fs::create_dir_all(tmp.path().join("src/cart")).unwrap();
    git(tmp.path(), &["mv", "src/cart.ts", "src/cart/useCart.ts"]);
    write(
        tmp.path(),
        "src/cart/useCart.ts",
        &(lines(20, "cart") + "export {}\n"),
    );
    git(tmp.path(), &["commit", "-qam", "move cart"]);

    let renames = repo.renames(&first, "HEAD").unwrap();
    assert_eq!(renames.len(), 1);
    assert_eq!(renames[0].from, "src/cart.ts");
    assert_eq!(renames[0].to, "src/cart/useCart.ts");
    assert!(renames[0].similarity >= 50);

    let old = repo.show_file(&first, "src/cart.ts").unwrap().unwrap();
    assert_eq!(String::from_utf8(old).unwrap(), lines(20, "cart"));
    assert_eq!(repo.show_file("HEAD", "src/cart.ts").unwrap(), None);

    let log = repo.log_path("src/cart/useCart.ts", 5).unwrap();
    assert_eq!(log.len(), 1);
    assert_eq!(log[0].subject, "move cart");
    assert_eq!(log[0].author, "Test");
}

#[test]
fn default_branch_falls_back_to_main_and_detached_head_has_no_branch() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a", "1\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    git(tmp.path(), &["switch", "-q", "-c", "feature"]);
    assert_eq!(repo.default_branch().unwrap().as_deref(), Some("main"));
    git(tmp.path(), &["switch", "-q", "--detach"]);
    let head = repo.head().unwrap();
    assert_eq!(head.branch, None);
    assert!(head.sha.is_some());
}

#[test]
fn opening_a_plain_folder_says_it_is_not_a_repo() {
    let tmp = tempfile::tempdir().unwrap();
    let err = Repo::open(tmp.path()).unwrap_err();
    assert!(err.to_string().ends_with("is not a git repo"));
}
