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

#[test]
fn added_lines_cover_root_commits_edits_and_renames() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "src/a b.ts", "one\ntwo\nthree\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let root = repo.resolve("HEAD").unwrap().unwrap();
    let added = repo.added_lines(None, &root).unwrap();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].path, "src/a b.ts");
    assert_eq!(added[0].lines.len(), 3);

    git(tmp.path(), &["mv", "src/a b.ts", "src/moved.ts"]);
    write(tmp.path(), "src/moved.ts", "one\nTWO\nthree\nfour\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "second"]);
    let added = repo.added_lines(Some(&root), "HEAD").unwrap();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].path, "src/moved.ts");
    assert_eq!(added[0].old_path.as_deref(), Some("src/a b.ts"));
    assert_eq!(
        added[0].lines,
        vec![(2, "TWO".to_string()), (4, "four".to_string())]
    );
}

#[test]
fn notes_round_trip_and_list() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "x\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let head = repo.resolve("HEAD").unwrap().unwrap();
    assert_eq!(repo.note("refs/notes/ai", &head).unwrap(), None);
    // No identity configured at all: Braid signs the notes commit itself.
    repo.set_note("refs/notes/ai", &head, "a.ts\n  s_1::t_2 1\n---\n{}\n")
        .unwrap();
    assert_eq!(
        repo.note("refs/notes/ai", &head).unwrap().as_deref(),
        Some("a.ts\n  s_1::t_2 1\n---\n{}\n")
    );
    repo.set_note("refs/notes/ai", &head, "replaced\n").unwrap();
    assert_eq!(
        repo.note("refs/notes/ai", &head).unwrap().as_deref(),
        Some("replaced\n")
    );
    assert_eq!(
        repo.noted_commits("refs/notes/ai").unwrap(),
        vec![head.clone()]
    );
    assert!(repo.noted_commits("refs/notes/braid").unwrap().is_empty());
    repo.remove_note("refs/notes/ai", &head).unwrap();
    repo.remove_note("refs/notes/ai", &head).unwrap();
    assert_eq!(repo.note("refs/notes/ai", &head).unwrap(), None);
}

fn git_out(dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn notes_of_reads_several_refs_at_once_even_with_fanout() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "x\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let head = repo.resolve("HEAD").unwrap().unwrap();
    let refs = ["refs/notes/ai", "refs/notes/braid", "refs/notes/none"];
    assert_eq!(repo.notes_of(&refs, &head).unwrap(), vec![None, None, None]);
    repo.set_note("refs/notes/braid", &head, "{\"braid\": 1}\n")
        .unwrap();
    // A notes tree with fanout, as git writes once it holds many notes:
    // the note sits at `ab/cdef…`.
    let blob = git_out(tmp.path(), &["hash-object", "-w", "--stdin"], "fanned\n");
    let sub = git_out(
        tmp.path(),
        &["mktree"],
        &format!("100644 blob {blob}\t{}\n", &head[2..]),
    );
    let root = git_out(
        tmp.path(),
        &["mktree"],
        &format!("040000 tree {sub}\t{}\n", &head[..2]),
    );
    let commit = git_out(tmp.path(), &["commit-tree", &root, "-m", "notes"], "");
    git(tmp.path(), &["update-ref", "refs/notes/ai", &commit]);
    assert_eq!(
        repo.note("refs/notes/ai", &head).unwrap().as_deref(),
        Some("fanned\n")
    );
    assert_eq!(
        repo.notes_of(&refs, &head).unwrap(),
        vec![
            Some("fanned\n".to_string()),
            Some("{\"braid\": 1}\n".to_string()),
            None
        ]
    );
    // Not a full SHA: no notes, and no git call that could misread it.
    assert_eq!(repo.notes_of(&refs[..1], "HEAD").unwrap(), vec![None]);
}

#[test]
fn added_lines_and_blame_read_a_path_git_quotes_with_a_tab_after_it() {
    let (tmp, repo) = new_repo();
    let name = "my \"q\" file.ts";
    write(tmp.path(), name, "one\ntwo\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "quoted"]);
    let head = repo.resolve("HEAD").unwrap().unwrap();
    let added = repo.added_lines(None, &head).unwrap();
    assert_eq!(added.len(), 1);
    assert_eq!(added[0].path, name);
    assert_eq!(added[0].lines, vec![(1, "one".into()), (2, "two".into())]);
    let blamed = repo.blame(Some("HEAD"), name).unwrap();
    assert_eq!(blamed.len(), 2);
    assert_eq!(blamed[0].orig_path, name);
}

#[test]
fn stashes_and_blobs_read_what_a_stash_put_aside() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "x\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    assert!(repo.stashes(10).unwrap().is_empty());
    write(tmp.path(), "a.ts", "x\nstashed\n");
    write(tmp.path(), "new.ts", "untracked\n");
    git(tmp.path(), &["stash", "-q", "-u"]);
    write(tmp.path(), "a.ts", "x\nsecond\n");
    git(tmp.path(), &["stash", "-q"]);
    let stashes = repo.stashes(10).unwrap();
    assert_eq!(stashes.len(), 2);
    let (newest, oldest) = (&stashes[0], &stashes[1]);
    let specs = vec![
        format!("{newest}:a.ts"),
        format!("{oldest}:a.ts"),
        format!("{oldest}^3:new.ts"),
        format!("{newest}^3:new.ts"),
        "HEAD:a.ts".to_string(),
        "HEAD:with\nnewline".to_string(),
        "HEAD:missing.ts".to_string(),
    ];
    assert_eq!(
        repo.blobs(&specs).unwrap(),
        vec![
            Some("x\nsecond\n".to_string()),
            Some("x\nstashed\n".to_string()),
            Some("untracked\n".to_string()),
            None,
            Some("x\n".to_string()),
            None,
            None,
        ]
    );
    assert_eq!(repo.stashes(1).unwrap(), vec![newest.clone()]);
}

#[test]
fn blame_sees_committed_and_working_tree_lines() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "one\ntwo\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let first = repo.resolve("HEAD").unwrap().unwrap();
    // A whitespace-only change doesn't take the line from its author.
    write(tmp.path(), "a.ts", "  one\ntwo\nthree\n");
    git(tmp.path(), &["commit", "-qam", "second"]);
    write(tmp.path(), "a.ts", "  one\nnew\ntwo\nthree\n");
    let lines = repo.blame(None, "a.ts").unwrap();
    let commits: Vec<&str> = lines.iter().map(|l| l.commit.as_str()).collect();
    assert_eq!(commits[0], first);
    assert_eq!(commits[1], braid_git::NOT_COMMITTED);
    assert_eq!(commits[2], first);
    assert_eq!(lines[1].text, "new");
    assert_eq!(lines[3].orig_line, 3);
    let at_head = repo.blame(Some("HEAD"), "a.ts").unwrap();
    assert_eq!(at_head.len(), 3);
}

#[test]
fn commit_meta_reflog_ancestry_and_dirs() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "x\n");
    git(tmp.path(), &["add", "-A"]);
    git_at(
        tmp.path(),
        &["commit", "-qm", "first\n\nbody"],
        Some("2026-11-01T10:00:00Z"),
    );
    write(tmp.path(), "a.ts", "y\n");
    git(tmp.path(), &["commit", "-qam", "second"]);
    let meta = repo.commit_meta("HEAD~1").unwrap();
    assert_eq!(meta.author, "Test <test@example.com>");
    assert_eq!(meta.author_time, 1_793_527_200);
    assert_eq!(meta.message, "first\n\nbody");
    assert!(meta.parents.is_empty());
    let head = repo.commit_meta("HEAD").unwrap();
    assert_eq!(head.parents, vec![meta.sha.clone()]);
    assert!(repo.is_ancestor(&meta.sha, &head.sha).unwrap());
    assert!(!repo.is_ancestor(&head.sha, &meta.sha).unwrap());
    assert_eq!(
        repo.rev_list(&["HEAD"], &[&meta.sha], 10).unwrap(),
        vec![head.sha.clone()]
    );
    let reflog = repo.reflog(2).unwrap();
    assert_eq!(reflog[0], (head.sha.clone(), "commit: second".to_string()));
    assert_eq!(reflog[1].1, "commit (initial): first");
    let git_dir = repo.git_dir().unwrap();
    assert!(git_dir.ends_with(".git"));
    assert_eq!(repo.common_dir().unwrap(), git_dir.canonicalize().unwrap());
    assert!(repo.hooks_dir().unwrap().ends_with(".git/hooks"));
    assert_eq!(repo.resolve("nope").unwrap(), None);
    assert!(repo.is_tracked("a.ts").unwrap());
    assert!(!repo.is_tracked("b.ts").unwrap());
}

#[test]
fn tree_paths_and_exists_at_see_only_committed_files() {
    let (tmp, repo) = new_repo();
    assert_eq!(repo.tree_paths("HEAD").unwrap(), None);
    assert!(!repo.exists_at("HEAD", "a.ts").unwrap());
    write(tmp.path(), "src/a b.ts", "one\n");
    write(tmp.path(), "café.md", "two\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    write(tmp.path(), "new.ts", "three\n");
    let paths = repo.tree_paths("HEAD").unwrap().unwrap();
    let mut sorted: Vec<&str> = paths.iter().map(String::as_str).collect();
    sorted.sort();
    assert_eq!(sorted, ["café.md", "src/a b.ts"]);
    assert!(repo.exists_at("HEAD", "src/a b.ts").unwrap());
    assert!(!repo.exists_at("HEAD", "new.ts").unwrap());
}

#[test]
fn worktrees_add_list_and_remove_with_their_branch() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "one\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let wt = tmp.path().join("wt dir");

    repo.add_worktree(&wt, "braid/fix-cart", "main").unwrap();
    let list = repo.worktrees().unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].branch.as_deref(), Some("main"));
    assert_eq!(
        list[1].path.canonicalize().unwrap(),
        wt.canonicalize().unwrap()
    );
    assert_eq!(list[1].branch.as_deref(), Some("braid/fix-cart"));
    assert_eq!(list[1].head, list[0].head);
    assert!(repo.branch_exists("braid/fix-cart").unwrap());
    // `--no-track`: the new branch never pushes to its base.
    let linked = Repo::open(&wt).unwrap();
    assert_eq!(linked.config("branch.braid/fix-cart.merge").unwrap(), None);

    // A branch that exists can't be added again.
    assert!(
        repo.add_worktree(&tmp.path().join("other"), "braid/fix-cart", "main")
            .is_err()
    );

    // Changes: git refuses without force.
    write(&wt, "a.ts", "two\n");
    write(&wt, "new file.ts", "x\n");
    assert_eq!(linked.changed_paths().unwrap(), ["a.ts", "new file.ts"]);
    assert!(repo.remove_worktree(&wt, false).is_err());
    repo.remove_worktree(&wt, true).unwrap();
    assert!(!wt.exists());
    assert_eq!(repo.worktrees().unwrap().len(), 1);
    repo.delete_branch("braid/fix-cart").unwrap();
    assert!(!repo.branch_exists("braid/fix-cart").unwrap());
}

#[test]
fn commits_only_on_a_branch_are_the_ones_a_removal_would_lose() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "one\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let wt = tmp.path().join("wt");
    repo.add_worktree(&wt, "braid/task", "main").unwrap();
    let own = Some("braid/task");
    assert_eq!(repo.commits_only_on(&["braid/task"], own).unwrap(), 0);
    assert_eq!(repo.ahead_behind("main", "braid/task").unwrap(), (0, 0));

    write(&wt, "b.ts", "b\n");
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-qm", "b"]);
    write(&wt, "c.ts", "c\n");
    git(&wt, &["add", "-A"]);
    git(&wt, &["commit", "-qm", "c"]);
    write(tmp.path(), "d.ts", "d\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "d"]);
    assert_eq!(repo.commits_only_on(&["braid/task"], own).unwrap(), 2);
    assert_eq!(repo.ahead_behind("main", "braid/task").unwrap(), (2, 1));
    // Without leaving its own branch out, nothing is unique.
    assert_eq!(repo.commits_only_on(&["braid/task"], None).unwrap(), 0);

    // Another branch holding one of them saves it; a remote saves the rest.
    git(tmp.path(), &["branch", "keep", "braid/task~1"]);
    assert_eq!(repo.commits_only_on(&["braid/task"], own).unwrap(), 1);
    git(
        tmp.path(),
        &["update-ref", "refs/remotes/origin/braid/task", "braid/task"],
    );
    assert_eq!(repo.commits_only_on(&["braid/task"], own).unwrap(), 0);
}

#[test]
fn a_worktree_folder_deleted_by_hand_is_prunable_then_pruned() {
    let (tmp, repo) = new_repo();
    write(tmp.path(), "a.ts", "one\n");
    git(tmp.path(), &["add", "-A"]);
    git(tmp.path(), &["commit", "-qm", "first"]);
    let wt = tmp.path().join("gone");
    repo.add_worktree(&wt, "braid/gone", "main").unwrap();
    std::fs::remove_dir_all(&wt).unwrap();
    let list = repo.worktrees().unwrap();
    assert!(list[1].prunable);
    repo.prune_worktrees().unwrap();
    assert_eq!(repo.worktrees().unwrap().len(), 1);
    // The branch stays until it is deleted on purpose.
    assert!(repo.branch_exists("braid/gone").unwrap());
}
