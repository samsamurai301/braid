//! `braid wt` as a person runs it: create with setup, list, park, unpark
//! and remove, from inside a repo or the workspace folder.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Ws {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

impl Ws {
    /// `acme/` with two repos, `web` (setup writes an ignored file) and
    /// `api` (setup fails), and its braid.toml.
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let root = base.join("acme");
        for repo in ["web", "api"] {
            let dir = root.join(repo);
            std::fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q"]);
            std::fs::write(dir.join(".gitignore"), "node_modules/\n").unwrap();
            std::fs::write(dir.join("index.ts"), "export {};\n").unwrap();
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-qm", "first"]);
        }
        let ws = Self {
            _tmp: tmp,
            home,
            root,
        };
        let out = ws.braid(&ws.root.clone(), &["init", "."]);
        assert!(out.status.success(), "{}", err(&out));
        let manifest = ws.root.join("braid.toml");
        let text = std::fs::read_to_string(&manifest).unwrap();
        let text = text
            .replace(
                "path = \"web\"",
                "path = \"web\"\nsetup = \"echo installing; mkdir -p node_modules && echo $BRAID_WORKTREE_NAME > node_modules/done\"",
            )
            .replace("path = \"api\"", "path = \"api\"\nsetup = \"exit 4\"");
        std::fs::write(&manifest, text).unwrap();
        ws
    }

    fn braid(&self, cwd: &Path, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_braid"))
            .args(args)
            .current_dir(cwd)
            .env("HOME", &self.home)
            .env("BRAID_HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json(o: &Output) -> Vec<serde_json::Value> {
    assert!(o.status.success(), "{}", err(o));
    serde_json::from_slice(&o.stdout).unwrap()
}

#[test]
fn create_list_park_and_remove_from_the_cli() {
    let ws = Ws::new();
    let web = ws.root.join("web");
    let wt = ws.root.join("web.worktrees/fix-cart");

    let o = ws.braid(&web, &["wt", "new", "Fix cart"]);
    assert!(o.status.success(), "{}", err(&o));
    let stdout = out(&o);
    assert!(
        stdout.starts_with("Created web.worktrees/fix-cart on braid/fix-cart, from main.\n"),
        "{stdout}"
    );
    assert_eq!(
        stdout.lines().last().map(PathBuf::from),
        Some(wt.clone()),
        "the path comes last"
    );
    // Setup ran in the worktree, its output on stderr.
    assert!(err(&o).lines().any(|l| l == "installing"), "{}", err(&o));
    assert!(!stdout.lines().any(|l| l == "installing"), "{stdout}");
    assert!(
        stdout.contains("\nSetting up: echo installing;"),
        "{stdout}"
    );
    assert_eq!(
        std::fs::read_to_string(wt.join("node_modules/done")).unwrap(),
        "fix-cart\n"
    );

    // From the workspace folder, every repo's checkouts.
    let all = json(&ws.braid(&ws.root, &["wt", "list", "--json"]));
    assert_eq!(all.len(), 3);
    let row = all.iter().find(|r| r["name"] == "fix-cart").unwrap();
    assert_eq!(row["repo"], "web");
    assert_eq!(row["branch"], "braid/fix-cart");
    assert_eq!(row["base"], "main");
    assert_eq!(row["parked"], false);
    assert_eq!(row["setup"]["code"], 0);
    assert_eq!(
        (row["changed"].clone(), row["ahead"].clone()),
        (0.into(), 0.into())
    );
    assert!(all.iter().filter(|r| r["main"] == true).count() == 2);

    let o = ws.braid(&web, &["wt", "list"]);
    let text = out(&o);
    assert!(
        text.contains("fix-cart  braid/fix-cart  no changes"),
        "{text}"
    );

    let o = ws.braid(&ws.root, &["wt", "park", "fix-cart", "--repo", "web"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        out(&o),
        "Parked web.worktrees/fix-cart. It stays on disk and leaves the map.\n"
    );
    let all = json(&ws.braid(&web, &["wt", "list", "--json"]));
    assert_eq!(all[1]["parked"], true);
    // From inside the worktree, by the task's name.
    let o = ws.braid(&wt, &["wt", "unpark", "Fix cart"]);
    assert_eq!(out(&o), "web.worktrees/fix-cart is back on the map.\n");

    // Work in it, then try to remove it.
    std::fs::write(wt.join("index.ts"), "export const x = 1;\n").unwrap();
    let o = ws.braid(&web, &["wt", "rm", "fix-cart"]);
    assert!(!o.status.success());
    let e = err(&o);
    assert!(e.contains("fix-cart has 1 uncommitted change."), "{e}");
    assert!(e.contains("\n  index.ts\n"), "{e}");
    assert!(e.contains("--force"), "{e}");
    assert!(wt.exists());
    let o = ws.braid(&web, &["wt", "list"]);
    assert!(out(&o).contains("1 changed"), "{}", out(&o));

    let o = ws.braid(&web, &["wt", "rm", "fix-cart", "--force"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        out(&o),
        "Removed web.worktrees/fix-cart and its branch braid/fix-cart.\n"
    );
    assert!(!wt.exists());
    assert!(!ws.root.join("web.worktrees").exists());
    assert_eq!(git(&web, &["branch", "--format=%(refname:short)"]), "main");
    let o = ws.braid(&web, &["wt", "list"]);
    assert!(out(&o).contains("No worktrees."), "{}", out(&o));
}

#[test]
fn an_existing_branch_is_checked_out_from_the_cli() {
    let ws = Ws::new();
    let web = ws.root.join("web");
    git(&web, &["branch", "feat/login"]);
    let o = ws.braid(
        &web,
        &["wt", "new", "login", "--branch", "feat/login", "--no-setup"],
    );
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).starts_with("Checked out feat/login in web.worktrees/login.\n"),
        "{}",
        out(&o)
    );
    let o = ws.braid(&web, &["wt", "rm", "login"]);
    assert!(o.status.success(), "{}", err(&o));
    git(&web, &["rev-parse", "feat/login"]);
}

#[test]
fn a_failed_setup_keeps_the_worktree_and_says_how_to_retry() {
    let ws = Ws::new();
    let o = ws.braid(&ws.root, &["wt", "new", "probe", "--repo", "api"]);
    assert!(!o.status.success());
    assert!(
        err(&o).contains("Setup failed (exit 4). Run `braid wt setup probe` to try again."),
        "{}",
        err(&o)
    );
    assert!(ws.root.join("api.worktrees/probe").is_dir());
    let o = ws.braid(&ws.root, &["wt", "list", "--repo", "api"]);
    assert!(out(&o).contains("setup failed (exit 4)"), "{}", out(&o));

    // --no-setup skips it.
    let o = ws.braid(
        &ws.root,
        &["wt", "new", "quiet", "--repo", "api", "--no-setup"],
    );
    assert!(o.status.success(), "{}", err(&o));
    assert!(!out(&o).contains("Setting up"));
}

#[test]
fn plain_messages_when_braid_cant_tell_which_repo() {
    let ws = Ws::new();
    let o = ws.braid(&ws.root, &["wt", "new", "x"]);
    assert!(!o.status.success());
    assert!(err(&o).contains("Run this inside a repo, or name one with --repo."));

    let o = ws.braid(&ws.root, &["wt", "new", "x", "--repo", "nope"]);
    assert!(
        err(&o).contains("No repo named nope in braid.toml. Repos: api, web."),
        "{}",
        err(&o)
    );

    let o = ws.braid(&ws.root.join("web"), &["wt", "rm", "web"]);
    assert!(
        err(&o).contains("is the repo's main checkout"),
        "{}",
        err(&o)
    );

    // Outside any workspace, `--repo` finds it through the workspaces this
    // machine knows; with none known, Braid says what to do.
    let elsewhere = ws.home.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    let rows = json(&ws.braid(&elsewhere, &["wt", "list", "--repo", "web", "--json"]));
    assert_eq!(rows.len(), 1);
    let o = Command::new(env!("CARGO_BIN_EXE_braid"))
        .args(["wt", "list"])
        .current_dir(&elsewhere)
        .env("BRAID_HOME", ws.home.join("fresh"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(
        err(&o).contains("Run this inside a repo or a Braid workspace"),
        "{}",
        err(&o)
    );
}
