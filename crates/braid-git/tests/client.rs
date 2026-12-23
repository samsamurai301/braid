//! The git client (ADR-013) end to end against real git: every read and
//! write the Repository view uses, in throwaway repos, with odd paths,
//! conflicts, rewrites and a local bare remote.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use braid_git::diff::{DiffOpts, DiffSpec, Whitespace};
use braid_git::log::LogQuery;
use braid_git::ops::{
    CommitOpts, FastForward, LinesAction, LinesFrom, LinesRequest, OpAction, ResetMode, StashOpts,
    Take,
};
use braid_git::predict::Ask;
use braid_git::rebase::{RebaseOpts, Step, StepAction};
use braid_git::remote::{Force, PushOpts};
use braid_git::run::Live;
use braid_git::{Error, Repo};

/// Runs git with a fixed identity and no user config.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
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

/// Settings that keep Braid's own git calls (which see the user's global
/// config) predictable: local config wins over global.
fn pin_config(dir: &Path) {
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("merge.conflictStyle", "merge"),
        ("core.hooksPath", ".git/hooks"),
        ("pull.rebase", "false"),
        ("rebase.autoSquash", "false"),
        ("rebase.updateRefs", "false"),
        ("advice.detachedHead", "false"),
        ("core.autocrlf", "false"),
    ] {
        git(dir, &["config", k, v]);
    }
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn read(dir: &Path, rel: &str) -> String {
    std::fs::read_to_string(dir.join(rel)).unwrap()
}

fn commit_all(dir: &Path, msg: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", msg]);
    git(dir, &["rev-parse", "HEAD"])
}

fn new_repo() -> (tempfile::TempDir, Repo) {
    let tmp = tempfile::tempdir().unwrap();
    git(tmp.path(), &["init", "-q", "-b", "main"]);
    pin_config(tmp.path());
    let repo = Repo::open(tmp.path()).unwrap();
    (tmp, repo)
}

fn quiet() -> Live<'static> {
    Live::quiet()
}

fn index_text(dir: &Path, path: &str) -> String {
    git(dir, &["show", &format!(":{path}")])
}

/// `git diff` takes the index lock to note which files are the same after
/// all, and a person or an agent who commits just then is told that
/// `index.lock` exists.
#[test]
fn reading_leaves_the_index_alone() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for f in ["same.txt", "spaced.txt", "changed.txt"] {
        write(d, f, "one\ntwo\n");
    }
    let head = commit_all(d, "start");
    write(d, "spaced.txt", "one\n  two\n");
    write(d, "changed.txt", "one\n2\n");
    write(d, "new.txt", "new\n");
    // Saved again as it was: git has to read it to know.
    let long_ago = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
    std::fs::File::options()
        .write(true)
        .open(d.join("same.txt"))
        .unwrap()
        .set_modified(long_ago)
        .unwrap();
    let index = || std::fs::read(d.join(".git/index")).unwrap();
    let before = index();
    let alone = |what: &str| assert!(index() == before, "{what} wrote the index");

    let base = DiffSpec::Tree { base: head.clone() };
    let files = |spec: &DiffSpec, whitespace, path: Option<&str>| {
        let opts = DiffOpts {
            whitespace,
            paths: path.map(str::to_string).into_iter().collect(),
            ..DiffOpts::default()
        };
        let files = repo.diff(spec, &opts).unwrap();
        // Some versions of git list a file with nothing to show, some don't.
        let of = files.into_iter().map(|f| (f.path, f.hunks.len()));
        of.filter(|(p, n)| p != "spaced.txt" || *n > 0)
            .collect::<Vec<_>>()
    };
    let named = |of: &[(&str, usize)]| -> Vec<(String, usize)> {
        of.iter().map(|(p, n)| (p.to_string(), *n)).collect()
    };
    // The file that is the same is never listed.
    let (all, cut) = (Whitespace::None, Whitespace::All);
    let real = [("changed.txt", 1), ("spaced.txt", 1)];
    assert_eq!(files(&DiffSpec::Work, all, None), named(&real));
    alone("the diff");
    let shown = [("changed.txt", 1)];
    assert_eq!(files(&DiffSpec::Work, cut, None), named(&shown));
    assert_eq!(files(&DiffSpec::Work, all, Some("same.txt")), []);
    let shown = [("changed.txt", 1), ("new.txt", 1)];
    assert_eq!(files(&base, cut, None), named(&shown));
    alone("the diff of some files");

    let counts = repo.changes_since("2.days").unwrap();
    assert!(counts.contains_key("changed.txt"));
    alone("the Changes lens");
    assert_eq!(repo.footprint(&head).unwrap().files.len(), 3);
    alone("the overlap check");
    assert_eq!(repo.changed_lines(&DiffSpec::Work).unwrap().len(), 3);
    repo.patch(&DiffSpec::Work, &[]).unwrap();
    alone("a patch");
    repo.status().unwrap();
    repo.blame(None, "changed.txt").unwrap();
    alone("status or blame");

    // As it is in a terminal, for contrast.
    git(d, &["diff", "--stat"]);
    assert!(index() != before);
}

#[test]
fn status_reads_every_kind_of_change() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a b.txt", "one\n");
    write(d, "gone.txt", "bye\n");
    write(d, "old.txt", "moving\n");
    commit_all(d, "start");
    write(d, "a b.txt", "one\ntwo\n");
    std::fs::remove_file(d.join("gone.txt")).unwrap();
    git(d, &["mv", "old.txt", "new.txt"]);
    write(d, "fresh \"q\".txt", "new\n");
    let s = repo.status().unwrap();
    assert_eq!(s.branch.as_deref(), Some("main"));
    let find = |p: &str| s.files.iter().find(|f| f.path == p).unwrap();
    assert_eq!((find("a b.txt").index, find("a b.txt").work), ('.', 'M'));
    assert_eq!(find("gone.txt").work, 'D');
    assert_eq!(find("new.txt").index, 'R');
    assert_eq!(find("new.txt").orig.as_deref(), Some("old.txt"));
    assert!(find("fresh \"q\".txt").untracked());
    assert!(repo.op_state().unwrap().is_none());
}

#[test]
fn log_lists_all_branches_with_labels_and_searches() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "f.txt", "1\n");
    let root = commit_all(d, "Root commit");
    git(d, &["checkout", "-q", "-b", "feat"]);
    write(d, "g.txt", "needle in here\n");
    commit_all(d, "Add the feature");
    git(d, &["checkout", "-q", "main"]);
    write(d, "f.txt", "2\n");
    commit_all(d, "Change f on main");
    git(d, &["tag", "v1"]);
    git(d, &["merge", "-q", "--no-ff", "-m", "Merge feat", "feat"]);

    let (all, more) = repo
        .log(&LogQuery {
            limit: 50,
            ..LogQuery::default()
        })
        .unwrap();
    assert!(!more);
    assert_eq!(all.len(), 4);
    assert_eq!(all[0].subject, "Merge feat");
    assert_eq!(all[0].parents.len(), 2);
    assert!(
        all[0]
            .refs
            .iter()
            .any(|r| r.kind == "branch" && r.name == "main" && r.current)
    );
    assert!(
        all.iter()
            .any(|c| c.refs.iter().any(|r| r.kind == "tag" && r.name == "v1"))
    );
    assert_eq!(all.last().unwrap().sha, root);

    let (rows, width) =
        braid_git::lanes::layout(all.iter().map(|c| (c.sha.as_str(), c.parents.as_slice())));
    assert_eq!(rows.len(), 4);
    assert_eq!(width, 2);

    let q = |f: fn(&mut LogQuery)| {
        let mut q = LogQuery {
            limit: 50,
            ..LogQuery::default()
        };
        f(&mut q);
        repo.log(&q).unwrap().0
    };
    assert_eq!(q(|q| q.grep = Some("FEATURE".into())).len(), 1);
    assert_eq!(
        q(|q| q.content = Some("needle".into()))[0].subject,
        "Add the feature"
    );
    assert_eq!(q(|q| q.path = Some("g.txt".into())).len(), 1);
    assert_eq!(
        q(|q| q.first_parent = true).len(),
        4,
        "the feature tip is a start too"
    );
    assert_eq!(
        q(|q| {
            q.first_parent = true;
            q.refs = Some(Vec::new());
        })
        .len(),
        3
    );
    assert_eq!(q(|q| q.refs = Some(vec!["feat".into()])).len(), 2);
    let (limited, more) = repo
        .log(&LogQuery {
            limit: 2,
            ..LogQuery::default()
        })
        .unwrap();
    assert_eq!(limited.len(), 2);
    assert!(more);
    assert!(matches!(
        repo.log(&LogQuery {
            limit: 5,
            refs: Some(vec!["--all".into()]),
            ..LogQuery::default()
        }),
        Err(Error::Invalid(_))
    ));
}

#[test]
fn file_history_follows_renames_and_reflog_names_actions() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "old name.txt", "a\n");
    commit_all(d, "first");
    write(d, "old name.txt", "a\nb\n");
    commit_all(d, "second");
    git(d, &["mv", "old name.txt", "new.txt"]);
    commit_all(d, "rename");
    let h = repo.file_history("new.txt", 10).unwrap();
    assert_eq!(h.len(), 3);
    assert_eq!(h[0].path, "new.txt");
    assert_eq!(h[2].path, "old name.txt");
    let r = repo.reflog_entries("HEAD", 10).unwrap();
    assert_eq!(r[0].action, "commit");
    assert_eq!(r[0].message, "rename");
    assert_eq!(r[0].old.as_deref(), Some(r[1].sha.as_str()));
}

#[test]
fn refs_report_branches_tags_stashes_and_remotes() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "f.txt", "1\n");
    commit_all(d, "one");
    git(d, &["branch", "side"]);
    git(d, &["tag", "light"]);
    git(d, &["tag", "-a", "v2", "-m", "Release two"]);
    write(d, "f.txt", "dirty\n");
    git(d, &["stash", "push", "-q", "-m", "wip"]);
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "-q", "--bare", "-b", "main"]);
    git(
        d,
        &["remote", "add", "origin", remote.path().to_str().unwrap()],
    );
    git(d, &["push", "-q", "-u", "origin", "main"]);
    write(d, "f.txt", "2\n");
    commit_all(d, "two");

    let b = repo.branches().unwrap();
    let main = b.iter().find(|b| b.name == "main").unwrap();
    assert!(main.current);
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert_eq!((main.ahead, main.behind), (1, 0));
    assert!(main.worktree.is_none());
    let t = repo.tags().unwrap();
    let v2 = t.iter().find(|t| t.name == "v2").unwrap();
    assert!(v2.annotated);
    assert_eq!(v2.message.as_deref(), Some("Release two"));
    let light = t.iter().find(|t| t.name == "light").unwrap();
    assert_eq!(light.sha, v2.sha, "annotated tags peel to their commit");
    let s = repo.stash_list().unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].index, 0);
    assert!(s[0].message.contains("wip"));
    let r = repo.remotes().unwrap();
    assert_eq!(r[0].name, "origin");
    assert_eq!(r[0].branches[0].full, "origin/main");
}

#[test]
fn diffs_cover_work_index_commits_ranges_stashes_and_new_files() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n2\n3\n");
    let first = commit_all(d, "one");
    write(d, "a.txt", "1\nTWO\n3\n");
    let second = commit_all(d, "two");
    write(d, "a.txt", "1\nTWO\n3\n4\n");
    git(d, &["add", "a.txt"]);
    write(d, "a.txt", "0\n1\nTWO\n3\n4\n");
    write(d, "new file.txt", "hello\n");
    let bin: Vec<u8> = vec![0, 1, 2, 3];
    std::fs::write(d.join("blob.bin"), bin).unwrap();

    let work = repo.diff(&DiffSpec::Work, &DiffOpts::default()).unwrap();
    assert_eq!(work.len(), 1, "untracked files only when named");
    assert_eq!(work[0].hunks[0].lines[0].t, "0");
    let named = repo
        .diff(
            &DiffSpec::Work,
            &DiffOpts {
                paths: vec!["new file.txt".into()],
                ..DiffOpts::default()
            },
        )
        .unwrap();
    assert_eq!(named[0].status, 'A');
    assert_eq!(named[0].hunks[0].lines[0].k, '+');
    let binary = repo
        .diff(
            &DiffSpec::Work,
            &DiffOpts {
                paths: vec!["blob.bin".into()],
                ..DiffOpts::default()
            },
        )
        .unwrap();
    assert!(binary[0].binary);

    let index = repo.diff(&DiffSpec::Index, &DiffOpts::default()).unwrap();
    assert!(
        index[0].hunks[0]
            .lines
            .iter()
            .any(|l| l.k == '+' && l.t == "4")
    );
    let c = repo
        .diff(
            &DiffSpec::Commit {
                sha: second.clone(),
                parent: 1,
            },
            &DiffOpts::default(),
        )
        .unwrap();
    assert!(c[0].hunks[0].lines.iter().any(|l| l.k == '-' && l.t == "2"));
    let root = repo
        .diff(
            &DiffSpec::Commit {
                sha: first.clone(),
                parent: 1,
            },
            &DiffOpts::default(),
        )
        .unwrap();
    assert_eq!(root[0].status, 'A');
    let range = repo
        .diff(
            &DiffSpec::Range {
                base: first,
                sha: second,
            },
            &DiffOpts::default(),
        )
        .unwrap();
    assert_eq!(range.len(), 1);
    let ws = repo
        .diff(
            &DiffSpec::Index,
            &DiffOpts {
                whitespace: Whitespace::All,
                context: 0,
                ..DiffOpts::default()
            },
        )
        .unwrap();
    assert_eq!(ws[0].hunks[0].lines.len(), 1);

    git(d, &["stash", "push", "-q", "-u", "-m", "saved"]);
    let st = repo
        .diff(&DiffSpec::Stash { index: 0 }, &DiffOpts::default())
        .unwrap();
    let paths: Vec<&str> = st.iter().map(|f| f.path.as_str()).collect();
    assert!(paths.contains(&"a.txt"));
    assert!(
        paths.contains(&"new file.txt"),
        "untracked files saved in the stash show too"
    );
    assert!(
        repo.diff(
            &DiffSpec::Commit {
                sha: "--output=x".into(),
                parent: 1
            },
            &DiffOpts::default()
        )
        .is_err()
    );
}

/// A selection staged through Braid matches what the person meant, line by
/// line, as `git add -p` would have it.
#[test]
fn staging_unstaging_and_discarding_single_lines() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "f.txt", "a\nb\nc\nd\ne\n");
    commit_all(d, "start");
    write(d, "f.txt", "a\nB\nc\nd\ne\nf\n");
    let diff = |spec: DiffSpec| {
        repo.diff(
            &spec,
            &DiffOpts {
                paths: vec!["f.txt".into()],
                ..DiffOpts::default()
            },
        )
        .unwrap()
        .remove(0)
    };
    // Stage only the added `f`.
    let w = diff(DiffSpec::Work);
    let f_line = w.hunks[0]
        .lines
        .iter()
        .position(|l| l.k == '+' && l.t == "f")
        .unwrap();
    repo.apply_lines(
        &LinesRequest {
            path: "f.txt",
            from: LinesFrom::Work,
            action: LinesAction::Stage,
            key: &w.key,
            chosen: &[(0, f_line)],
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(index_text(d, "f.txt"), "a\nb\nc\nd\ne\nf");
    assert_eq!(
        read(d, "f.txt"),
        "a\nB\nc\nd\ne\nf\n",
        "the working tree is untouched"
    );

    // A stale key is refused.
    let err = repo.apply_lines(
        &LinesRequest {
            path: "f.txt",
            from: LinesFrom::Work,
            action: LinesAction::Stage,
            key: &w.key,
            chosen: &[(0, 1)],
            context: 3,
        },
        quiet(),
    );
    assert!(matches!(err, Err(Error::Stale)));

    // Stage `-b +B` too, then unstage just `+f` again.
    let w = diff(DiffSpec::Work);
    let picks: Vec<(usize, usize)> = w.hunks[0]
        .lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.k != ' ')
        .map(|(i, _)| (0, i))
        .collect();
    repo.apply_lines(
        &LinesRequest {
            path: "f.txt",
            from: LinesFrom::Work,
            action: LinesAction::Stage,
            key: &w.key,
            chosen: &picks,
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(index_text(d, "f.txt"), "a\nB\nc\nd\ne\nf");
    let i = diff(DiffSpec::Index);
    let f_line = i
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter())
        .position(|l| l.t == "f")
        .unwrap();
    let hunk = i.hunks.len() - 1;
    let line = if i.hunks.len() == 1 {
        f_line
    } else {
        i.hunks[hunk].lines.iter().position(|l| l.t == "f").unwrap()
    };
    repo.apply_lines(
        &LinesRequest {
            path: "f.txt",
            from: LinesFrom::Index,
            action: LinesAction::Unstage,
            key: &i.key,
            chosen: &[(hunk, line)],
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(index_text(d, "f.txt"), "a\nB\nc\nd\ne");

    // Discard the unstaged `+f` from the working tree.
    let w = diff(DiffSpec::Work);
    let f_line = w.hunks[0].lines.iter().position(|l| l.t == "f").unwrap();
    let saved = repo.save_blobs(&["f.txt".into()]).unwrap();
    repo.apply_lines(
        &LinesRequest {
            path: "f.txt",
            from: LinesFrom::Work,
            action: LinesAction::Discard,
            key: &w.key,
            chosen: &[(0, f_line)],
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(read(d, "f.txt"), "a\nB\nc\nd\ne\n");
    // The saved blob still has it, for undo.
    assert_eq!(
        git(d, &["cat-file", "blob", &saved[0].1]),
        "a\nB\nc\nd\ne\nf"
    );
}

#[test]
fn part_of_a_new_file_can_be_staged() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "keep.txt", "x\n");
    commit_all(d, "start");
    write(d, "new one.txt", "first\nsecond\nthird\n");
    let w = repo
        .diff(
            &DiffSpec::Work,
            &DiffOpts {
                paths: vec!["new one.txt".into()],
                ..DiffOpts::default()
            },
        )
        .unwrap()
        .remove(0);
    repo.apply_lines(
        &LinesRequest {
            path: "new one.txt",
            from: LinesFrom::Work,
            action: LinesAction::Stage,
            key: &w.key,
            chosen: &[(0, 0), (0, 2)],
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(index_text(d, "new one.txt"), "first\nthird");
}

#[test]
fn whole_file_staging_discarding_and_ignoring() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "start");
    write(d, "a.txt", "2\n");
    write(d, "new.txt", "n\n");
    repo.stage(&["a.txt".into(), "new.txt".into()], false, quiet())
        .unwrap();
    let s = repo.status().unwrap();
    assert!(s.files.iter().all(|f| f.staged()));
    repo.unstage(&["new.txt".into()], false, quiet()).unwrap();
    assert!(
        repo.status()
            .unwrap()
            .files
            .iter()
            .any(|f| f.path == "new.txt" && f.untracked())
    );
    repo.unstage(&[], true, quiet()).unwrap();
    repo.discard(&["a.txt".into(), "new.txt".into()], quiet())
        .unwrap();
    assert_eq!(read(d, "a.txt"), "1\n");
    assert!(!d.join("new.txt").exists());
    assert!(repo.status().unwrap().files.is_empty());

    write(d, "build/out.js", "x");
    repo.ignore("build/", false).unwrap();
    repo.ignore("build/", false).unwrap();
    assert_eq!(read(d, ".gitignore"), "build/\n");
    assert!(
        repo.status()
            .unwrap()
            .files
            .iter()
            .all(|f| f.path != "build/out.js")
    );
}

#[test]
fn commits_amend_and_sign_off() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    assert!(matches!(
        repo.commit(&CommitOpts::default(), quiet()),
        Err(Error::Invalid(_))
    ));
    write(d, "a.txt", "1\n");
    repo.stage(&[], true, quiet()).unwrap();
    let out = repo
        .commit(
            &CommitOpts {
                message: "First\n\n#42 keeps its hash line".into(),
                signoff: true,
                ..CommitOpts::default()
            },
            quiet(),
        )
        .unwrap();
    let sha = out.sha.unwrap();
    let body = git(d, &["log", "-1", "--format=%B", &sha]);
    assert!(body.contains("#42 keeps its hash line"));
    assert!(body.contains("Signed-off-by: Test <test@example.com>"));
    write(d, "b.txt", "2\n");
    repo.stage(&["b.txt".into()], false, quiet()).unwrap();
    let amended = repo
        .commit(
            &CommitOpts {
                amend: true,
                ..CommitOpts::default()
            },
            quiet(),
        )
        .unwrap();
    assert_ne!(amended.sha.as_deref(), Some(sha.as_str()));
    assert_eq!(git(d, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(git(d, &["log", "-1", "--format=%s"]), "First");
}

#[test]
fn branches_checkout_rename_delete_and_fast_forward() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    let one = commit_all(d, "one");
    repo.branch_create("feat/x", "HEAD", false, quiet())
        .unwrap();
    assert!(
        repo.branch_create("feat/x", "HEAD", false, quiet())
            .is_err()
    );
    assert!(repo.branch_create("-D", "HEAD", false, quiet()).is_err());
    assert!(
        repo.branch_create("bad name", "HEAD", false, quiet())
            .is_err()
    );
    repo.checkout("feat/x", None, false, quiet()).unwrap();
    assert_eq!(repo.head().unwrap().branch.as_deref(), Some("feat/x"));
    write(d, "a.txt", "2\n");
    let two = commit_all(d, "two");
    repo.checkout(&one, None, false, quiet()).unwrap();
    assert_eq!(
        repo.head().unwrap().branch,
        None,
        "a SHA checks out detached"
    );
    repo.checkout("main", None, false, quiet()).unwrap();
    // main is behind feat/x: fast-forward it in place, then another branch
    // without checking it out.
    repo.branch_create("lagging", &one, false, quiet()).unwrap();
    repo.branch_fast_forward("lagging", Some("feat/x"), quiet())
        .unwrap();
    assert_eq!(git(d, &["rev-parse", "lagging"]), two);
    repo.branch_fast_forward("main", Some("feat/x"), quiet())
        .unwrap();
    assert_eq!(git(d, &["rev-parse", "HEAD"]), two);
    repo.branch_rename("lagging", "renamed", quiet()).unwrap();
    assert!(repo.local_branch_exists("renamed").unwrap());
    repo.branch_delete(&["renamed".into(), "feat/x".into()], false, quiet())
        .unwrap();
    assert!(!repo.local_branch_exists("feat/x").unwrap());
    // A branch with unmerged work needs force.
    repo.branch_create("wip", "HEAD", true, quiet()).unwrap();
    write(d, "w.txt", "w\n");
    commit_all(d, "wip work");
    repo.checkout("main", None, false, quiet()).unwrap();
    assert!(repo.branch_delete(&["wip".into()], false, quiet()).is_err());
    repo.branch_delete(&["wip".into()], true, quiet()).unwrap();
    // Diverged branches don't fast-forward.
    repo.branch_create("other", &one, true, quiet()).unwrap();
    write(d, "o.txt", "o\n");
    commit_all(d, "other work");
    assert!(
        repo.branch_fast_forward("other", Some("main"), quiet())
            .is_err()
    );
}

#[test]
fn tags_are_made_and_removed() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "one");
    repo.tag_create("v1.0", "HEAD", None, false, quiet())
        .unwrap();
    repo.tag_create("v2.0", "HEAD", Some("Second release"), false, quiet())
        .unwrap();
    let tags = repo.tags().unwrap();
    assert_eq!(tags[0].name, "v2.0", "newest version first");
    assert!(tags[0].annotated && !tags[1].annotated);
    assert!(
        repo.tag_create("bad..name", "HEAD", None, false, quiet())
            .is_err()
    );
    repo.tag_delete(&["v1.0".into(), "v2.0".into()], quiet())
        .unwrap();
    assert!(repo.tags().unwrap().is_empty());
    let newest_first = [
        "v1.10.0",
        "v1.9.0",
        "v1.0.1",
        "v1.0.0",
        "v1.0.0-rc.10",
        "v1.0.0-rc.2",
        "v1.0.0-beta.1",
        "v1.0.0-alpha",
        "v0.9.0",
        "v0.9.0rc1",
        "v0.9.0beta2",
    ];
    for name in newest_first.iter().rev() {
        repo.tag_create(name, "HEAD", None, false, quiet()).unwrap();
    }
    let names: Vec<String> = repo.tags().unwrap().into_iter().map(|t| t.name).collect();
    assert_eq!(
        names, newest_first,
        "a pre-release is older than its release"
    );
}

/// Two branches that change the same line.
fn conflicted(d: &Path) {
    write(d, "c.txt", "base\n");
    commit_all(d, "base");
    git(d, &["checkout", "-q", "-b", "theirs"]);
    write(d, "c.txt", "theirs\n");
    commit_all(d, "their change");
    git(d, &["checkout", "-q", "main"]);
    write(d, "c.txt", "ours\n");
    commit_all(d, "our change");
}

#[test]
fn a_conflicted_merge_is_resolved_and_continued() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    conflicted(d);
    let out = repo
        .merge(
            "theirs",
            FastForward::Auto,
            false,
            false,
            Some("Merge theirs\n\nWith a body."),
            quiet(),
        )
        .unwrap();
    assert!(!out.ok);
    assert_eq!(out.conflicts, vec!["c.txt"]);
    assert!(
        read(d, ".git/MERGE_MSG").starts_with("Merge theirs\n\nWith a body."),
        "a merge keeps the message it was given"
    );
    let op = repo.op_state().unwrap().unwrap();
    assert_eq!(op.kind, "merge");
    assert_eq!(op.label.as_deref(), Some("theirs"));
    let sides = repo.conflict("c.txt").unwrap();
    assert_eq!(sides.base.as_deref(), Some("base\n"));
    assert_eq!(sides.ours.as_deref(), Some("ours\n"));
    assert_eq!(sides.theirs.as_deref(), Some("theirs\n"));
    assert!(sides.merged.unwrap().contains("<<<<<<<"));
    repo.resolve_conflict("c.txt", None, Some("both\n"), false, quiet())
        .unwrap();
    let done = repo.op_control(OpAction::Continue, None, quiet()).unwrap();
    assert!(done.ok);
    assert!(repo.op_state().unwrap().is_none());
    assert_eq!(git(d, &["rev-list", "--count", "--merges", "HEAD"]), "1");
    assert_eq!(read(d, "c.txt"), "both\n");
}

#[test]
fn a_conflicted_cherry_pick_takes_a_side_or_aborts() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    conflicted(d);
    let theirs = git(d, &["rev-parse", "theirs"]);
    let out = repo
        .cherry_pick(std::slice::from_ref(&theirs), true, None, false, quiet())
        .unwrap();
    assert!(!out.ok);
    assert_eq!(repo.op_state().unwrap().unwrap().kind, "cherry-pick");
    repo.resolve_conflict("c.txt", Some(Take::Theirs), None, false, quiet())
        .unwrap();
    let done = repo.op_control(OpAction::Continue, None, quiet()).unwrap();
    assert!(done.ok);
    assert_eq!(read(d, "c.txt"), "theirs\n");
    assert!(git(d, &["log", "-1", "--format=%B"]).contains("cherry picked from commit"));
    // And an abort puts everything back.
    let before = git(d, &["rev-parse", "HEAD"]);
    write(d, "c.txt", "again\n");
    commit_all(d, "again");
    let base = git(d, &["rev-parse", "HEAD"]);
    let out = repo.revert(&[before], None, false, quiet()).unwrap();
    assert!(!out.ok);
    repo.op_control(OpAction::Abort, None, quiet()).unwrap();
    assert!(repo.op_state().unwrap().is_none());
    assert_eq!(git(d, &["rev-parse", "HEAD"]), base);
}

#[test]
fn cherry_picks_apply_oldest_first_and_reverts_newest_first() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "f.txt", "1\n");
    commit_all(d, "base");
    git(d, &["checkout", "-q", "-b", "src"]);
    write(d, "f.txt", "1\n2\n");
    let a = commit_all(d, "add 2");
    write(d, "f.txt", "1\n2\n3\n");
    let b = commit_all(d, "add 3");
    git(d, &["checkout", "-q", "main"]);
    // Given newest first, they still apply in order.
    let out = repo
        .cherry_pick(&[b.clone(), a.clone()], false, None, false, quiet())
        .unwrap();
    assert!(out.ok);
    assert_eq!(read(d, "f.txt"), "1\n2\n3\n");
    let picked: Vec<String> = git(d, &["rev-list", "-n2", "HEAD"])
        .lines()
        .map(str::to_string)
        .collect();
    let out = repo
        .revert(
            &[picked[1].clone(), picked[0].clone()],
            None,
            false,
            quiet(),
        )
        .unwrap();
    assert!(out.ok);
    assert_eq!(read(d, "f.txt"), "1\n");
}

#[test]
fn resets_move_the_branch_and_files_go_back() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    let one = commit_all(d, "one");
    write(d, "a.txt", "2\n");
    write(d, "b.txt", "b\n");
    commit_all(d, "two");
    repo.reset(&one, ResetMode::Soft, quiet()).unwrap();
    assert_eq!(git(d, &["rev-parse", "HEAD"]), one);
    assert!(repo.status().unwrap().files.iter().all(|f| f.staged()));
    repo.reset(&one, ResetMode::Hard, quiet()).unwrap();
    assert!(
        repo.status()
            .unwrap()
            .files
            .iter()
            .all(|f| f.untracked() || !f.staged())
    );
    write(d, "a.txt", "changed\n");
    repo.reset_file("a.txt", "HEAD", quiet()).unwrap();
    assert_eq!(read(d, "a.txt"), "1\n");
}

#[test]
fn stashes_push_apply_pop_and_drop() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    write(d, "b.txt", "1\n");
    commit_all(d, "one");
    write(d, "a.txt", "2\n");
    write(d, "b.txt", "2\n");
    write(d, "u.txt", "u\n");
    repo.stash_push(
        &StashOpts {
            message: Some("only a".into()),
            paths: vec!["a.txt".into()],
            ..StashOpts::default()
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(read(d, "a.txt"), "1\n");
    assert_eq!(read(d, "b.txt"), "2\n", "other files stay");
    repo.stash_push(
        &StashOpts {
            message: Some("rest".into()),
            untracked: true,
            ..StashOpts::default()
        },
        quiet(),
    )
    .unwrap();
    assert!(!d.join("u.txt").exists());
    let list = repo.stash_list().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list[0].message.contains("rest"));
    repo.stash_apply(1, false, false, quiet()).unwrap();
    assert_eq!(read(d, "a.txt"), "2\n");
    assert_eq!(repo.stash_list().unwrap().len(), 2);
    git(d, &["checkout", "--", "a.txt"]);
    repo.stash_apply(0, true, false, quiet()).unwrap();
    assert!(d.join("u.txt").exists());
    assert_eq!(repo.stash_list().unwrap().len(), 1);
    repo.stash_drop(&[0], quiet()).unwrap();
    assert!(repo.stash_list().unwrap().is_empty());
}

#[test]
fn interactive_rebase_reorders_squashes_rewords_and_drops() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "base.txt", "b\n");
    let base = commit_all(d, "base");
    let mut shas = Vec::new();
    for (file, msg) in [
        ("1.txt", "one"),
        ("2.txt", "two"),
        ("3.txt", "three"),
        ("4.txt", "four"),
    ] {
        write(d, file, msg);
        shas.push(commit_all(d, msg));
    }
    let (onto, plan) = repo.rebase_plan(Some(&base)).unwrap();
    assert_eq!(onto, base);
    assert_eq!(
        plan.iter().map(|c| c.subject.as_str()).collect::<Vec<_>>(),
        ["one", "two", "three", "four"]
    );
    let steps = vec![
        Step {
            sha: shas[2].clone(),
            action: StepAction::Reword,
            message: Some("three, reworded".into()),
        },
        Step {
            sha: shas[0].clone(),
            action: StepAction::Pick,
            message: None,
        },
        Step {
            sha: shas[1].clone(),
            action: StepAction::Squash,
            message: Some("one and two".into()),
        },
        Step {
            sha: shas[3].clone(),
            action: StepAction::Drop,
            message: None,
        },
    ];
    let out = repo
        .rebase(
            &RebaseOpts {
                onto: Some(base.clone()),
                steps: Some(steps),
                ..RebaseOpts::default()
            },
            quiet(),
        )
        .unwrap();
    assert!(out.ok, "{}", out.output);
    let subjects = git(d, &["log", "--format=%s", &format!("{base}..HEAD")]);
    assert_eq!(subjects, "one and two\nthree, reworded");
    assert!(!d.join("4.txt").exists());
    assert!(d.join("1.txt").exists() && d.join("2.txt").exists());

    // The first step can't be a squash.
    let (_, plan) = repo.rebase_plan(Some(&base)).unwrap();
    let bad = vec![Step {
        sha: plan[0].sha.clone(),
        action: StepAction::Fixup,
        message: None,
    }];
    assert!(
        repo.rebase(
            &RebaseOpts {
                onto: Some(base),
                steps: Some(bad),
                ..RebaseOpts::default()
            },
            quiet()
        )
        .is_err()
    );
}

#[test]
fn a_rebase_stops_for_edit_and_on_conflicts() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    conflicted(d);
    // Edit: stops, then continues.
    let base = git(d, &["rev-parse", "HEAD~1"]);
    let head = git(d, &["rev-parse", "HEAD"]);
    let out = repo
        .rebase(
            &RebaseOpts {
                onto: Some(base),
                steps: Some(vec![Step {
                    sha: head,
                    action: StepAction::Edit,
                    message: None,
                }]),
                ..RebaseOpts::default()
            },
            quiet(),
        )
        .unwrap();
    assert!(!out.ok && out.conflicts.is_empty());
    assert_eq!(repo.op_state().unwrap().unwrap().kind, "rebase");
    assert!(
        repo.op_control(OpAction::Continue, None, quiet())
            .unwrap()
            .ok
    );
    // Conflicts: rebase main onto theirs, then abort.
    let before = git(d, &["rev-parse", "HEAD"]);
    let out = repo
        .rebase(
            &RebaseOpts {
                onto: Some("theirs".into()),
                ..RebaseOpts::default()
            },
            quiet(),
        )
        .unwrap();
    assert!(!out.ok);
    assert_eq!(out.conflicts, vec!["c.txt"]);
    let op = repo.op_state().unwrap().unwrap();
    assert_eq!(op.head_name.as_deref(), Some("main"));
    repo.op_control(OpAction::Abort, None, quiet()).unwrap();
    assert_eq!(git(d, &["rev-parse", "HEAD"]), before);
}

#[test]
fn remotes_fetch_pull_push_and_clone() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "one");
    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
    let url = bare.path().to_str().unwrap().to_string();
    assert!(repo.remote_add("--upload-pack=x", &url, quiet()).is_err());
    repo.remote_add("origin", &url, quiet()).unwrap();
    let lines = std::sync::Mutex::new(Vec::<String>::new());
    let sink = |l: &str| lines.lock().unwrap().push(l.to_string());
    let live = Live {
        line: Some(&sink),
        cancel: None,
    };
    repo.push(
        &PushOpts {
            remote: "origin".into(),
            branch: Some("main".into()),
            to: None,
            force: Force::No,
            tags: false,
            set_upstream: true,
        },
        live,
    )
    .unwrap();
    assert!(!lines.lock().unwrap().is_empty(), "push output streams");
    assert_eq!(
        repo.branches().unwrap()[0].upstream.as_deref(),
        Some("origin/main")
    );

    // A second clone pushes a change; fetch and pull bring it here.
    let other = tempfile::tempdir().unwrap();
    let cloned = braid_git::remote::clone(&url, other.path(), None, quiet()).unwrap();
    pin_config(&cloned);
    write(&cloned, "a.txt", "1\n2\n");
    commit_all(&cloned, "two");
    git(&cloned, &["push", "-q", "origin", "main"]);
    repo.fetch(Some("origin"), true, false, quiet()).unwrap();
    assert_eq!(repo.branches().unwrap()[0].behind, 1);
    let out = repo.pull(None, None, true, true, quiet()).unwrap();
    assert!(out.ok);
    assert_eq!(read(d, "a.txt"), "1\n2\n");

    // Rewrite and force with lease.
    write(d, "a.txt", "rewritten\n");
    git(d, &["add", "a.txt"]);
    repo.commit(
        &CommitOpts {
            message: "rewrite".into(),
            amend: true,
            ..CommitOpts::default()
        },
        quiet(),
    )
    .unwrap();
    let plain = PushOpts {
        remote: "origin".into(),
        branch: Some("main".into()),
        to: None,
        force: Force::No,
        tags: false,
        set_upstream: false,
    };
    assert!(
        repo.push(&plain, quiet()).is_err(),
        "a rewritten branch is rejected"
    );
    repo.push(
        &PushOpts {
            force: Force::Lease,
            ..plain.clone()
        },
        quiet(),
    )
    .unwrap();

    // Tags and remote branches.
    repo.tag_create("v1", "HEAD", None, false, quiet()).unwrap();
    repo.push_tags("origin", &["v1".into()], quiet()).unwrap();
    assert_eq!(git(bare.path(), &["tag"]), "v1");
    repo.push(
        &PushOpts {
            to: Some("copy".into()),
            ..plain.clone()
        },
        quiet(),
    )
    .unwrap();
    repo.delete_remote_branches("origin", &["copy".into()], quiet())
        .unwrap();
    assert_eq!(git(bare.path(), &["branch", "--list", "copy"]), "");
    let there = git(bare.path(), &["branch", "--format=%(refname)"]);
    assert_eq!(
        repo.remote_test("origin", quiet()).unwrap(),
        there.lines().count()
    );
    repo.remote_edit("origin", Some("upstream"), None, None, quiet())
        .unwrap();
    assert_eq!(repo.remotes().unwrap()[0].name, "upstream");
    repo.remote_remove("upstream", quiet()).unwrap();
    assert!(repo.remotes().unwrap().is_empty());
    assert!(
        braid_git::remote::clone(&url, other.path(), None, quiet()).is_err(),
        "the folder exists"
    );
}

#[test]
fn bisect_marks_and_ends() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let mut shas = Vec::new();
    for i in 0..4 {
        write(d, "n.txt", &format!("{i}\n"));
        shas.push(commit_all(d, &format!("c{i}")));
    }
    repo.bisect("start", None, quiet()).unwrap();
    repo.bisect("bad", Some(&shas[3]), quiet()).unwrap();
    repo.bisect("good", Some(&shas[0]), quiet()).unwrap();
    assert_eq!(repo.op_state().unwrap().unwrap().kind, "bisect");
    repo.op_control(OpAction::Abort, None, quiet()).unwrap();
    assert!(repo.op_state().unwrap().is_none());
    assert!(repo.bisect("explode", None, quiet()).is_err());
}

#[test]
fn a_cancelled_command_stops() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "one");
    // A hook that would run for a long time.
    let hook = d.join(".git/hooks/pre-commit");
    std::fs::write(&hook, "#!/bin/sh\nsleep 20\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    write(d, "a.txt", "2\n");
    repo.stage(&[], true, quiet()).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let started = std::time::Instant::now();
    let result = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        repo.commit(
            &CommitOpts {
                message: "slow".into(),
                ..CommitOpts::default()
            },
            Live {
                line: None,
                cancel: Some(&cancel),
            },
        )
    });
    assert!(matches!(result, Err(Error::Cancelled)), "{result:?}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
}

#[test]
fn commit_details_files_children_and_patches() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "old.txt", "a\nb\n");
    write(d, "bin.dat", "x");
    let one = commit_all(d, "one");
    git(d, &["mv", "old.txt", "new.txt"]);
    write(d, "new.txt", "a\nb\nc\n");
    std::fs::write(d.join("bin.dat"), [0u8, 1, 2]).unwrap();
    git(d, &["add", "-A"]);
    git(
        d,
        &["commit", "-q", "-m", "Two\n\nWith a body.\nOn two lines."],
    );
    let two = git(d, &["rev-parse", "HEAD"]);
    git(d, &["tag", "v1"]);

    let info = repo.commit_info(&two, true).unwrap();
    assert_eq!(info.subject, "Two");
    assert_eq!(info.body, "With a body.\nOn two lines.");
    assert_eq!(info.parents, vec![one.clone()]);
    assert_eq!(info.signature.status, "none");
    assert!(info.refs.iter().any(|r| r.kind == "tag" && r.name == "v1"));
    let files = repo.changed_files(&two, None).unwrap();
    let renamed = files.iter().find(|f| f.path == "new.txt").unwrap();
    assert_eq!(renamed.status, 'R');
    assert_eq!(renamed.orig.as_deref(), Some("old.txt"));
    assert_eq!((renamed.added, renamed.removed), (Some(1), Some(0)));
    assert!(files.iter().find(|f| f.path == "bin.dat").unwrap().binary);
    let root_files = repo.changed_files(&one, None).unwrap();
    assert_eq!(root_files.len(), 2);
    assert_eq!(
        repo.children_of(&one, info.commit_time, 1000).unwrap(),
        vec![two.clone()]
    );
    // Nobody's work: what a stash is made of, and what Braid keeps to undo.
    std::fs::write(repo.root().join("stashed.txt"), "s\n").unwrap();
    git(repo.root(), &["add", "stashed.txt"]);
    let kept = git(repo.root(), &["stash", "create"]);
    git(repo.root(), &["stash", "store", &kept]);
    git(
        repo.root(),
        &["update-ref", "refs/braid/undo/1/work", &kept],
    );
    let tip = git(repo.root(), &["rev-parse", "HEAD"]);
    let none: Vec<String> = Vec::new();
    assert_eq!(repo.children_of(&tip, 0, 1000).unwrap(), none);
    let sums = repo.summaries(&[one.clone(), two.clone()]).unwrap();
    assert_eq!(sums[&two].2, "Two");
}

#[test]
fn patches_carry_any_change_to_another_checkout() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    // Settings that change how a diff looks must not change a patch.
    git(d, &["config", "diff.noprefix", "true"]);
    git(d, &["config", "format.noprefix", "true"]);
    write(d, "old name.txt", "a\nb\nc\nd\n");
    std::fs::write(d.join("bin.dat"), [0u8, 9]).unwrap();
    std::fs::write(d.join("latin.txt"), b"caf\xe9\n").unwrap();
    let one = commit_all(d, "one");
    // Another checkout at the same commit takes each patch.
    let other = tempfile::tempdir().unwrap();
    let o = other.path().join("copy");
    let from = d.display().to_string();
    git(other.path(), &["clone", "-q", &from, "copy"]);
    pin_config(&o);
    let there = Repo::open(&o).unwrap();
    let same = |what: &str| {
        for f in ["bin.dat", "latin.txt", "new.txt", "old name.txt", "own.txt"] {
            assert_eq!(
                std::fs::read(d.join(f)).ok(),
                std::fs::read(o.join(f)).ok(),
                "{what}: {f}"
            );
        }
    };
    let apply = |patch: &[u8], what: &str| {
        let c = there.check_patch(patch).unwrap();
        assert_eq!((c.problem, c.here), (None, false), "{what}");
        there.apply_patch(patch, quiet()).unwrap();
        same(what);
        let again = there.check_patch(patch).unwrap();
        assert!(again.problem.is_some() && again.here, "{what}");
        git(&o, &["reset", "-q", "--hard"]);
        git(&o, &["clean", "-qfd"]);
    };

    // Everything local: staged, unstaged, new, binary, not UTF-8, renamed.
    git(d, &["mv", "old name.txt", "new.txt"]);
    write(d, "new.txt", "a\nb\nc\nd\ne\n");
    std::fs::write(d.join("bin.dat"), [0u8, 1, 2]).unwrap();
    git(d, &["add", "bin.dat"]);
    std::fs::write(d.join("latin.txt"), b"caf\xe9s\n").unwrap();
    write(d, "own.txt", "mine\n");
    let head = DiffSpec::Tree {
        base: "HEAD".into(),
    };
    let all = repo.patch(&head, &[]).unwrap();
    apply(&all, "local changes");
    assert_eq!(git(d, &["status", "--porcelain", "own.txt"]), "?? own.txt");
    let c = there.check_patch(&all).unwrap();
    let files: Vec<_> = c.files.iter().map(|f| (f.path.as_str(), f.added)).collect();
    let want = [
        ("bin.dat", None),
        ("latin.txt", Some(1)),
        ("new.txt", Some(1)),
        ("own.txt", Some(1)),
    ];
    assert_eq!(files, want);
    let touched = there.patch_paths(&all).unwrap();
    assert_eq!(
        touched,
        ["bin.dat", "latin.txt", "new.txt", "old name.txt", "own.txt"]
    );

    // One file, of one side.
    let one_file = |spec: &DiffSpec, p: &str| {
        String::from_utf8_lossy(&repo.patch(spec, &[p.to_string()]).unwrap()).into_owned()
    };
    let work = one_file(&DiffSpec::Work, "own.txt");
    assert!(
        work.starts_with("diff --git a/own.txt b/own.txt\nnew file"),
        "{work}"
    );
    assert!(
        one_file(&DiffSpec::Work, "bin.dat").is_empty(),
        "it's staged"
    );
    assert!(one_file(&DiffSpec::Index, "bin.dat").contains("GIT binary patch"));

    // A commit with its message, and one file of it; the first one too.
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "Two\n\nWith a body."]);
    let commit = |sha: &str| DiffSpec::Commit {
        sha: sha.into(),
        parent: 1,
    };
    let mail = repo.patch(&commit("HEAD"), &[]).unwrap();
    assert!(String::from_utf8_lossy(&mail).contains("Subject: [PATCH] Two\n\nWith a body."));
    apply(&mail, "a commit");
    let part = one_file(&commit("HEAD"), "own.txt");
    assert!(
        part.contains("Subject: [PATCH] Two") && !part.contains("latin.txt"),
        "{part}"
    );
    assert!(one_file(&commit(&one), "bin.dat").contains("Subject: [PATCH] one"));
    assert!(
        one_file(&commit("HEAD"), "nowhere.txt").is_empty(),
        "never another commit's"
    );
    let range = DiffSpec::Range {
        base: one.clone(),
        sha: "HEAD".into(),
    };
    apply(&repo.patch(&range, &[]).unwrap(), "a range");

    // A merge as it reads against its first parent, and a stash with the
    // new file it holds.
    git(d, &["checkout", "-q", "-b", "side", &one]);
    write(d, "side.txt", "s\n");
    commit_all(d, "side");
    git(d, &["merge", "-q", "--no-edit", "main"]);
    let merge = one_file(&commit("HEAD"), "own.txt");
    assert!(
        merge.starts_with("diff --git a/own.txt b/own.txt"),
        "{merge}"
    );
    write(d, "own.txt", "stashed\n");
    write(d, "brand new.txt", "n\n");
    git(d, &["stash", "push", "-q", "-u"]);
    let stash = repo.patch(&DiffSpec::Stash { index: 0 }, &[]).unwrap();
    let stash = String::from_utf8_lossy(&stash);
    assert!(
        stash.contains("+stashed") && stash.contains("+++ b/brand new.txt"),
        "{stash}"
    );

    // What doesn't fit says so and changes nothing; what isn't a patch too.
    write(&o, "latin.txt", "something else\n");
    let c = there.check_patch(&mail).unwrap();
    assert!(c.problem.unwrap().contains("latin.txt"));
    assert!(!c.here);
    assert!(there.apply_patch(&mail, quiet()).is_err());
    assert!(!o.join("own.txt").exists(), "all or nothing");
    assert!(there.check_patch(b"not a patch").is_err());

    // Nor is a conflict a patch, but the files as they are now can be one.
    git(d, &["checkout", "-qf", "-b", "clash", &one]);
    std::fs::write(d.join("latin.txt"), "clash\n").unwrap();
    commit_all(d, "clash");
    let _ = Command::new("git")
        .arg("-C")
        .arg(d)
        .args(["merge", "-q", "main"])
        .output()
        .unwrap();
    let e = repo
        .patch(&DiffSpec::Work, &["latin.txt".into()])
        .unwrap_err();
    assert!(e.to_string().contains("conflicts"), "{e}");
    assert!(one_file(&head, "latin.txt").contains("+<<<<<<<"));
}

#[test]
fn undo_primitives_move_refs_and_keep_changes() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    let one = commit_all(d, "one");
    write(d, "a.txt", "2\n");
    let two = commit_all(d, "two");
    repo.update_ref("refs/heads/saved", Some(&one), None, "test")
        .unwrap();
    assert_eq!(git(d, &["rev-parse", "saved"]), one);
    assert!(
        repo.update_ref("refs/heads/saved", Some(&two), Some(&two), "stale")
            .is_err()
    );
    repo.update_ref("refs/heads/saved", None, Some(&one), "test")
        .unwrap();
    assert!(!repo.local_branch_exists("saved").unwrap());
    assert!(repo.update_ref("HEAD", Some(&one), None, "no").is_err());

    write(d, "b.txt", "dirty\n");
    git(d, &["add", "b.txt"]);
    let snap = repo.stash_create().unwrap().unwrap();
    assert!(
        d.join("b.txt").exists(),
        "stash create leaves the tree alone"
    );
    repo.reset_keep(&one, quiet()).unwrap();
    assert_eq!(read(d, "a.txt"), "1\n");
    assert!(d.join("b.txt").exists(), "--keep keeps local changes");
    // `--keep` leaves the new file untracked; clear it all away.
    git(d, &["reset", "-q", "--hard", &two]);
    std::fs::remove_file(d.join("b.txt")).unwrap();
    repo.stash_apply_sha(&snap, quiet()).unwrap();
    assert_eq!(read(d, "b.txt"), "dirty\n");
    assert!(repo.stash_create().unwrap().is_some());
}

#[test]
fn submodules_list_and_update() {
    let (lib_tmp, _lib) = new_repo();
    write(lib_tmp.path(), "lib.txt", "lib\n");
    commit_all(lib_tmp.path(), "lib");
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "one");
    let url = lib_tmp.path().display().to_string();
    let out = Command::new("git")
        .arg("-C")
        .arg(d)
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            &url,
            "vendor/lib",
        ])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    commit_all(d, "add lib");
    let subs = repo.submodules().unwrap();
    assert_eq!(subs.len(), 1);
    assert_eq!(
        (subs[0].path.as_str(), subs[0].state.as_str()),
        ("vendor/lib", "ok")
    );
    repo.submodule("sync", &[], quiet()).unwrap();
    assert!(repo.submodule("explode", &[], quiet()).is_err());
}

#[test]
fn git_flow_starts_and_finishes_features_and_releases() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "1\n");
    commit_all(d, "one");
    assert!(!repo.flow().unwrap().initialized);
    assert!(
        repo.flow_start("feature", "x", None, quiet()).is_err(),
        "not set up yet"
    );
    let setup = braid_git::flow::FlowSetup {
        main: "main".into(),
        develop: "develop".into(),
        feature: "feature/".into(),
        release: "release/".into(),
        hotfix: "hotfix/".into(),
        version_tag: "v".into(),
    };
    repo.flow_init(&setup, quiet()).unwrap();
    let f = repo.flow().unwrap();
    assert!(f.initialized);
    assert!(repo.local_branch_exists("develop").unwrap());

    // A feature goes into develop only.
    repo.flow_start("feature", "cart", None, quiet()).unwrap();
    assert_eq!(repo.head().unwrap().branch.as_deref(), Some("feature/cart"));
    assert_eq!(repo.flow().unwrap().active[0].name, "cart");
    write(d, "cart.txt", "cart\n");
    commit_all(d, "cart");
    let done = repo
        .flow_finish("feature", "cart", None, false, quiet())
        .unwrap();
    assert!(done.ok);
    assert_eq!(repo.head().unwrap().branch.as_deref(), Some("develop"));
    assert!(!repo.local_branch_exists("feature/cart").unwrap());
    assert!(d.join("cart.txt").exists());
    assert_eq!(git(d, &["rev-list", "--count", "--merges", "develop"]), "1");
    assert_eq!(
        git(d, &["rev-list", "--count", "main"]),
        "1",
        "main is untouched"
    );

    // A release goes into main, is tagged, and comes back to develop.
    repo.flow_start("release", "1.0", None, quiet()).unwrap();
    write(d, "version.txt", "1.0\n");
    commit_all(d, "version");
    repo.flow_finish("release", "1.0", Some("First release"), false, quiet())
        .unwrap();
    assert!(git(d, &["tag"]).contains("v1.0"));
    assert!(
        git(d, &["log", "-1", "--format=%B", "v1.0"])
            .contains("Merge branch 'release/1.0' into main")
    );
    assert!(
        repo.is_ancestor(
            &git(d, &["rev-parse", "main"]),
            &git(d, &["rev-parse", "develop"])
        )
        .unwrap()
    );
    // Finishing again is a no-op that errs plainly: the branch is gone.
    assert!(
        repo.flow_finish("release", "1.0", None, false, quiet())
            .is_err()
    );
}

#[test]
fn stats_count_authors_times_months_and_ai() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for i in 0..3 {
        write(d, "n.txt", &format!("{i}\n"));
        commit_all(d, &format!("c{i}"));
    }
    let ai_sha = git(d, &["rev-parse", "HEAD"]);
    let s = repo.stats(None, |sha| sha == ai_sha).unwrap();
    assert_eq!((s.commits, s.ai_commits), (3, 1));
    assert_eq!(s.authors[0].commits, 3);
    assert_eq!(s.weekdays.iter().sum::<u64>(), 3);
    assert_eq!(s.hours.iter().sum::<u64>(), 3);
    assert_eq!(s.months.iter().map(|m| m.commits).sum::<u64>(), 3);
    assert_eq!(s.months.iter().map(|m| m.ai).sum::<u64>(), 1);
    assert!(s.first.unwrap() <= s.last.unwrap());
    let recent = repo.stats(Some(1), |_| false).unwrap();
    assert_eq!(recent.commits, 3);
}

fn ask<'a>(op: &'a str, rev: &'a str) -> Ask<'a> {
    Ask {
        op,
        rev: Some(rev),
        ..Ask::default()
    }
}

#[test]
fn line_history_stale_branches_prediction_and_stash_rename() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "l.txt", "1\n2\n3\n4\n5\n");
    write(d, "c.txt", "base\n");
    commit_all(d, "base");
    write(d, "l.txt", "1\nTWO\n3\n4\n5\n");
    commit_all(d, "two");
    write(d, "l.txt", "1\nTWO\n3\n4\nFIVE\n");
    commit_all(d, "five");
    let lines = repo.line_history("l.txt", (2, 2), "HEAD", 50).unwrap();
    let subjects: Vec<&str> = lines.iter().map(|c| c.commit.subject.as_str()).collect();
    assert_eq!(
        subjects,
        ["two", "base"],
        "line 5's change isn't in line 2's history"
    );
    assert!(repo.line_history("l.txt", (3, 1), "HEAD", 50).is_err());

    git(d, &["branch", "merged-one"]);
    git(d, &["checkout", "-q", "-b", "theirs"]);
    write(d, "c.txt", "theirs\n");
    let theirs = commit_all(d, "theirs");
    git(d, &["checkout", "-q", "main"]);
    let stale = repo.stale_branches("main").unwrap();
    assert_eq!(stale.merged, vec!["merged-one"]);
    assert!(stale.gone.is_empty());

    let clean = repo.predict(&ask("merge", "theirs")).unwrap();
    assert!(clean.supported && clean.clean);
    write(d, "c.txt", "ours\n");
    commit_all(d, "ours");
    let before = git(d, &["status", "--porcelain"]);
    let p = repo.predict(&ask("merge", "theirs")).unwrap();
    assert!(!p.clean);
    assert_eq!(p.conflicts, vec!["c.txt"]);
    assert_eq!(
        repo.predict(&ask("cherry-pick", &theirs))
            .unwrap()
            .conflicts,
        vec!["c.txt"]
    );
    assert_eq!(
        git(d, &["status", "--porcelain"]),
        before,
        "prediction changes nothing"
    );
    assert!(repo.op_state().unwrap().is_none());

    write(d, "c.txt", "wip\n");
    git(d, &["stash", "push", "-q", "-m", "old name"]);
    repo.stash_rename(0, "new name", quiet()).unwrap();
    let s = repo.stash_list().unwrap();
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].message, "new name");
    assert!(repo.stash_rename(0, "", quiet()).is_err());

    // No tool configured: a plain refusal, not a hang.
    let no_tool = repo.external_tool("diff", "c.txt", "work", None, quiet());
    assert!(matches!(no_tool, Err(Error::Invalid(m)) if m.contains("diff.tool")));
}

#[test]
fn lfs_reads_patterns_and_works_when_installed() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(
        d,
        ".gitattributes",
        "*.bin filter=lfs diff=lfs merge=lfs -text\n",
    );
    commit_all(d, "attrs");
    let info = repo.lfs_info().unwrap();
    assert_eq!(info.patterns, vec!["*.bin"]);
    assert!(repo.lfs("explode", None, None, false, quiet()).is_err());
    assert!(
        repo.lfs("track", Some("--force"), None, false, quiet())
            .is_err()
    );
    if !info.installed {
        // git-lfs isn't on this machine; the rest needs it.
        return;
    }
    repo.lfs("install", None, None, false, quiet()).unwrap();
    repo.lfs("track", Some("*.psd"), None, false, quiet())
        .unwrap();
    assert!(
        repo.lfs_info()
            .unwrap()
            .patterns
            .contains(&"*.psd".to_string())
    );
    std::fs::write(d.join("big.bin"), [0u8, 1, 2, 3]).unwrap();
    commit_all(d, "a big file");
    let files = repo.lfs_info().unwrap().files;
    assert_eq!(files[0].path, "big.bin");
    assert!(files[0].downloaded);
}

#[test]
fn ignore_templates_add_only_new_lines_once() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, ".gitignore", "node_modules/");
    let added = repo.ignore_template("node", false).unwrap();
    let text = read(d, ".gitignore");
    assert!(text.starts_with("node_modules/\n\n# Node.js\n"), "{text}");
    assert_eq!(text.matches("node_modules/").count(), 1);
    assert!(added > 3);
    assert_eq!(
        repo.ignore_template("node", false).unwrap(),
        0,
        "a second time adds nothing"
    );
    assert!(repo.ignore_template("nope", false).is_err());
    repo.ignore_template("macos", true).unwrap();
    assert!(read(d, ".git/info/exclude").contains(".DS_Store"));
}

/// What git does with `args`, then everything put back: the files in
/// conflict and the commit it stopped at.
fn really(d: &Path, args: &[&str], abort: &str) -> (bool, Vec<String>) {
    let tip = git(d, &["rev-parse", "HEAD"]);
    let done = Command::new("git")
        .arg("-C")
        .arg(d)
        .args(args)
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap()
        .status
        .success();
    let files = git(d, &["diff", "--name-only", "--diff-filter=U"]);
    if !done {
        git(d, &[abort, "--abort"]);
    }
    git(d, &["reset", "-q", "--hard", &tip]);
    (done, files.lines().map(str::to_string).collect())
}

#[test]
fn a_series_is_foreseen_as_git_replays_it() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let lines = |marks: &[(usize, &str)]| -> String {
        (1..=9)
            .map(|i| {
                let mark = marks.iter().find(|(n, _)| *n == i);
                format!("{}\n", mark.map_or(i.to_string(), |m| m.1.to_string()))
            })
            .collect()
    };
    write(d, "a.txt", &lines(&[]));
    commit_all(d, "base");
    git(d, &["switch", "-qc", "feat"]);
    // Two that build on each other, then one that clashes with main, then
    // one that would clash too.
    write(d, "a.txt", &lines(&[(1, "one")]));
    commit_all(d, "one");
    write(d, "a.txt", &lines(&[(1, "one more")]));
    commit_all(d, "one more");
    write(d, "a.txt", &lines(&[(1, "one more"), (9, "nine")]));
    commit_all(d, "nine");
    write(d, "b.txt", "feat\n");
    commit_all(d, "b");
    let shas: Vec<String> = git(d, &["rev-list", "--reverse", "main..feat"])
        .lines()
        .map(str::to_string)
        .collect();
    git(d, &["switch", "-q", "main"]);
    write(d, "a.txt", &lines(&[(9, "NINE")]));
    write(d, "b.txt", "main\n");
    commit_all(d, "main moved");
    let main = git(d, &["rev-parse", "main"]);

    let several = |op: &'static str, revs: &[&String]| {
        let revs: Vec<String> = revs.iter().map(|s| (*s).clone()).collect();
        let ask = Ask {
            op,
            revs: &revs,
            ..Ask::default()
        };
        repo.predict(&ask).unwrap()
    };
    // Whatever order they're asked in.
    let p = several("cherry-pick", &[&shas[1], &shas[0]]);
    assert_eq!((p.clean, p.checked, p.total), (true, 2, 2));
    assert!(really(d, &["cherry-pick", &shas[0], &shas[1]], "cherry-pick").0);
    // The second alone needs the first.
    let p = repo.predict(&ask("cherry-pick", &shas[1])).unwrap();
    assert!(!p.clean && p.at.is_none(), "{p:?}");
    assert!(!really(d, &["cherry-pick", &shas[1]], "cherry-pick").0);
    let p = several("cherry-pick", &[&shas[0], &shas[1], &shas[2], &shas[3]]);
    let at = p.at.unwrap();
    assert_eq!(
        (at.sha.as_str(), at.step, p.total),
        (shas[2].as_str(), 3, 4)
    );
    assert_eq!(at.subject, "nine");
    let args = ["cherry-pick", &shas[0], &shas[1], &shas[2], &shas[3]];
    assert_eq!(p.conflicts, really(d, &args, "cherry-pick").1);

    // A rebase, and a plan that leaves the clashing ones out.
    git(d, &["switch", "-q", "feat"]);
    let p = repo.predict(&ask("rebase", "main")).unwrap();
    assert_eq!(p.at.map(|a| a.step), Some(3));
    assert_eq!(p.conflicts, really(d, &["rebase", "main"], "rebase").1);
    let kept = [shas[1].clone(), shas[0].clone()];
    let plan = Ask {
        revs: &kept,
        ..ask("rebase", "main")
    };
    assert!(!repo.predict(&plan).unwrap().clean, "the other way round");
    let plan = Ask {
        revs: &shas[..2],
        ..ask("rebase", "main")
    };
    assert!(repo.predict(&plan).unwrap().clean);
    // One that main has already isn't replayed.
    git(d, &["switch", "-qc", "part", &shas[0]]);
    write(d, "c.txt", "c\n");
    commit_all(d, "c");
    git(d, &["switch", "-q", "main"]);
    git(d, &["cherry-pick", &shas[0]]);
    write(d, "a.txt", &lines(&[(1, "uno"), (9, "NINE")]));
    commit_all(d, "uno");
    git(d, &["switch", "-q", "part"]);
    let p = repo.predict(&ask("rebase", "main")).unwrap();
    assert_eq!((p.clean, p.total), (true, 1));
    assert!(really(d, &["rebase", "main"], "rebase").0);

    // From the first commit: without it, the next has nothing to change.
    let from_first = |revs: &[String]| {
        let ask = Ask {
            op: "rebase",
            revs,
            ..Ask::default()
        };
        repo.predict(&ask).unwrap()
    };
    assert!(from_first(&[]).clean);
    assert_eq!(from_first(&shas[..1]).conflicts, ["a.txt"]);

    // Reverts go newest first, or the older one would clash.
    git(d, &["switch", "-q", "feat"]);
    assert!(!repo.predict(&ask("revert", &shas[0])).unwrap().clean);
    let p = several("revert", &[&shas[0], &shas[1]]);
    assert_eq!((p.clean, p.checked), (true, 2));
    assert!(really(d, &["revert", "--no-edit", &shas[1], &shas[0]], "revert").0);

    // A merge has two sides, and which one is kept matters.
    git(d, &["switch", "-qc", "side", &main]);
    write(d, "side.txt", "side\n");
    commit_all(d, "side");
    git(d, &["merge", "-q", "--no-ff", "-m", "merged", "part"]);
    let merge = git(d, &["rev-parse", "HEAD"]);
    git(d, &["switch", "-q", "feat"]);
    let mut clash = Vec::new();
    for m in [1, 2] {
        let p = repo
            .predict(&Ask {
                mainline: Some(m),
                ..ask("cherry-pick", &merge)
            })
            .unwrap();
        let n = m.to_string();
        let (done, files) = really(d, &["cherry-pick", "-m", &n, &merge], "cherry-pick");
        assert_eq!((p.clean, &p.conflicts), (done, &files), "mainline {m}");
        clash.push(files);
    }
    assert_eq!(clash, [vec!["a.txt"], vec!["a.txt", "b.txt"]]);
    assert!(!repo.predict(&ask("cherry-pick", &merge)).unwrap().supported);
}

#[test]
fn a_changed_file_type_and_a_conflict_keep_their_own_patches() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a-link", "a file\n");
    write(d, "b.txt", "one\n");
    commit_all(d, "start");
    // A type change is one entry with two patches: a deletion and an addition.
    std::fs::remove_file(d.join("a-link")).unwrap();
    std::os::unix::fs::symlink("b.txt", d.join("a-link")).unwrap();
    write(d, "b.txt", "two\n");
    let files = repo.diff(&DiffSpec::Work, &DiffOpts::default()).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!((files[0].path.as_str(), files[0].status), ("a-link", 'T'));
    let texts = |i: usize| -> Vec<String> {
        files[i]
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter())
            .filter(|l| l.k != '\\')
            .map(|l| format!("{}{}", l.k, l.t))
            .collect()
    };
    assert_eq!(texts(0), ["-a file", "+b.txt"]);
    assert_eq!(texts(1), ["-one", "+two"]);

    // Stopped on a conflict, the other files' diffs still read.
    git(d, &["checkout", "-q", "--", "."]);
    conflicted(d);
    let merge = Command::new("git")
        .arg("-C")
        .arg(d)
        .args(["merge", "-q", "theirs"])
        .output()
        .unwrap();
    assert!(!merge.status.success(), "the merge stops on c.txt");
    write(d, "b.txt", "three\n");
    let files = repo.diff(&DiffSpec::Work, &DiffOpts::default()).unwrap();
    let b = files.iter().find(|f| f.path == "b.txt").unwrap();
    assert_eq!(b.hunks.len(), 1);
    assert_eq!(b.hunks[0].lines.len(), 2, "{:?}", b.hunks[0].lines);
    let c = files.iter().find(|f| f.path == "c.txt").unwrap();
    assert!(c.hunks.is_empty(), "the conflict resolver shows this one");
}

#[test]
fn a_hunk_longer_than_the_limit_shows_its_start() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "f.txt", "x\n");
    commit_all(d, "start");
    let long: String = (0..7_000).map(|i| format!("line {i}\n")).collect();
    write(d, "big.txt", &long);
    let opts = DiffOpts {
        paths: vec!["big.txt".into()],
        ..DiffOpts::default()
    };
    let cut = repo.diff(&DiffSpec::Work, &opts).unwrap().remove(0);
    assert!(cut.truncated);
    assert_eq!(cut.hunks.len(), 1);
    assert_eq!(cut.hunks[0].lines.len(), braid_git::diff::MAX_LINES);
    assert_eq!(cut.whole, Some((7_000, 0)));
    let full = DiffOpts {
        full: true,
        ..opts.clone()
    };
    let all = repo.diff(&DiffSpec::Work, &full).unwrap().remove(0);
    assert!(!all.truncated && all.whole.is_none());
    assert_eq!(all.hunks[0].lines.len(), 7_000);

    // Lines picked in the cut diff still name the same lines.
    let picked: Vec<(usize, usize)> = (0..3).map(|l| (0, l)).collect();
    repo.apply_lines(
        &LinesRequest {
            path: "big.txt",
            from: LinesFrom::Work,
            action: LinesAction::Stage,
            key: &cut.key,
            chosen: &picked,
            context: 3,
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(index_text(d, "big.txt"), "line 0\nline 1\nline 2");
}

#[test]
fn binary_files_say_their_size_before_and_after() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let bytes = |n: usize| vec![0u8; n];
    std::fs::write(d.join("logo.bin"), bytes(1000)).unwrap();
    std::fs::write(d.join("old.bin"), bytes(20)).unwrap();
    write(d, "a.txt", "one\n");
    let first = commit_all(d, "start");
    std::fs::write(d.join("logo.bin"), bytes(2500)).unwrap();
    std::fs::remove_file(d.join("old.bin")).unwrap();
    std::fs::write(d.join("fresh one.bin"), bytes(7)).unwrap();
    write(d, "a.txt", "two\n");
    let sizes = |spec: &DiffSpec, paths: &[&str]| -> Vec<(String, Option<u64>, Option<u64>)> {
        let opts = DiffOpts {
            paths: paths.iter().map(ToString::to_string).collect(),
            ..DiffOpts::default()
        };
        repo.diff(spec, &opts)
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.old_size, f.new_size))
            .collect()
    };
    let is = |p: &str, a: Option<u64>, b: Option<u64>| (p.to_string(), a, b);
    // On disk, where git has hashed nothing yet, new files included.
    let paths = ["a.txt", "logo.bin", "old.bin", "fresh one.bin"];
    let want = [
        is("a.txt", None, None),
        is("logo.bin", Some(1000), Some(2500)),
        is("old.bin", Some(20), None),
        is("fresh one.bin", None, Some(7)),
    ];
    assert_eq!(sizes(&DiffSpec::Work, &paths), want);
    let sorted = [
        want[0].clone(),
        want[3].clone(),
        want[1].clone(),
        want[2].clone(),
    ];
    let base = first.clone();
    assert_eq!(sizes(&DiffSpec::Tree { base }, &[]), sorted);
    git(d, &["add", "-A"]);
    std::fs::write(d.join("logo.bin"), bytes(1)).unwrap();
    assert_eq!(sizes(&DiffSpec::Index, &[]), sorted, "what is staged");
    let work = is("logo.bin", Some(2500), Some(1));
    assert_eq!(sizes(&DiffSpec::Work, &[]), [work]);
    git(d, &["commit", "-qm", "next"]);
    let commit = DiffSpec::Commit {
        sha: "HEAD".into(),
        parent: 1,
    };
    assert_eq!(sizes(&commit, &[]), sorted);
}

#[test]
fn a_submodule_move_lists_the_commits_between() {
    let (lib_dir, _lib) = new_repo();
    let lib = lib_dir.path();
    write(lib, "l.txt", "1\n");
    let one = commit_all(lib, "lib one");
    write(lib, "l.txt", "2\n");
    let two = commit_all(lib, "lib two");
    write(lib, "l.txt", "3\n");
    let three = commit_all(lib, "lib three: a \"quoted\" | subject");

    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let url = lib.display().to_string();
    let allow = "protocol.file.allow=always";
    git(
        d,
        &["-c", allow, "submodule", "add", "-q", &url, "libs/my lib"],
    );
    let sub = d.join("libs/my lib");
    pin_config(&sub);
    git(&sub, &["checkout", "-q", &one]);
    commit_all(d, "add lib at one");
    let moved = |spec: &DiffSpec| {
        let files = repo.diff(spec, &DiffOpts::default()).unwrap();
        let f = files.into_iter().find(|f| f.path == "libs/my lib").unwrap();
        f.submodule.unwrap()
    };
    let subjects = |list: &[braid_git::submodule::SubmoduleCommit]| -> Vec<String> {
        list.iter().map(|c| c.subject.clone()).collect()
    };

    // Moved on disk, with a change of its own inside.
    git(&sub, &["checkout", "-q", &three]);
    write(&sub, "l.txt", "mine\n");
    let m = moved(&DiffSpec::Work);
    assert_eq!(
        (m.old.as_deref(), m.new.as_deref()),
        (Some(&*one), Some(&*three))
    );
    assert_eq!(
        subjects(&m.added),
        ["lib three: a \"quoted\" | subject", "lib two"]
    );
    assert_eq!(
        (m.removed.len(), m.dirty, m.missing, m.more),
        (0, true, false, false)
    );
    assert_eq!(
        (m.added[1].sha.as_str(), m.added[1].author.as_str()),
        (&*two, "Test")
    );

    // Committed, then moved back and onto a commit of its own: both ways.
    git(&sub, &["checkout", "-qf", &three]);
    commit_all(d, "lib to three");
    let head = DiffSpec::Commit {
        sha: "HEAD".into(),
        parent: 1,
    };
    assert_eq!(moved(&head).added.len(), 2);
    git(&sub, &["checkout", "-qf", &two]);
    write(&sub, "own.txt", "x\n");
    commit_all(&sub, "ours");
    let m = moved(&DiffSpec::Work);
    assert_eq!(subjects(&m.added), ["ours"]);
    assert_eq!(subjects(&m.removed), ["lib three: a \"quoted\" | subject"]);
    git(d, &["checkout", "-q", "--", "."]);
    git(&sub, &["checkout", "-qf", &three]);

    // Not checked out here: it says so, and never answers for the outer
    // repo.
    git(d, &["submodule", "deinit", "-q", "-f", "libs/my lib"]);
    let m = moved(&head);
    assert!(m.missing && m.added.is_empty() && m.removed.is_empty());
    assert_eq!(m.new.as_deref(), Some(&*three));

    // An added one only says where it starts.
    let m = moved(&DiffSpec::Commit {
        sha: "HEAD~1".into(),
        parent: 1,
    });
    assert_eq!(
        (m.old, m.new.as_deref(), m.missing),
        (None, Some(&*one), false)
    );
}

#[test]
fn the_commit_template_and_past_messages_help_to_write() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    assert_eq!(
        repo.message_help().unwrap(),
        Default::default(),
        "no commit, no template"
    );
    write(d, "a.txt", "1\n");
    commit_all(d, "one\n\nWith a body.");
    git(d, &["commit", "-q", "--allow-empty", "-m", "#12 two"]);
    git(d, &["checkout", "-q", "-b", "side"]);
    git(
        d,
        &["commit", "-q", "--allow-empty", "-m", "one\n\nWith a body."],
    );
    git(d, &["checkout", "-q", "main"]);
    git(d, &["merge", "-q", "--no-ff", "--no-edit", "side"]);
    let mut recent = repo.message_help().unwrap().recent;
    recent.sort();
    assert_eq!(
        recent,
        ["#12 two", "one\n\nWith a body."],
        "once each, no merge"
    );

    // From the top of the checkout, comments apart.
    write(
        d,
        ".gitmessage",
        "\n\nTicket: \n# Say why, not what.\n#\n#   - keep it short\n",
    );
    git(d, &["config", "commit.template", ".gitmessage"]);
    let t = repo.message_help().unwrap().template.unwrap();
    assert_eq!(
        (t.path.as_str(), t.text.as_str(), t.problem),
        (".gitmessage", "\n\nTicket: ", None)
    );
    assert_eq!(t.notes, "Say why, not what.\n\n  - keep it short");
    git(d, &["config", "core.commentChar", ";"]);
    let t = repo.message_help().unwrap().template.unwrap();
    assert!(t.text.contains("# Say why") && t.notes.is_empty());
    git(d, &["config", "commit.template", "gone.txt"]);
    let t = repo.message_help().unwrap().template.unwrap();
    assert!(t.problem.is_some() && t.text.is_empty());
}

#[test]
fn a_pattern_shows_what_it_would_ignore_first() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "kept.log", "tracked\n");
    write(d, ".gitignore", "old/\n");
    commit_all(d, "one");
    for f in [
        "a.log",
        "logs/b.log",
        "logs/c.txt",
        "old/d.log",
        "[x].txt",
        "x.txt",
    ] {
        write(d, f, "new\n");
    }
    let m = repo.ignore_match("*.log").unwrap();
    assert_eq!(
        (m.files, m.count, m.tracked),
        (vec!["a.log".into(), "logs/b.log".into()], 2, 1)
    );
    assert_eq!(
        repo.ignore_match("/logs/").unwrap().files,
        ["logs/b.log", "logs/c.txt"]
    );
    assert_eq!(repo.ignore_match("/\\[x].txt").unwrap().files, ["[x].txt"]);
    assert_eq!(repo.ignore_match("/[x].txt").unwrap().files, ["x.txt"]);
    assert_eq!(
        repo.ignore_match("old/").unwrap(),
        Default::default(),
        "ignored already"
    );
    assert_eq!(
        repo.ignore_match("!old/").unwrap().files,
        ["old/d.log"],
        "shown again"
    );
    assert_eq!(repo.ignore_match("--exclude=*.log").unwrap().count, 0);
    assert!(repo.ignore_match("# note").is_err());
    assert_eq!(read(d, ".gitignore"), "old/\n", "looking changes nothing");

    for i in 0..60 {
        write(d, &format!("many/{i}.tmp"), "");
    }
    let m = repo.ignore_match("*.tmp").unwrap();
    assert_eq!((m.files.len(), m.count), (50, 60));
    repo.ignore("*.tmp", true).unwrap();
    assert!(
        !repo
            .status()
            .unwrap()
            .files
            .iter()
            .any(|f| f.path.ends_with(".tmp"))
    );
    assert_eq!(read(d, ".gitignore"), "old/\n", "only here");
}

#[test]
fn a_name_with_brackets_or_a_star_means_that_file_only() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for f in ["[id].ts", "i.ts", "a*.ts", "ab.ts"] {
        write(d, f, "1\n");
    }
    commit_all(d, "one");
    for f in ["[id].ts", "i.ts", "a*.ts", "ab.ts"] {
        write(d, f, "2\n");
    }
    let picked = ["[id].ts".to_string(), "a*.ts".to_string()];
    let staged = |repo: &Repo| -> Vec<String> {
        let files = repo.status().unwrap().files;
        files
            .into_iter()
            .filter(|f| f.index == 'M')
            .map(|f| f.path)
            .collect()
    };
    repo.stage(&picked, false, quiet()).unwrap();
    assert_eq!(staged(&repo), ["[id].ts", "a*.ts"]);
    let patch = repo.patch(&DiffSpec::Index, &picked[..1]).unwrap();
    assert_eq!(
        String::from_utf8(patch)
            .unwrap()
            .matches("diff --git")
            .count(),
        1
    );
    repo.unstage(&picked[..1], false, quiet()).unwrap();
    assert_eq!(staged(&repo), ["a*.ts"]);
    repo.unstage(&picked, false, quiet()).unwrap();
    repo.discard(&picked, quiet()).unwrap();
    assert_eq!(
        (read(d, "[id].ts").as_str(), read(d, "a*.ts").as_str()),
        ("1\n", "1\n")
    );
    assert_eq!(
        (read(d, "i.ts").as_str(), read(d, "ab.ts").as_str()),
        ("2\n", "2\n"),
        "not picked"
    );
    git(d, &["commit", "-qam", "only i and ab"]);
    assert_eq!(repo.file_history("[id].ts", 9).unwrap().len(), 1);
    let typed = LogQuery {
        limit: 10,
        path: Some("i*.ts".into()),
        ..LogQuery::default()
    };
    assert_eq!(
        repo.log(&typed).unwrap().0.len(),
        2,
        "a typed filter may be a pattern"
    );
}

#[test]
fn stashing_picked_files_takes_those_and_nothing_else() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for f in ["a.txt", "b.txt", "c.txt", "old.txt"] {
        write(d, f, "1\n2\n3\n4\n");
    }
    commit_all(d, "one");
    write(d, "a.txt", "1\n2\n3\n4\nstaged\n");
    write(d, "b.txt", "1\n2\n3\n4\nstaged\n");
    git(d, &["mv", "old.txt", "new.txt"]);
    git(d, &["add", "a.txt", "b.txt"]);
    write(d, "a.txt", "1\n2\n3\n4\nstaged\nnot staged\n");
    write(d, "c.txt", "1\n");
    write(d, "n.txt", "new\n");
    write(d, "m.txt", "new\n");
    let state = |repo: &Repo| -> Vec<(String, char, char)> {
        let files = repo.status().unwrap().files;
        files
            .into_iter()
            .map(|f| (f.path, f.index, f.work))
            .collect()
    };
    let before = state(&repo);
    let opts = StashOpts {
        message: Some("picked".into()),
        paths: vec!["a.txt".into(), "new.txt".into(), "n.txt".into()],
        untracked: true,
        keep_index: false,
    };
    repo.stash_push(&opts, quiet()).unwrap();
    assert_eq!(
        state(&repo),
        [
            ("b.txt".to_string(), 'M', '.'),
            ("c.txt".into(), '.', 'M'),
            ("m.txt".into(), '?', '?')
        ],
        "the rest is as it was"
    );
    assert_eq!(
        (read(d, "a.txt").as_str(), d.join("old.txt").exists()),
        ("1\n2\n3\n4\n", true)
    );
    let stash = repo
        .diff(&DiffSpec::Stash { index: 0 }, &DiffOpts::default())
        .unwrap();
    let mut files: Vec<&str> = stash.iter().map(|f| f.path.as_str()).collect();
    files.sort_unstable();
    assert_eq!(
        files,
        ["a.txt", "n.txt", "new.txt"],
        "b.txt was staged, not picked"
    );
    // The person's index moved on; the picked files come back as they were.
    repo.stash_apply(0, true, true, quiet()).unwrap();
    assert_eq!(state(&repo), before);
    assert!(repo.stash_list().unwrap().is_empty());

    // Staged changes stay in place when asked to.
    let keep = StashOpts {
        keep_index: true,
        ..opts
    };
    repo.stash_push(&keep, quiet()).unwrap();
    assert_eq!(read(d, "a.txt"), "1\n2\n3\n4\nstaged\n");
    assert!(state(&repo).contains(&("a.txt".into(), 'M', '.')));
    assert!(
        repo.stash_push(
            &StashOpts {
                paths: vec!["nope.txt".into()],
                ..StashOpts::default()
            },
            quiet()
        )
        .is_err()
    );
}

#[test]
fn picked_files_in_every_state_stash_and_come_back() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for f in ["gone.txt", "back.txt", "deleted.txt", "dir/mode.sh"] {
        write(d, f, "1\n");
    }
    write(d, ".gitignore", "*.log\n");
    commit_all(d, "one");
    git(d, &["rm", "-q", "gone.txt", "back.txt"]);
    write(d, "back.txt", "there again\n");
    std::fs::remove_file(d.join("deleted.txt")).unwrap();
    write(d, "added.txt", "a\n");
    write(d, "forced.log", "l\n");
    git(d, &["add", "-f", "added.txt", "forced.log"]);
    write(d, "added.txt", "a\nb\n");
    write(d, "sub/deep/new.txt", "n\n");
    git(d, &["update-index", "--chmod=+x", "dir/mode.sh"]);
    write(d, "other.txt", "o\n");
    git(d, &["add", "other.txt"]);
    let state = |repo: &Repo| -> Vec<(String, char, char)> {
        let mut files: Vec<_> = repo
            .status()
            .unwrap()
            .files
            .into_iter()
            .map(|f| (f.path, f.index, f.work))
            .collect();
        files.sort_unstable();
        files
    };
    let before = state(&repo);
    let paths: Vec<String> = before
        .iter()
        .map(|f| f.0.clone())
        .filter(|p| p != "other.txt")
        .collect();
    repo.stash_push(
        &StashOpts {
            paths,
            ..StashOpts::default()
        },
        quiet(),
    )
    .unwrap();
    assert_eq!(state(&repo), [("other.txt".to_string(), 'A', '.')]);
    assert_eq!(
        (
            read(d, "back.txt").as_str(),
            read(d, "deleted.txt").as_str()
        ),
        ("1\n", "1\n")
    );
    assert!(!d.join("sub/deep/new.txt").exists() && !d.join("forced.log").exists());
    assert_eq!(
        repo.stash_list().unwrap()[0].message,
        format!(
            "WIP on main: {} one",
            &git(d, &["rev-parse", "--short", "HEAD"])
        )
    );
    repo.stash_apply(0, true, true, quiet()).unwrap();
    assert_eq!(state(&repo), before);
    assert_eq!(
        (read(d, "back.txt").as_str(), read(d, "added.txt").as_str()),
        ("there again\n", "a\nb\n")
    );

    // What was staged can't be put beside something else staged there.
    repo.stash_push(
        &StashOpts {
            paths: vec!["added.txt".into()],
            ..StashOpts::default()
        },
        quiet(),
    )
    .unwrap();
    write(d, "added.txt", "mine\n");
    git(d, &["add", "added.txt"]);
    let now = state(&repo);
    let e = repo.stash_apply(0, true, true, quiet()).unwrap_err();
    assert!(e.to_string().contains("without restoring"), "{e}");
    assert_eq!(
        (state(&repo), read(d, "added.txt").as_str()),
        (now, "mine\n"),
        "nothing changed"
    );
}

#[test]
fn files_are_found_by_name_new_ones_too() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    for f in [
        "src/cart.ts",
        "src/cart/list.ts",
        "docs/shopping-cart.md",
        "out/cart.js",
    ] {
        write(d, f, "1\n");
    }
    write(d, ".gitignore", "out/\n");
    commit_all(d, "one");
    write(d, "a/very/long/way/down/cart.ts", "new\n");
    let found = repo.find_files("cart", 10).unwrap();
    assert_eq!(
        found,
        [
            "src/cart.ts",
            "a/very/long/way/down/cart.ts",
            "docs/shopping-cart.md",
            "src/cart/list.ts"
        ]
    );
    assert_eq!(
        repo.find_files("CART down", 10).unwrap(),
        ["a/very/long/way/down/cart.ts"]
    );
    assert_eq!(repo.find_files("cart", 1).unwrap().len(), 1);
    assert!(repo.find_files("  ", 10).unwrap().is_empty());
}

/// Both read the files through an index of their own, at the same time: a
/// person looks at a diff while Braid keeps a copy for undo.
#[test]
fn a_diff_and_a_copy_for_undo_never_share_an_index() {
    let (_tmp, repo) = new_repo();
    write(repo.root(), "a.txt", "one\n");
    commit_all(repo.root(), "one");
    write(repo.root(), "a.txt", "two\n");
    write(repo.root(), "new.txt", "new\n");
    std::thread::scope(|s| {
        s.spawn(|| {
            for _ in 0..12 {
                let patch = repo.patch(&DiffSpec::Work, &[]).unwrap();
                let patch = String::from_utf8(patch).unwrap();
                assert!(patch.contains("+++ b/new.txt"), "{patch}");
            }
        });
        s.spawn(|| {
            for _ in 0..12 {
                let kept = repo.save_files(vec!["new.txt".into()]).unwrap();
                assert_eq!(
                    git(repo.root(), &["ls-tree", "--name-only", &kept.tree]),
                    "new.txt"
                );
            }
        });
    });
}

#[test]
fn the_commit_graph_is_written_unless_the_repo_says_no() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "one\n");
    commit_all(d, "One");
    let graph = d.join(".git/objects/info/commit-graph");
    for key in ["core.commitGraph", "gc.writeCommitGraph"] {
        git(d, &["config", key, "false"]);
        assert!(!repo.write_commit_graph().unwrap());
        assert!(!graph.exists());
        git(d, &["config", "--unset", key]);
    }
    assert!(repo.write_commit_graph().unwrap());
    assert!(graph.exists());
}

#[test]
fn a_repo_kept_open_sees_refs_move() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    write(d, "a.txt", "one\n");
    let one = commit_all(d, "One");
    assert_eq!(repo.commit_sha("HEAD").unwrap(), one);
    assert_eq!(repo.commit_sha(&one).unwrap(), one);
    write(d, "a.txt", "two\n");
    let two = commit_all(d, "Two");
    assert_eq!(repo.commit_sha("HEAD").unwrap(), two);
    assert_eq!(repo.commit_sha("main").unwrap(), two);
    assert_eq!(repo.commit_sha(&one[..10]).unwrap(), one);
    assert_eq!(repo.head().unwrap().sha.as_deref(), Some(two.as_str()));
    assert_eq!(
        repo.resolve(&format!("{two}^1")).unwrap(),
        Some(one.clone())
    );
    assert_eq!(repo.resolve(&format!("{one}^1")).unwrap(), None);
    // The child of a commit made on a clock that ran an hour fast.
    let late = repo.commit_info(&one, true).unwrap().commit_time + 3600;
    assert_eq!(repo.children_of(&one, late, 1000).unwrap(), vec![two]);
}

/// An edit in the second its file was staged, of the same size: all git has
/// to go by is that the file is as new as the index. Braid's copy of the
/// index has to keep that.
#[test]
fn a_quick_edit_of_the_same_size_is_in_the_copy_for_undo_too() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(10);
    let at = |rel: &str| {
        let f = std::fs::File::options()
            .write(true)
            .open(d.join(rel))
            .unwrap();
        f.set_modified(then).unwrap();
    };
    // The time a file's entry changed can't be set, so git goes without.
    git(d, &["config", "core.trustctime", "false"]);
    write(d, "a.txt", "one\n");
    write(d, "b.txt", "b\n");
    at("a.txt");
    commit_all(d, "One");
    at(".git/index");
    write(d, "a.txt", "two\n");
    at("a.txt");

    let kept = repo.work_trees().unwrap();
    assert_eq!(git(d, &["show", &format!("{}:a.txt", kept.disk)]), "two");
    // With a new file there, the patch is read through a copy as well.
    write(d, "new.txt", "new\n");
    let patch = repo.patch(&DiffSpec::Work, &[]).unwrap();
    assert!(String::from_utf8(patch).unwrap().contains("+two"));
}

#[test]
fn commits_from_the_seventies_have_children_too() {
    let (tmp, repo) = new_repo();
    let d = tmp.path();
    let mut made = Vec::new();
    for at in ["@1000 +0000", "@2000 +0000"] {
        let out = std::process::Command::new("git")
            .arg("-C")
            .arg(d)
            .args(["commit", "-q", "--allow-empty", "-m", at])
            .env("GIT_AUTHOR_DATE", at)
            .env("GIT_COMMITTER_DATE", at)
            .status()
            .unwrap();
        assert!(out.success());
        made.push(git(d, &["rev-parse", "HEAD"]));
    }
    assert_eq!(
        repo.children_of(&made[0], 1000, 1000).unwrap(),
        [made[1].clone()]
    );
}
