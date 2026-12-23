//! The worktree panel's API, driven through the router in-process: create
//! with setup, a live list that follows saves inside the worktree, park,
//! and removal that refuses to lose work. No socket, so it runs anywhere.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

const PORT: u16 = 7471;
const SETUP: &str = "echo installing && mkdir -p node_modules && echo ok > node_modules/done";

fn git(dir: &Path, args: &[&str]) {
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
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

struct Daemon {
    app: Arc<braidd::AppState>,
    token: String,
    ws: String,
    repo: String,
    root: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    /// `acme/web` with one commit, its setup writing an ignored file.
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let root = base.join("acme");
        let web = root.join("web");
        std::fs::create_dir_all(web.join("src")).unwrap();
        git(&web, &["init", "-q"]);
        std::fs::write(web.join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(web.join("src/cart.ts"), "export const total = 1;\n").unwrap();
        git(&web, &["add", "-A"]);
        git(&web, &["commit", "-qm", "first"]);
        braid_ws::init_workspace(&root, 4, &home).unwrap();
        let manifest = root.join("braid.toml");
        let text = std::fs::read_to_string(&manifest).unwrap().replace(
            "path = \"web\"",
            &format!("path = \"web\"\nsetup = \"{SETUP}\""),
        );
        std::fs::write(&manifest, text).unwrap();

        let token = braidd::token::load_or_create(&home).unwrap();
        let app = Arc::new(braidd::AppState::new(home, token.clone(), PORT, false));
        app.load_registry().await;
        let mut d = Daemon {
            app,
            token,
            ws: String::new(),
            repo: String::new(),
            root,
            _tmp: tmp,
        };
        let (_, list) = d.call("GET", "/v1/workspaces", None).await;
        d.ws = list[0]["id"].as_str().unwrap().to_string();
        d.repo = list[0]["repos"][0]["id"].as_str().unwrap().to_string();
        d
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("127.0.0.1:{PORT}"))
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
            .unwrap();
        let res = braidd::router(self.app.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn list(&self) -> Vec<Value> {
        self.list_as(false).await
    }

    /// With `fresh`, braidd reads git now instead of answering from its
    /// last read.
    async fn list_as(&self, fresh: bool) -> Vec<Value> {
        let path = format!("/v1/worktrees?ws={}&fresh={fresh}", self.ws);
        let (status, v) = self.call("GET", &path, None).await;
        assert_eq!(status, StatusCode::OK);
        v.as_array().cloned().unwrap_or_default()
    }

    /// Waits for the list to satisfy `ok`, as the panel would see it.
    async fn until(&self, what: &str, ok: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let start = Instant::now();
        loop {
            let list = self.list().await;
            if ok(&list) {
                return list;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{what}: {list:#?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn create_set_up_follow_park_and_remove() {
    let d = Daemon::start().await;
    let mut changes = d.app.worktrees.changed.subscribe();
    assert!(d.list().await.is_empty());

    let (status, wt) = d
        .call(
            "POST",
            "/v1/worktrees",
            Some(json!({ "ws": d.ws, "repo": d.repo, "name": "Fix cart" })),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{wt}");
    assert_eq!(wt["name"], "fix-cart");
    assert_eq!(wt["branch"], "braid/fix-cart");
    assert_eq!(wt["base"], "main");
    assert_eq!(wt["braid"], true);
    assert_eq!(wt["setup"], "running");
    let path = PathBuf::from(wt["path"].as_str().unwrap());
    assert_eq!(path, d.root.join("web.worktrees/fix-cart"));

    // Setup finishes in the background, and says so.
    let list = d
        .until("setup finished", |l| {
            l.first().is_some_and(|w| w["setup"] == "ok")
        })
        .await;
    assert_eq!(list[0]["setup_code"], 0);
    let log = list[0]["setup_log"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(log).unwrap(), "installing\n");
    assert_eq!(
        std::fs::read_to_string(path.join("node_modules/done")).unwrap(),
        "ok\n"
    );
    assert_eq!(
        (list[0]["changed"].clone(), list[0]["ahead"].clone()),
        (json!(0), json!(0))
    );
    // Clients heard about it.
    assert_eq!(changes.recv().await.unwrap(), d.ws);

    // A save inside the worktree shows up without asking where the machine
    // lets braidd watch files; a fresh read sees it everywhere.
    std::fs::write(path.join("src/new.ts"), "x\n").unwrap();
    if watching_works() {
        d.until("the save counted", |l| l[0]["changed"] == 1).await;
    }
    assert_eq!(d.list_as(true).await[0]["changed"], 1);

    let (status, _) = d
        .call(
            "POST",
            "/v1/worktrees/park",
            Some(json!({ "ws": d.ws, "path": path, "parked": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    d.until("parked", |l| l[0]["parked"] == true).await;

    // Removal refuses to lose the new file, and says what it would lose.
    let (status, body) = d
        .call(
            "POST",
            "/v1/worktrees/remove",
            Some(json!({ "ws": d.ws, "path": path })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "fix-cart has 1 uncommitted change.");
    assert_eq!(body["uncommitted"], json!(["src/new.ts"]));
    assert!(path.exists());

    let (status, body) = d
        .call(
            "POST",
            "/v1/worktrees/remove",
            Some(json!({ "ws": d.ws, "path": path, "force": true })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["deleted_branch"], "braid/fix-cart");
    assert!(!path.exists());

    // The activity panel lists each operation with what it ran.
    let (_, acts) = d
        .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
        .await;
    let seen: Vec<(String, String, String)> = acts
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|a| {
            assert_eq!(a["repo"], d.repo, "{a}");
            let s = |k: &str| a[k].as_str().unwrap().to_string();
            (s("title"), s("state"), s("command"))
        })
        .collect();
    let at = path.display();
    let want = [
        (
            "Create worktree Fix cart",
            "ok",
            format!("git worktree add --quiet --no-track -b braid/fix-cart -- {at} main"),
        ),
        ("Set up worktree fix-cart", "ok", SETUP.to_string()),
        ("Park worktree fix-cart", "ok", String::new()),
        ("Remove worktree fix-cart", "failed", String::new()),
        (
            "Remove worktree fix-cart",
            "ok",
            format!(
                "git worktree remove --force --force -- {at}\ngit branch --quiet -D -- braid/fix-cart"
            ),
        ),
    ];
    let want: Vec<_> = want
        .into_iter()
        .map(|(t, s, c)| (t.to_string(), s.to_string(), c))
        .collect();
    assert_eq!(seen, want);
    d.until("removed", <[Value]>::is_empty).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_panel_can_only_act_on_this_workspaces_worktrees() {
    let d = Daemon::start().await;
    let web = d.root.join("web");
    for path in ["/tmp", web.to_str().unwrap()] {
        let (status, body) = d
            .call(
                "POST",
                "/v1/worktrees/remove",
                Some(json!({ "ws": d.ws, "path": path, "force": true })),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}: {body}");
    }
    assert!(web.join("src/cart.ts").exists());

    let (status, body) = d
        .call(
            "POST",
            "/v1/worktrees",
            Some(json!({ "ws": d.ws, "repo": d.repo, "name": "!!!" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("can't name a worktree")
    );

    let (status, _) = d
        .call(
            "POST",
            "/v1/worktrees",
            Some(json!({ "ws": d.ws, "repo": d.repo, "name": "x", "from": "--orphan" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let (status, _) = d
        .call(
            "POST",
            "/v1/worktrees",
            Some(json!({ "ws": d.ws, "repo": "01NOSUCHREPO", "name": "x" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // No token, no list.
    let req = Request::builder()
        .uri(format!("/v1/worktrees?ws={}", d.ws))
        .header("host", format!("127.0.0.1:{PORT}"))
        .body(Body::empty())
        .unwrap();
    let res = braidd::router(d.app.clone()).oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn worktrees_made_on_the_command_line_show_up_too() {
    let d = Daemon::start().await;
    assert!(d.list().await.is_empty());
    braid_ws::worktree::create(&d.root.join("web"), "from-cli", None).unwrap();
    let watching = watching_works();
    if watching {
        d.until("the CLI's worktree", |l| {
            l.iter().any(|w| w["name"] == "from-cli")
        })
        .await;
    }
    let list = d.list_as(true).await;
    assert_eq!(list[0]["name"], "from-cli");
    // braidd didn't run its setup; `braid wt new` would have.
    assert_eq!(list[0]["setup"], Value::Null);
    braid_ws::worktree::set_parked(&d.root.join("web"), "from-cli", true).unwrap();
    if watching {
        d.until("parked from the CLI", |l| l[0]["parked"] == true)
            .await;
    }
    assert_eq!(d.list_as(true).await[0]["parked"], true);
}

/// Whether this machine lets a process watch files. Some sandboxes don't
/// (macOS can refuse an FSEvents stream); braidd then relies on fresh reads.
fn watching_works() -> bool {
    use notify::Watcher;
    let tmp = tempfile::tempdir().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let Ok(mut w) = notify::recommended_watcher(move |e| {
        let _ = tx.send(e);
    }) else {
        return false;
    };
    if w.watch(tmp.path(), notify::RecursiveMode::Recursive)
        .is_err()
    {
        eprintln!("file watching is off here: live updates not checked");
        return false;
    }
    std::thread::sleep(Duration::from_millis(100));
    std::fs::write(tmp.path().join("probe"), "x").unwrap();
    rx.recv_timeout(Duration::from_secs(3)).is_ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_branch_that_exists_gets_a_worktree() {
    let d = Daemon::start().await;
    let web = d.root.join("web");
    git(&web, &["branch", "feat/login"]);
    let body = json!({ "ws": d.ws, "repo": d.repo, "name": "", "branch": "feat/login" });
    let (status, wt) = d.call("POST", "/v1/worktrees", Some(body.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{wt}");
    assert_eq!(
        (&wt["name"], &wt["branch"]),
        (&json!("feat-login"), &json!("feat/login"))
    );
    assert_eq!(wt["braid"], false, "the branch isn't Braid's to delete");
    let (_, acts) = d
        .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
        .await;
    let made = acts.as_array().unwrap().last().unwrap();
    let ran = made["command"].as_str().unwrap();
    assert!(ran.starts_with("git worktree add "), "{made}");
    assert_eq!(wt["setup"], "running", "set up like any other");
    d.until("setup finished", |l| {
        l.first().is_some_and(|w| w["setup"] == "ok")
    })
    .await;
    let (status, v) = d.call("POST", "/v1/worktrees", Some(body)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(v["error"].as_str().unwrap().contains("feat-login"), "{v}");
    let missing = json!({ "ws": d.ws, "repo": d.repo, "name": "x", "branch": "origin/nope" });
    let (status, _) = d.call("POST", "/v1/worktrees", Some(missing)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
