//! Overlap checks (ADR-014) against real git: two checkouts of one repo,
//! with committed, uncommitted and untracked work, and the promise that a
//! check changes nothing.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use braid_git::Repo;
use braid_git::overlap::{Footprint, Shared, Side, Touched, shared, trial_merge};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Pair {
    _tmp: tempfile::TempDir,
    main: PathBuf,
    wt: PathBuf,
}

const LINES: usize = 30;

fn numbered() -> Vec<String> {
    (1..=LINES).map(|n| format!("line {n}")).collect()
}

impl Pair {
    fn new() -> Pair {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        // A colon in the path is what alternates are split at.
        let (main, wt) = (base.join("we:b"), base.join("wt"));
        std::fs::create_dir_all(main.join("src")).unwrap();
        git(&main, &["init", "-q", "-b", "main"]);
        for (k, v) in [("user.name", "T"), ("user.email", "t@example.com")] {
            git(&main, &["config", k, v]);
        }
        git(&main, &["config", "commit.gpgsign", "false"]);
        for f in ["a.ts", "b.ts", "dir name/ü.ts"] {
            write(&main, &format!("src/{f}"), &numbered());
        }
        std::fs::write(main.join("logo.bin"), [0u8, 1, 2, 3]).unwrap();
        git(&main, &["add", "-A"]);
        git(&main, &["commit", "-qm", "base"]);
        git(
            &main,
            &["worktree", "add", "-q", "-b", "feat", wt.to_str().unwrap()],
        );
        Pair {
            _tmp: tmp,
            main,
            wt,
        }
    }

    fn look(&self) -> (Vec<Shared>, Option<Vec<String>>) {
        let (a, b) = (
            Repo::open(&self.main).unwrap(),
            Repo::open(&self.wt).unwrap(),
        );
        let (ha, hb) = (
            git(&self.main, &["rev-parse", "HEAD"]),
            git(&self.wt, &["rev-parse", "HEAD"]),
        );
        let base = a.merge_base(&ha, &hb).unwrap().unwrap();
        let (fa, fb) = (a.footprint(&base).unwrap(), b.footprint(&base).unwrap());
        let s = shared(&fa, &fb);
        let side = |repo, head, print| Side { repo, head, print };
        let conflicts = trial_merge(&side(&a, &ha, &fa), &side(&b, &hb, &fb), &s).unwrap();
        (s, conflicts)
    }
}

fn write(dir: &Path, rel: &str, lines: &[String]) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
}

/// Replaces lines `at..at + n` (1-based) with `with`.
fn change(dir: &Path, rel: &str, at: usize, n: usize, with: &[&str]) {
    let text = std::fs::read_to_string(dir.join(rel)).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines.splice(at - 1..at - 1 + n, with.iter().map(|s| s.to_string()));
    write(dir, rel, &lines);
}

/// Every file under `dir` with its bytes and time, `.git` included.
fn state(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                todo.push(p);
            } else {
                let time = p.metadata().unwrap().modified().unwrap();
                out.insert(p.clone(), (std::fs::read(&p).unwrap(), time));
            }
        }
    }
    out
}

#[test]
fn finds_shared_files_touching_lines_and_real_conflicts() {
    let p = Pair::new();
    // Committed on one side, uncommitted on the other, in different places.
    change(&p.main, "src/a.ts", 2, 1, &["main 2"]);
    git(&p.main, &["commit", "-qam", "two"]);
    change(&p.wt, "src/a.ts", 20, 1, &["feat 20", "feat 20b"]);
    // The same lines, in a path git would quote.
    change(&p.main, "src/dir name/ü.ts", 10, 3, &["main 10"]);
    change(&p.wt, "src/dir name/ü.ts", 1, 0, &["feat 0"]);
    change(&p.wt, "src/dir name/ü.ts", 13, 1, &["feat 12"]);
    // Only one side.
    change(&p.main, "src/b.ts", 1, 1, &["main"]);
    // Both created it, one still untracked.
    write(&p.main, "src/new.ts", &["one".into()]);
    git(&p.main, &["add", "src/new.ts"]);
    write(&p.wt, "src/new.ts", &["two".into()]);

    let before = (state(&p.main), state(&p.wt));
    let (s, conflicts) = p.look();
    assert!(
        before == (state(&p.main), state(&p.wt)),
        "a check changed something"
    );

    let by: BTreeMap<&str, &Shared> = s.iter().map(|x| (x.path.as_str(), x)).collect();
    assert_eq!(by.len(), 3);
    assert!(!by["src/a.ts"].touching);
    let deep = by["src/dir name/ü.ts"];
    assert!(deep.touching);
    // Each in its own current line numbers.
    assert_eq!(
        (deep.a.as_slice(), deep.b.as_slice()),
        (&[(10, 1)][..], &[(13, 1)][..])
    );
    assert!(by["src/new.ts"].touching);
    let mut conflicts = conflicts.unwrap();
    conflicts.sort();
    assert_eq!(conflicts, ["src/dir name/ü.ts", "src/new.ts"]);
}

/// Both changed `src/b.ts` in different places, and one no longer has it on
/// disk: a file outside a sparse checkout isn't a deleted one.
#[test]
fn a_sparse_checkout_hasnt_deleted_what_it_leaves_out() {
    let p = Pair::new();
    write(&p.main, "app/c.ts", &numbered());
    git(&p.main, &["add", "-A"]);
    git(&p.main, &["commit", "-qm", "app"]);
    git(&p.wt, &["merge", "-q", "main"]);
    for (dir, at) in [(&p.main, 3), (&p.wt, 25)] {
        change(dir, "src/b.ts", at, 1, &["mine"]);
        git(dir, &["commit", "-qam", "b"]);
    }
    change(&p.wt, "app/c.ts", 5, 1, &["feat"]);
    git(&p.main, &["sparse-checkout", "set", "app"]);
    assert!(!p.main.join("src/b.ts").exists());
    change(&p.main, "app/c.ts", 5, 1, &["main"]);

    let (_, conflicts) = p.look();
    assert_eq!(conflicts.unwrap(), ["app/c.ts"]);
}

/// The person's own git settings don't change what Braid reads.
#[test]
fn hunks_a_setting_would_join_are_still_told_apart() {
    let p = Pair::new();
    git(&p.main, &["config", "diff.interHunkContext", "10"]);
    for dir in [&p.main, &p.wt] {
        change(dir, "src/a.ts", 5, 1, &["same"]);
        change(dir, "src/a.ts", 9, 1, &["same"]);
    }
    change(&p.main, "src/b.ts", 7, 1, &["main"]);
    change(&p.wt, "src/b.ts", 7, 1, &["feat"]);
    let print = Repo::open(&p.main).unwrap().footprint("HEAD").unwrap();
    let Some(Touched::Lines(changes)) = print.files.get("src/a.ts") else {
        panic!("{print:?}");
    };
    assert_eq!(
        changes.iter().map(|c| c.new).collect::<Vec<_>>(),
        [(5, 1), (9, 1)]
    );
    assert_eq!(p.look().1.unwrap(), ["src/b.ts"]);
}

#[test]
fn the_same_change_twice_is_shared_but_no_conflict() {
    let p = Pair::new();
    for d in [&p.main, &p.wt] {
        change(d, "src/a.ts", 5, 1, &["both"]);
    }
    let (s, conflicts) = p.look();
    assert!(s[0].touching);
    assert_eq!(conflicts, Some(vec![]));
}

#[test]
fn deletes_renames_and_binary_files() {
    let p = Pair::new();
    // Deleted here, changed there: a conflict git reports.
    std::fs::remove_file(p.main.join("src/b.ts")).unwrap();
    change(&p.wt, "src/b.ts", 5, 1, &["feat"]);
    // Renamed here without telling git, changed there: git follows it.
    std::fs::rename(p.main.join("src/a.ts"), p.main.join("src/moved.ts")).unwrap();
    change(&p.wt, "src/a.ts", 5, 1, &["feat"]);
    std::fs::write(p.main.join("logo.bin"), [0u8, 9]).unwrap();
    std::fs::write(p.wt.join("logo.bin"), [0u8, 8]).unwrap();
    let (s, conflicts) = p.look();
    assert_eq!(s.len(), 3);
    assert!(s.iter().all(|x| x.touching));
    let mut conflicts = conflicts.unwrap();
    conflicts.sort();
    assert_eq!(conflicts, ["logo.bin", "src/b.ts"]);
}

#[test]
fn a_checkout_in_a_conflict_of_its_own_cant_be_tried() {
    let p = Pair::new();
    git(&p.wt, &["checkout", "-qb", "other"]);
    change(&p.wt, "src/a.ts", 5, 1, &["other"]);
    git(&p.wt, &["commit", "-qam", "other"]);
    git(&p.wt, &["checkout", "-q", "feat"]);
    change(&p.wt, "src/a.ts", 5, 1, &["feat"]);
    git(&p.wt, &["commit", "-qam", "feat"]);
    let merged = Command::new("git")
        .arg("-C")
        .arg(&p.wt)
        .args(["merge", "other"])
        .output()
        .unwrap();
    assert!(!merged.status.success());
    change(&p.main, "src/b.ts", 5, 1, &["main"]);
    change(&p.wt, "src/b.ts", 5, 1, &["feat"]);
    let (s, conflicts) = p.look();
    assert_eq!(s.len(), 1);
    assert_eq!(conflicts, None);
}

/// Braid's cheap answer against git's: changes that don't touch always
/// merge, and changes that touch always conflict unless they're the same.
#[test]
fn touching_agrees_with_what_git_can_merge() {
    let p = Pair::new();
    let mut seed = 7u64;
    let mut next = |n: usize| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) as usize % n
    };
    let (mut clean, mut conflicting) = (0, 0);
    for _ in 0..24 {
        for (dir, name) in [(&p.main, "main"), (&p.wt, "feat")] {
            write(dir, "src/a.ts", &numbered());
            let at = 8 + next(6);
            let (gone, come) = (next(3), 1 + next(2));
            let with: Vec<&str> = std::iter::repeat_n(name, come).collect();
            change(dir, "src/a.ts", at, gone, &with);
        }
        let (s, conflicts) = p.look();
        let conflict = !conflicts.unwrap().is_empty();
        assert_eq!(s[0].touching, conflict, "{s:?}");
        if conflict {
            conflicting += 1
        } else {
            clean += 1
        }
    }
    assert!(
        clean > 3 && conflicting > 3,
        "{clean} clean, {conflicting} conflicting"
    );
}

#[test]
fn a_pair_is_checked_quickly() {
    let p = Pair::new();
    for i in 0..40 {
        for d in [&p.main, &p.wt] {
            write(d, &format!("src/many/{i}.ts"), &numbered());
        }
    }
    // As the daemon does it: it knows both heads and where they parted.
    let (a, b) = (Repo::open(&p.main).unwrap(), Repo::open(&p.wt).unwrap());
    let head = git(&p.main, &["rev-parse", "HEAD"]);
    let mut best = u128::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        let (fa, fb) = std::thread::scope(|s| {
            let fb = s.spawn(|| b.footprint(&head).unwrap());
            (a.footprint(&head).unwrap(), fb.join().unwrap())
        });
        let s = shared(&fa, &fb);
        assert_eq!(s.len(), 40);
        let side = |repo, print| Side {
            repo,
            head: &head,
            print,
        };
        assert!(
            trial_merge(&side(&a, &fa), &side(&b, &fb), &s)
                .unwrap()
                .is_some()
        );
        best = best.min(started.elapsed().as_millis());
    }
    println!("one pair, 40 shared files: {best} ms");
    // The budget is 50 ms; a busy CI machine gets room.
    assert!(best < 400, "{best} ms");
}

#[test]
fn nothing_shared_is_nothing_to_try() {
    let p = Pair::new();
    change(&p.main, "src/a.ts", 1, 1, &["x"]);
    change(&p.wt, "src/b.ts", 1, 1, &["x"]);
    let (s, _) = p.look();
    assert!(s.is_empty());
    let whole = Footprint {
        files: BTreeMap::from([("x".into(), Touched::Whole { gone: false })]),
    };
    assert!(shared(&whole, &whole)[0].touching);
}

/// Braid reads `.git` itself instead of asking git: the answers must be
/// git's own, in a main checkout, a worktree and a submodule.
#[test]
fn git_folders_are_the_ones_git_names() {
    let p = Pair::new();
    let sub = p.main.parent().unwrap().join("lib");
    std::fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "T"), ("user.email", "t@example.com")] {
        git(&sub, &["config", k, v]);
    }
    git(
        &sub,
        &["commit", "-q", "--no-gpg-sign", "--allow-empty", "-m", "x"],
    );
    git(
        &p.main,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            sub.to_str().unwrap(),
            "vendor/lib",
        ],
    );
    for dir in [&p.main, &p.wt, &p.main.join("vendor/lib")] {
        let r = Repo::open(dir).unwrap();
        let ask = |what: &str| {
            PathBuf::from(git(dir, &["rev-parse", "--path-format=absolute", what]))
                .canonicalize()
                .unwrap()
        };
        assert_eq!(r.git_dir().unwrap(), ask("--absolute-git-dir"));
        assert_eq!(r.common_dir().unwrap(), ask("--git-common-dir"));
    }
}
