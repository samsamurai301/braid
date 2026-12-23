//! The git client's routes (ADR-013), driven through the router in-process:
//! reads in the wire shapes of `docs/plan/06-git-client.md`, writes with
//! activities and undo, conflicts, remotes, and the checks that keep a
//! request inside the workspace. No socket, so it runs anywhere.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use braidd::repo::RepoEvent;
use serde_json::{Value, json};
use tower::ServiceExt;

const PORT: u16 = 7471;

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

/// Local config wins over whatever the machine's global config says.
fn pin(dir: &Path) {
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("merge.conflictStyle", "merge"),
        ("core.hooksPath", ".git/hooks"),
        ("pull.rebase", "false"),
    ] {
        git(dir, &["config", k, v]);
    }
}

struct Daemon {
    app: Arc<braidd::AppState>,
    token: String,
    ws: String,
    repo: String,
    web: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    /// `acme/web` with two commits.
    async fn start() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let root = base.join("acme");
        let web = root.join("web");
        std::fs::create_dir_all(web.join("src")).unwrap();
        git(&web, &["init", "-q", "-b", "main"]);
        pin(&web);
        std::fs::write(web.join("src/cart.ts"), "a\nb\nc\n").unwrap();
        git(&web, &["add", "-A"]);
        git(&web, &["commit", "-qm", "first"]);
        std::fs::write(web.join("src/cart.ts"), "a\nB\nc\n").unwrap();
        git(&web, &["commit", "-qam", "second"]);
        braid_ws::init_workspace(&root, 4, &home).unwrap();
        let token = braidd::token::load_or_create(&home).unwrap();
        let app = Arc::new(braidd::AppState::new(home, token.clone(), PORT, false));
        app.load_registry().await;
        let mut d = Daemon {
            app,
            token,
            ws: String::new(),
            repo: String::new(),
            web,
            _tmp: tmp,
        };
        let (_, list) = d.call("GET", "/v1/workspaces", None).await;
        d.ws = list[0]["id"].as_str().unwrap().to_string();
        d.repo = list[0]["repos"][0]["id"].as_str().unwrap().to_string();
        d
    }

    fn url(&self, rest: &str) -> String {
        format!("/v1/repos/{}/{}/{rest}", self.ws, self.repo)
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
        let bytes = axum::body::to_bytes(res.into_body(), 64 << 20)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned())),
        )
    }

    async fn get(&self, rest: &str) -> Value {
        let (status, v) = self.call("GET", &self.url(rest), None).await;
        assert_eq!(status, StatusCode::OK, "GET {rest}: {v}");
        v
    }

    async fn post(&self, rest: &str, body: Value) -> (StatusCode, Value) {
        self.call("POST", &self.url(rest), Some(body)).await
    }

    async fn ok(&self, rest: &str, body: Value) -> Value {
        let (status, v) = self.post(rest, body).await;
        assert_eq!(status, StatusCode::OK, "POST {rest}: {v}");
        v
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn reads_come_in_the_planned_shapes() {
    let d = Daemon::start().await;
    let state = d.get("state").await;
    assert_eq!(state["head"]["branch"], "main");
    assert_eq!(state["head"]["detached"], false);
    assert_eq!(state["op"], Value::Null);
    assert_eq!(state["counts"]["staged"], 0);

    let log = d.get("log?limit=10").await;
    let commits = log["commits"].as_array().unwrap();
    assert_eq!(commits.len(), 2);
    assert_eq!(commits[0]["subject"], "second");
    assert_eq!(commits[0]["refs"][0]["name"], "main");
    assert_eq!(commits[0]["ai"], false);
    assert_eq!(log["graph"].as_array().unwrap().len(), 2);
    assert_eq!(log["width"], 1);
    assert_eq!(log["more"], false);
    let sha = commits[0]["sha"].as_str().unwrap().to_string();
    // Searching drops the graph; a SHA prefix keeps it and names its commit.
    let found = d.get("log?q=second").await;
    assert_eq!(found["graph"], Value::Null);
    assert_eq!(found["commits"][0]["sha"], sha.as_str());
    let found = d.get(&format!("log?q={}", &sha[..8])).await;
    assert_eq!(found["graph"].as_array().unwrap().len(), 2);
    assert_eq!(found["found"], sha.as_str());

    assert_eq!(
        d.get("files?q=CART&limit=5").await,
        json!({ "files": ["src/cart.ts"] })
    );
    assert_eq!(d.get("files?q=nope").await, json!({ "files": [] }));

    let help = d.get("message").await;
    assert_eq!(
        help,
        json!({ "template": null, "recent": ["second", "first"] })
    );

    let detail = d.get(&format!("commit/{sha}")).await;
    assert_eq!(detail["subject"], "second");
    assert_eq!(detail["files"][0]["path"], "src/cart.ts");
    assert_eq!(detail["files"][0]["added"], 1);
    assert_eq!(detail["signature"]["status"], "none");
    assert_eq!(detail["authorship"]["unknown"], 1);
    let parent = detail["parents"][0].as_str().unwrap().to_string();
    let first = d.get(&format!("commit/{parent}")).await;
    assert_eq!(first["children"][0], sha.as_str());

    let diff = d.get(&format!("diff?from=commit&sha={sha}")).await;
    let hunk = &diff["files"][0]["hunks"][0];
    assert_eq!(hunk["lines"][1]["k"], "-");
    assert_eq!(hunk["lines"][1]["t"], "b");
    assert!(diff["files"][0]["key"].as_str().unwrap().len() == 16);

    let refs = d.get("refs").await;
    assert_eq!(refs["head"], "main");
    assert_eq!(refs["default_branch"], "main");
    assert_eq!(refs["branches"][0]["current"], true);
    assert_eq!(refs["worktrees"][0]["main"], true);
    assert_eq!(refs["worktrees"][0]["current"], true);

    let blame = d.get("blame?path=src/cart.ts").await;
    let lines = blame["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[1]["summary"], "second");
    assert_eq!(
        lines[1]["kind"], "unknown",
        "no record is never counted as human"
    );
    let history = d.get("history?path=src/cart.ts").await;
    assert_eq!(history["commits"].as_array().unwrap().len(), 2);
    assert_eq!(history["commits"][0]["path"], "src/cart.ts");
    let reflog = d.get("reflog").await;
    assert_eq!(reflog["entries"][0]["action"], "commit");

    let (status, body) = d
        .call(
            "GET",
            &d.url(&format!("blob?rev={sha}&path=src/cart.ts")),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, Value::String("a\nB\nc\n".into()));
    let (status, _) = d
        .call("GET", &d.url("blob?path=../../home/token"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = d
        .call("GET", &format!("/v1/repos/{}/nope/state", d.ws), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = d.call("GET", &d.url("state?wt=/tmp"), None).await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "only the repo's own worktrees"
    );
    let (status, _) = d
        .call("GET", &d.url("diff?from=commit&sha=--output=/tmp/x"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// The app reads a repo again after each change. If a read were a change
/// too, as Linux tells of every file git opens, it would never end.
#[tokio::test(flavor = "multi_thread")]
async fn reading_a_repo_is_not_a_change_to_it() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nB\nc\nd\n").unwrap();
    let mut events = d.app.repos.events.subscribe();
    // How many changes come before it has been quiet for a while.
    let mut settle = async || {
        let mut n = 0;
        let quiet = Duration::from_millis(1000);
        while let Ok(e) = tokio::time::timeout(quiet, events.recv()).await {
            n += usize::from(matches!(e, Ok(RepoEvent::Changed { .. })));
            assert!(n < 12, "the repo keeps changing by itself");
        }
        n
    };
    let read = async || {
        for what in [
            "state",
            "status",
            "refs",
            "log?limit=500",
            "diff?from=work",
            "diff?from=work&path=src/cart.ts",
            "blame?path=src/cart.ts",
        ] {
            d.get(what).await;
        }
    };
    settle().await;
    // A first slow status may have git note once what it found.
    read().await;
    settle().await;
    read().await;
    assert_eq!(settle().await, 0);

    std::fs::write(d.web.join("src/cart.ts"), "a\nB\nc\n").unwrap();
    assert!(
        settle().await > 0,
        "a save is one (does this machine tell?)"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_stage_commit_and_undo() {
    let d = Daemon::start().await;
    let mut events = d.app.repos.events.subscribe();
    std::fs::write(d.web.join("src/cart.ts"), "a\nB\nc\nd\ne\n").unwrap();
    let diff = d.get("diff?from=work&path=src/cart.ts").await;
    let file = &diff["files"][0];
    let key = file["key"].as_str().unwrap().to_string();
    let lines = file["hunks"][0]["lines"].as_array().unwrap();
    let d_line = lines.iter().position(|l| l["t"] == "d").unwrap();
    let staged = d
        .ok(
            "lines",
            json!({ "path": "src/cart.ts", "from": "work", "action": "stage", "key": key, "lines": [[0, d_line]] }),
        )
        .await;
    assert_eq!(staged["ok"], true);
    assert_eq!(git(&d.web, &["show", ":src/cart.ts"]), "a\nB\nc\nd");
    // The same selection again is stale now.
    let (status, v) = d
        .post(
            "lines",
            json!({ "path": "src/cart.ts", "from": "work", "action": "stage", "key": key, "lines": [[0, d_line]] }),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{v}");

    let state = d.get("state").await;
    assert_eq!(state["counts"]["staged"], 1);
    assert_eq!(state["counts"]["unstaged"], 1);

    let before = git(&d.web, &["rev-parse", "HEAD"]);
    let c = d.ok("commit", json!({ "message": "Add d" })).await;
    assert_eq!(c["ok"], true);
    let undo_id = c["undo"].as_str().unwrap().to_string();
    assert_eq!(git(&d.web, &["log", "-1", "--format=%s"]), "Add d");
    // Clients heard: an activity and a repo change.
    let mut saw_activity = false;
    let mut saw_change = false;
    while let Ok(e) = events.try_recv() {
        match e {
            RepoEvent::Activity(a) => saw_activity |= a.title == "Commit: Add d" && a.state == "ok",
            RepoEvent::Changed { repo, .. } => saw_change |= repo == d.repo,
        }
    }
    assert!(saw_activity && saw_change);

    let list = d.get("undo").await;
    assert_eq!(list[0]["id"], undo_id.as_str());
    assert_eq!(list[0]["available"], true);
    d.ok("undo", json!({ "id": undo_id })).await;
    assert_eq!(git(&d.web, &["rev-parse", "HEAD"]), before);
    assert_eq!(
        git(&d.web, &["show", ":src/cart.ts"]),
        "a\nB\nc\nd",
        "an undone commit's changes are staged again"
    );
    assert!(d.get("undo").await.as_array().unwrap().is_empty());

    let acts = d
        .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
        .await
        .1;
    let titles: Vec<&str> = acts
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["title"].as_str().unwrap())
        .collect();
    assert!(titles.contains(&"Undo: Commit: Add d"));
    let (status, _) = d.call("POST", "/v1/activity/nope/cancel", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn branches_merge_conflicts_and_resolution() {
    let d = Daemon::start().await;
    let (status, v) = d
        .post("branch/create", json!({ "name": "--force", "at": "HEAD" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let made = d
        .ok(
            "branch/create",
            json!({ "name": "feat/x", "at": "HEAD", "checkout": true }),
        )
        .await;
    assert!(made["undo"].is_string());
    std::fs::write(d.web.join("src/cart.ts"), "a\ntheirs\nc\n").unwrap();
    d.ok("stage", json!({ "all": true })).await;
    d.ok("commit", json!({ "message": "Theirs" })).await;
    d.ok("checkout", json!({ "rev": "main" })).await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nours\nc\n").unwrap();
    d.ok("stage", json!({ "paths": ["src/cart.ts"] })).await;
    d.ok("commit", json!({ "message": "Ours" })).await;

    let merged = d.ok("merge", json!({ "rev": "feat/x" })).await;
    assert_eq!(merged["ok"], false);
    assert_eq!(merged["conflicts"], json!(["src/cart.ts"]));
    let state = d.get("state").await;
    assert_eq!(state["op"]["kind"], "merge");
    assert_eq!(state["op"]["label"], "feat/x");
    assert_eq!(state["counts"]["conflicted"], 1);
    let c = d.get("conflict?path=src/cart.ts").await;
    assert_eq!(c["ours"], "a\nours\nc\n");
    assert_eq!(c["theirs"], "a\ntheirs\nc\n");
    assert_eq!(c["ours_label"], "main");
    assert_eq!(c["theirs_label"], "feat/x");
    d.ok(
        "resolve",
        json!({ "path": "src/cart.ts", "content": "a\nboth\nc\n" }),
    )
    .await;
    let done = d.ok("op", json!({ "action": "continue" })).await;
    assert_eq!(done["ok"], true);
    assert_eq!(d.get("state").await["op"], Value::Null);

    // Rename and delete, each undoable.
    let renamed = d
        .ok("branch/rename", json!({ "from": "feat/x", "to": "feat/y" }))
        .await;
    d.ok("undo", json!({ "id": renamed["undo"] })).await;
    assert!(git(&d.web, &["branch", "--list", "feat/x"]).contains("feat/x"));
    let deleted = d.ok("branch/delete", json!({ "names": ["feat/x"] })).await;
    d.ok("undo", json!({ "id": deleted["undo"] })).await;
    assert!(git(&d.web, &["branch", "--list", "feat/x"]).contains("feat/x"));
    // feat/x has new commits: undoing its creation would lose them.
    let (status, v) = d.post("undo", json!({ "id": made["undo"] })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains("changed since"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hard_reset_and_a_discard_come_back_with_undo() {
    let d = Daemon::start().await;
    let head = git(&d.web, &["rev-parse", "HEAD"]);
    std::fs::write(d.web.join("src/cart.ts"), "dirty\n").unwrap();
    let reset = d
        .ok("reset", json!({ "to": "HEAD~1", "mode": "hard" }))
        .await;
    assert_eq!(
        std::fs::read_to_string(d.web.join("src/cart.ts")).unwrap(),
        "a\nb\nc\n"
    );
    d.ok("undo", json!({ "id": reset["undo"] })).await;
    assert_eq!(git(&d.web, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        std::fs::read_to_string(d.web.join("src/cart.ts")).unwrap(),
        "dirty\n",
        "the uncommitted change a hard reset threw away is back"
    );

    std::fs::write(d.web.join("src/new.ts"), "new\n").unwrap();
    let gone = d
        .ok("discard", json!({ "paths": ["src/cart.ts", "src/new.ts"] }))
        .await;
    assert!(!d.web.join("src/new.ts").exists());
    d.ok("undo", json!({ "id": gone["undo"] })).await;
    assert_eq!(
        std::fs::read_to_string(d.web.join("src/new.ts")).unwrap(),
        "new\n"
    );
    assert_eq!(
        std::fs::read_to_string(d.web.join("src/cart.ts")).unwrap(),
        "dirty\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn remotes_push_with_progress_and_refuse_options() {
    let d = Daemon::start().await;
    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
    let url = bare.path().display().to_string();
    let (status, _) = d
        .post("remote/add", json!({ "name": "-x", "url": url }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = d
        .post(
            "remote/add",
            json!({ "name": "origin", "url": "--upload-pack=touch /tmp/x" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    d.ok("remote/add", json!({ "name": "origin", "url": url }))
        .await;
    let pushed = d
        .ok(
            "push",
            json!({ "remote": "origin", "branch": "main", "set_upstream": true }),
        )
        .await;
    assert_eq!(pushed["ok"], true);
    assert_eq!(
        git(bare.path(), &["rev-parse", "main"]),
        git(&d.web, &["rev-parse", "HEAD"])
    );
    let state = d.get("state").await;
    assert_eq!(state["upstream"]["name"], "origin/main");
    assert_eq!(state["upstream"]["ahead"], 0);
    let refs = d.get("refs").await;
    assert_eq!(refs["remotes"][0]["branches"][0]["full"], "origin/main");
    d.ok("fetch", json!({ "remote": "origin", "prune": true }))
        .await;
    let (status, v) = d
        .post("push", json!({ "remote": "nowhere", "branch": "main" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_clone_inside_the_workspace_joins_it() {
    let d = Daemon::start().await;
    let root = d.web.parent().unwrap().to_path_buf();
    let (status, v) = d
        .call(
            "POST",
            "/v1/clone",
            Some(json!({ "url": d.web.display().to_string(), "into": root.display().to_string(), "name": "copy", "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["added"], true);
    let (_, list) = d.call("GET", "/v1/workspaces", None).await;
    let names: Vec<&str> = list[0]["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"copy"), "{names:?}");
    let (status, _) = d
        .call(
            "POST",
            "/v1/clone",
            Some(json!({ "url": "x", "into": "relative/path" })),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Bodies as the Repository view sends them: nulls and empty strings for
/// fields left blank, plain-text patches, and line staging that names the
/// diff settings it was shown with.
#[tokio::test(flavor = "multi_thread")]
async fn bodies_as_the_ui_sends_them() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nB\nc\nd\n").unwrap();
    let stashed = d
        .ok(
            "stash/push",
            json!({ "message": null, "paths": null, "untracked": false, "keep_index": false }),
        )
        .await;
    assert_eq!(stashed["ok"], true);
    d.ok(
        "stash/apply",
        json!({ "index": 0, "pop": true, "reinstate_index": false }),
    )
    .await;

    // Picked files: those go, what else is staged stays.
    std::fs::write(d.web.join("new.txt"), "new\n").unwrap();
    std::fs::write(d.web.join("other.txt"), "staged\n").unwrap();
    d.ok("stage", json!({ "paths": ["other.txt"] })).await;
    d.ok(
        "stash/push",
        json!({ "message": "two files", "paths": ["src/cart.ts", "new.txt"], "untracked": true, "keep_index": false }),
    )
    .await;
    let left = d.get("status").await;
    assert_eq!(left["files"].as_array().unwrap().len(), 1, "{left}");
    let files = d.get("diff?from=stash&index=0").await;
    let mut names: Vec<&str> = files["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["path"].as_str().unwrap())
        .collect();
    names.sort_unstable();
    assert_eq!(names, ["new.txt", "src/cart.ts"]);
    d.ok(
        "stash/apply",
        json!({ "index": 0, "pop": true, "reinstate_index": true }),
    )
    .await;
    git(&d.web, &["rm", "-q", "--cached", "other.txt"]);
    std::fs::remove_file(d.web.join("other.txt")).unwrap();
    std::fs::remove_file(d.web.join("new.txt")).unwrap();

    let diff = d.get("diff?from=work&path=src/cart.ts&context=1").await;
    let key = diff["files"][0]["key"].as_str().unwrap().to_string();
    let (status, _) = d
        .post(
            "lines",
            json!({ "path": "src/cart.ts", "from": "work", "action": "stage", "key": key, "lines": [[0, 1]], "context": 1, "ws": "all" }),
        )
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let plus = diff["files"][0]["hunks"][0]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .position(|l| l["k"] == "+")
        .unwrap();
    d.ok(
        "lines",
        json!({ "path": "src/cart.ts", "from": "work", "action": "stage", "key": key, "lines": [[0, plus]], "context": 1, "ws": "none" }),
    )
    .await;

    let made = d
        .ok(
            "branch/create",
            json!({ "name": "from-blank", "at": "", "checkout": false }),
        )
        .await;
    assert_eq!(made["ok"], true);
    let sha = git(&d.web, &["rev-parse", "HEAD"]);
    let (status, text) = d
        .call("GET", &d.url(&format!("patch?from=commit&sha={sha}")), None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(text.as_str().unwrap().starts_with("From "), "{text}");
    let (status, v) = d
        .post(
            "pull",
            json!({ "remote": "", "branch": null, "rebase": false, "autostash": false }),
        )
        .await;
    // No upstream here, so git refuses; what matters is that a blank
    // remote reached git as "the upstream", not as a remote named "".
    assert_ne!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn git_flow_stats_prediction_and_line_history_routes() {
    let d = Daemon::start().await;
    assert_eq!(d.get("flow").await["initialized"], false);
    d.ok(
        "flow/init",
        json!({ "main": "main", "develop": "develop", "version_tag": "v" }),
    )
    .await;
    let flow = d.get("flow").await;
    assert_eq!(flow["initialized"], true);
    assert_eq!(flow["prefixes"]["feature"], "feature/");
    d.ok("flow/start", json!({ "kind": "feature", "name": "cart" }))
        .await;
    assert_eq!(d.get("flow").await["active"][0]["branch"], "feature/cart");
    std::fs::write(d.web.join("src/new.ts"), "x\n").unwrap();
    d.ok("stage", json!({ "all": true })).await;
    d.ok("commit", json!({ "message": "Add new" })).await;
    let done = d
        .ok("flow/finish", json!({ "kind": "feature", "name": "cart" }))
        .await;
    assert_eq!(done["ok"], true);
    assert_eq!(d.get("state").await["head"]["branch"], "develop");
    assert!(d.get("flow").await["active"].as_array().unwrap().is_empty());

    let stats = d.get("stats").await;
    assert_eq!(stats["commits"], 3);
    assert_eq!(stats["weekdays"].as_array().unwrap().len(), 7);
    assert_eq!(stats["hours"].as_array().unwrap().len(), 24);
    let stale = d.get("branches/stale?into=develop").await;
    assert_eq!(stale["merged"], json!(["main"]));
    let p = d.get("predict?op=merge&rev=main").await;
    assert_eq!(
        (p["supported"].clone(), p["clean"].clone()),
        (json!(true), json!(true))
    );
    let lines = d.get("history?path=src/cart.ts&lines=2,2").await;
    let subjects: Vec<&str> = lines["commits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["subject"].as_str().unwrap())
        .collect();
    assert_eq!(subjects, ["second", "first"]);
    let (status, _) = d
        .call("GET", &d.url("history?path=src/cart.ts&lines=x"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    std::fs::write(d.web.join("src/cart.ts"), "dirty\n").unwrap();
    d.ok("stash/push", json!({ "message": "wip" })).await;
    d.ok("stash/rename", json!({ "index": 0, "message": "renamed" }))
        .await;
    assert_eq!(d.get("refs").await["stashes"][0]["message"], "renamed");
    let (status, v) = d
        .post("external", json!({ "kind": "diff", "path": "src/cart.ts" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("diff.tool"));
    let lfs = d.get("lfs").await;
    assert!(lfs["installed"].is_boolean());
    let (status, _) = d.post("lfs", json!({ "action": "explode" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn custom_commands_run_only_when_trusted() {
    let d = Daemon::start().await;
    std::fs::write(
        d.app.home.join("commands.toml"),
        "[[command]]\nname = \"Say the branch\"\nrun = \"echo on ${branch}\"\n\n[[command]]\nname = \"Commit on the web\"\nurl = \"https://example.com/c/${sha}\"\non = \"commit\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(d.web.join(".braid")).unwrap();
    std::fs::write(
        d.web.join(".braid/commands.toml"),
        "[[command]]\nname = \"Repo thing\"\nrun = \"echo repo\"\n",
    )
    .unwrap();
    let list = d.get("commands").await;
    assert_eq!(list["user"].as_array().unwrap().len(), 2);
    assert_eq!(list["repo_trusted"], false);
    assert!(list["repo_text"].as_str().unwrap().contains("echo repo"));
    let say = list["user"][0]["id"].as_str().unwrap().to_string();
    let ran = d
        .ok("commands/run", json!({ "id": say, "source": "user" }))
        .await;
    assert!(ran["output"].as_str().unwrap().contains("on main"), "{ran}");
    let url = d
        .ok(
            "commands/run",
            json!({ "id": list["user"][1]["id"], "source": "user", "sha": "abc123" }),
        )
        .await;
    assert_eq!(url["url"], "https://example.com/c/abc123");

    let repo_cmd = list["repo"][0]["id"].clone();
    let (status, _) = d
        .post("commands/run", json!({ "id": repo_cmd, "source": "repo" }))
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "untrusted repo commands never run"
    );
    let (status, _) = d.post("commands/trust", json!({ "hash": "wrong" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    d.ok("commands/trust", json!({ "hash": list["repo_hash"] }))
        .await;
    let ran = d
        .ok("commands/run", json!({ "id": repo_cmd, "source": "repo" }))
        .await;
    assert!(ran["output"].as_str().unwrap().contains("repo"));
    // Any change to the file withdraws the trust.
    std::fs::write(
        d.web.join(".braid/commands.toml"),
        "[[command]]\nname = \"Repo thing\"\nrun = \"echo changed\"\n",
    )
    .unwrap();
    assert_eq!(d.get("commands").await["repo_trusted"], false);
    let (status, _) = d
        .post("commands/run", json!({ "id": repo_cmd, "source": "repo" }))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test(flavor = "multi_thread")]
async fn forge_ai_open_and_init_routes_refuse_plainly() {
    let d = Daemon::start().await;
    git(
        &d.web,
        &["remote", "add", "origin", "git@github.com:acme/web.git"],
    );
    let f = d.get("forge").await;
    assert_eq!(f["kind"], "github");
    assert_eq!(f["cli"], "gh");
    assert_eq!(f["web_url"], "https://github.com/acme/web");
    assert_eq!(
        f["links"][0]["url"],
        "https://github.com/acme/web/issues/$1"
    );
    assert_eq!(f["signed_in"], Value::Null, "no sign-in check unless asked");

    let (_, agents) = d.call("GET", "/v1/ai/agents", None).await;
    let ids: Vec<&str> = agents["agents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["claude", "codex"]);
    let (status, _) = d.post("ai/message", json!({ "agent": "gpt" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, v) = d.post("ai/message", json!({ "agent": "claude" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    assert!(v["error"].as_str().unwrap().contains("Stage"));

    let (status, _) = d
        .post("open", json!({ "what": "editor", "path": "../outside" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = d.post("open", json!({ "what": "explode" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let fresh = d.web.parent().unwrap().join("fresh");
    let (status, v) = d
        .call(
            "POST",
            "/v1/init",
            Some(json!({ "path": fresh.display().to_string(), "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["added"], true);
    assert!(fresh.join(".git").exists());
    let (status, _) = d
        .call(
            "POST",
            "/v1/init",
            Some(json!({ "path": fresh.display().to_string() })),
        )
        .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "already a repository"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn merges_collapse_and_templates_add_through_the_routes() {
    let d = Daemon::start().await;
    git(&d.web, &["checkout", "-q", "-b", "side"]);
    for i in 0..3 {
        std::fs::write(d.web.join(format!("src/s{i}.ts")), "x\n").unwrap();
        git(&d.web, &["add", "-A"]);
        git(&d.web, &["commit", "-qm", &format!("side {i}")]);
    }
    git(&d.web, &["checkout", "-q", "main"]);
    git(
        &d.web,
        &["merge", "-q", "--no-ff", "-m", "Merge side", "side"],
    );
    git(&d.web, &["branch", "-D", "side"]);
    let open = d.get("log?scope=head").await;
    assert_eq!(open["commits"].as_array().unwrap().len(), 6);
    assert_eq!(open["width"], 2);
    let merge = open["commits"][0]["sha"].as_str().unwrap().to_string();
    for q in [
        format!("log?scope=head&collapse={merge}"),
        "log?scope=head&collapse=all".to_string(),
    ] {
        let shut = d.get(&q).await;
        let commits = shut["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 3, "{q}");
        assert_eq!(commits[0]["collapsed"], 3);
        assert_eq!(
            commits[0]["parents"].as_array().unwrap().len(),
            2,
            "parents stay whole"
        );
        assert_eq!(shut["width"], 1, "the hidden side isn't drawn");
        assert_eq!(shut["graph"].as_array().unwrap().len(), 3);
    }
    std::fs::write(d.web.join("a.log"), "x").unwrap();
    let found = d.get("ignore/match?pattern=*.log").await;
    assert_eq!(
        found,
        json!({ "files": ["a.log"], "count": 1, "tracked": 0 })
    );
    let (status, v) = d
        .call("GET", &d.url("ignore/match?pattern=%23x"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let added = d
        .ok(
            "ignore",
            json!({ "pattern": "*.log", "where": "gitignore" }),
        )
        .await;
    assert!(d.web.join(".gitignore").exists());
    d.ok("undo", json!({ "id": added["undo"] })).await;
    assert!(!d.web.join(".gitignore").exists());
    std::fs::remove_file(d.web.join("a.log")).unwrap();

    let (_, t) = d.call("GET", &d.url("ignore/templates"), None).await;
    assert!(
        t["templates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["id"] == "rust")
    );
    let added = d.ok("ignore/template", json!({ "id": "rust" })).await;
    assert!(added["output"].as_str().unwrap().starts_with("Added"));
    assert!(
        std::fs::read_to_string(d.web.join(".gitignore"))
            .unwrap()
            .contains("target/")
    );
    d.ok("undo", json!({ "id": added["undo"] })).await;
    assert!(
        !d.web.join(".gitignore").exists()
            || !std::fs::read_to_string(d.web.join(".gitignore"))
                .unwrap()
                .contains("target/")
    );
}

/// Strings of a JSON array.
fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_log_says_exactly_which_commits_are_to_push_and_to_pull() {
    let d = Daemon::start().await;
    let log = d.get("log").await;
    assert_eq!(
        (&log["push"], &log["pull"]),
        (&json!([]), &json!([])),
        "nothing to compare with without an upstream"
    );

    let bare = tempfile::tempdir().unwrap();
    git(bare.path(), &["init", "-q", "--bare", "-b", "main"]);
    let url = bare.path().display().to_string();
    git(&d.web, &["remote", "add", "origin", &url]);
    // Upstream gets a commit HEAD lacks; HEAD gets one upstream lacks.
    std::fs::write(d.web.join("theirs.ts"), "t\n").unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "theirs"]);
    let theirs = git(&d.web, &["rev-parse", "HEAD"]);
    git(&d.web, &["push", "-q", "-u", "origin", "main"]);
    git(&d.web, &["reset", "-q", "--hard", "HEAD~1"]);
    std::fs::write(d.web.join("ours.ts"), "o\n").unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "ours"]);
    let ours = git(&d.web, &["rev-parse", "HEAD"]);

    let log = d.get("log").await;
    assert_eq!(strings(&log["push"]), std::slice::from_ref(&ours));
    assert_eq!(strings(&log["pull"]), std::slice::from_ref(&theirs));
    // The upstream's tip isn't in this list, yet the two older commits it
    // holds are still not "to push".
    let head = d.get("log?scope=head").await;
    assert_eq!(head["commits"].as_array().unwrap().len(), 3);
    assert_eq!(strings(&head["push"]), std::slice::from_ref(&ours));
    assert_eq!(head["pull"], json!([]));
    let found = d.get("log?q=second").await;
    assert_eq!(found["push"], json!([]), "an old commit found by search");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_renamed_file_diffs_against_its_old_path() {
    let d = Daemon::start().await;
    let text: String = (1..=30).map(|i| format!("line {i}\n")).collect();
    std::fs::write(d.web.join("src/old name.ts"), &text).unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "long file"]);
    git(&d.web, &["mv", "src/old name.ts", "src/new.ts"]);
    std::fs::write(
        d.web.join("src/new.ts"),
        text.replace("line 3\n", "line three\n")
            .replace("line 28\n", "line twenty-eight\n"),
    )
    .unwrap();
    git(&d.web, &["add", "-A"]);

    let status = d.get("status").await;
    assert_eq!(status["files"][0]["orig"], "src/old name.ts");
    let staged = d
        .get("diff?from=index&path=src/new.ts&orig=src/old%20name.ts&context=1")
        .await;
    assert_eq!(staged["files"].as_array().unwrap().len(), 1);
    let f = &staged["files"][0];
    assert_eq!(
        (&f["status"], &f["orig"]),
        (&json!("R"), &json!("src/old name.ts"))
    );
    assert_eq!(f["hunks"].as_array().unwrap().len(), 2, "two small edits");

    // One hunk of a staged rename can be taken back out of the index.
    let lines: Vec<Value> = f["hunks"][1]["lines"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .filter(|(_, l)| l["k"] != " ")
        .map(|(i, _)| json!([1, i]))
        .collect();
    d.ok(
        "lines",
        json!({ "path": "src/new.ts", "from": "index", "action": "unstage", "key": f["key"], "lines": lines, "context": 1, "ws": "none" }),
    )
    .await;
    let index = git(&d.web, &["show", ":src/new.ts"]);
    assert!(index.contains("line three") && index.contains("line 28"));

    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "rename"]);
    let sha = git(&d.web, &["rev-parse", "HEAD"]);
    let c = d
        .get(&format!(
            "diff?from=commit&sha={sha}&path=src/new.ts&orig=src/old%20name.ts"
        ))
        .await;
    assert_eq!(c["files"][0]["status"], "R");
    assert_eq!(c["files"][0]["hunks"].as_array().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_lists_its_files_against_the_parent_asked_for() {
    let d = Daemon::start().await;
    git(&d.web, &["checkout", "-q", "-b", "side"]);
    std::fs::write(d.web.join("side.ts"), "s\n").unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "side"]);
    git(&d.web, &["checkout", "-q", "main"]);
    std::fs::write(d.web.join("main.ts"), "m\n").unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "main"]);
    git(&d.web, &["merge", "-q", "--no-ff", "-m", "Merge", "side"]);
    let paths = |v: &Value| -> Vec<String> {
        v["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["path"].as_str().unwrap().to_string())
            .collect()
    };
    let sha = git(&d.web, &["rev-parse", "HEAD"]);
    assert_eq!(
        paths(&d.get(&format!("commit/{sha}")).await),
        ["side.ts"],
        "the first parent, unless asked"
    );
    let second = d.get(&format!("commit/{sha}?parent=2")).await;
    assert_eq!(paths(&second), ["main.ts"]);
    // Each listed file has a diff against that same parent.
    let diff = d
        .get(&format!("diff?from=commit&sha={sha}&parent=2&path=main.ts"))
        .await;
    assert_eq!(diff["files"][0]["status"], "A");
    let (status, _) = d
        .call("GET", &d.url(&format!("commit/{sha}?parent=3")), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// `~/…` for a folder, without writing to the person's home folder: up
/// from home to the root, then down.
fn from_home(path: &Path) -> String {
    let home = std::fs::canonicalize(std::env::var("HOME").unwrap()).unwrap();
    let up = "../".repeat(home.components().count() - 1);
    format!(
        "~/{up}{}",
        path.display().to_string().trim_start_matches('/')
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn create_and_clone_take_a_path_from_home() {
    let d = Daemon::start().await;
    let root = d.web.parent().unwrap().to_path_buf();
    let fresh = root.join("fresh");
    let (status, v) = d
        .call(
            "POST",
            "/v1/init",
            Some(json!({ "path": from_home(&fresh), "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["path"], fresh.display().to_string(), "said plainly");
    assert_eq!(v["added"], true);
    let (status, v) = d
        .call(
            "POST",
            "/v1/clone",
            Some(json!({ "url": d.web.display().to_string(), "into": from_home(&root), "name": "copy", "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["path"], root.join("copy").display().to_string());
    let (status, v) = d
        .call("POST", "/v1/init", Some(json!({ "path": "fresh2" })))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v["error"].as_str().unwrap().contains('~'), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_repo_of_the_workspace_reports_its_branch_and_changes() {
    let d = Daemon::start().await;
    let api = d.web.parent().unwrap().join("api");
    let (status, v) = d
        .call(
            "POST",
            "/v1/init",
            Some(json!({ "path": api.display().to_string(), "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    pin(&api);
    std::fs::write(api.join("a.txt"), "a\n").unwrap();
    git(&api, &["add", "-A"]);
    git(&api, &["commit", "-qm", "first"]);
    git(&api, &["checkout", "-q", "-b", "feat/tabs"]);
    std::fs::write(api.join("a.txt"), "b\n").unwrap();
    std::fs::write(api.join("new.txt"), "n\n").unwrap();

    // Read from git now, whatever the map last knew.
    let (status, all) = d.call("GET", &format!("/v1/repos/{}", d.ws), None).await;
    assert_eq!(status, StatusCode::OK, "{all}");
    let repos = all["repos"].as_array().unwrap();
    assert_eq!(repos.len(), 2);
    let named = |n: &str| repos.iter().find(|r| r["name"] == n).unwrap();
    assert_eq!(named("api")["branch"], "feat/tabs");
    assert_eq!(named("api")["changed"], 2);
    assert_eq!(named("web")["branch"], "main");
    assert_eq!(named("web")["changed"], 0);

    let id = named("api")["id"].as_str().unwrap().to_string();
    git(&api, &["checkout", "-q", "-f", "-b", "other"]);
    let (_, one) = d
        .call("GET", &format!("/v1/repos/{}?repo={id}", d.ws), None)
        .await;
    assert_eq!(one["repos"].as_array().unwrap().len(), 1);
    assert_eq!(one["repos"][0]["branch"], "other");
    assert_eq!(one["repos"][0]["changed"], 1);
    let (status, _) = d.call("GET", "/v1/repos/nope", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

/// The activity panel's rows, oldest first: title, state and commands.
async fn activities(d: &Daemon) -> Vec<(String, String, String)> {
    let (_, acts) = d
        .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
        .await;
    acts.as_array()
        .unwrap()
        .iter()
        .rev()
        .map(|a| {
            let s = |k: &str| a[k].as_str().unwrap().to_string();
            (s("title"), s("state"), s("command"))
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn activities_show_the_commands_that_ran() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nsomething else\nc\n").unwrap();
    d.ok("stage", json!({ "paths": ["src/cart.ts"] })).await;
    d.ok("commit", json!({ "message": "Say B" })).await;
    d.ok(
        "branch/create",
        json!({ "name": "feat/x", "at": "HEAD", "checkout": true }),
    )
    .await;
    let (status, _) = d.post("merge", json!({ "rev": "no such branch" })).await;
    assert_ne!(status, StatusCode::OK);
    d.ok("ignore", json!({ "pattern": "dist/" })).await;
    let from = d.web.display().to_string();
    let (status, v) = d
        .call(
            "POST",
            "/v1/clone",
            Some(json!({ "url": from, "into": d.web.parent().unwrap().display().to_string(), "name": "copy", "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let new = d.web.parent().unwrap().join("fresh");
    let (status, v) = d
        .call(
            "POST",
            "/v1/init",
            Some(json!({ "path": new.display().to_string(), "ws": d.ws })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");

    let seen = activities(&d).await;
    let commands: Vec<&str> = seen.iter().map(|a| a.2.as_str()).collect();
    assert_eq!(commands[0], "git add -A -- src/cart.ts");
    assert!(commands[1].starts_with("git commit "), "{}", commands[1]);
    assert_eq!(
        commands[2],
        format!("git switch --no-track -c feat/x {}", v_sha(&d))
    );
    assert_eq!(
        (seen[3].1.as_str(), commands[3]),
        ("failed", ""),
        "nothing ran"
    );
    assert_eq!(commands[4], "edit .gitignore");
    assert_eq!(commands[5], format!("git clone --progress -- {from} copy"));
    assert_eq!(
        seen[6].0,
        format!("Create a repository in {}", new.display())
    );
    assert_eq!((seen[6].1.as_str(), commands[6]), ("ok", "git init -q"));
}

fn v_sha(d: &Daemon) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(&d.web)
        .args(["rev-parse", "feat/x"])
        .output()
        .unwrap();
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_graph_leaves_out_hidden_refs_and_shows_only_picked_ones() {
    let d = Daemon::start().await;
    let commit = |branch: &str, from: &str, subject: &str| {
        git(&d.web, &["checkout", "-q", "-B", branch, from]);
        git(&d.web, &["commit", "-q", "--allow-empty", "-m", subject]);
    };
    commit("feat/one", "main", "one");
    // A comma is allowed in a ref's name.
    commit("feat/two,2", "main", "two");
    commit("tmp", "main", "theirs");
    git(&d.web, &["update-ref", "refs/remotes/origin/main", "tmp"]);
    git(
        &d.web,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    commit("tmp", "main", "tagged");
    git(&d.web, &["tag", "v1", "tmp"]);
    git(&d.web, &["checkout", "-q", "main"]);
    git(&d.web, &["branch", "-qD", "tmp"]);

    let subjects = |log: &Value| -> Vec<String> {
        let mut s: Vec<String> = log["commits"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["subject"].as_str().unwrap().to_string())
            .collect();
        s.sort();
        s
    };
    let labels = |log: &Value| -> Vec<String> {
        log["commits"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|c| c["refs"].as_array().unwrap())
            .map(|r| r["name"].as_str().unwrap().to_string())
            .collect()
    };
    let all = subjects(&d.get("log").await);
    let without = |gone: &[&str]| -> Vec<String> {
        all.iter()
            .filter(|s| !gone.contains(&s.as_str()))
            .cloned()
            .collect()
    };
    assert!(without(&["one", "two", "theirs", "tagged"]).len() + 4 == all.len());

    let log = d.get("log?hide=refs/heads/feat/one%20refs/tags/v1").await;
    assert_eq!(subjects(&log), without(&["one", "tagged"]));
    // origin/HEAD is another name for origin/main, not a way around it.
    let log = d.get("log?hide=refs/remotes/origin/main").await;
    assert_eq!(subjects(&log), without(&["theirs"]));
    let log = d.get("log?hide=refs/remotes/origin/*").await;
    assert_eq!(subjects(&log), without(&["theirs"]));
    // A hidden ref whose commit is still listed loses its label, except the
    // branch that is checked out.
    git(&d.web, &["branch", "same"]);
    let log = d.get("log?hide=refs/heads/same%20refs/heads/main").await;
    assert_eq!(subjects(&log), all);
    let names = labels(&log);
    assert!(
        names.contains(&"main".into()) && !names.contains(&"same".into()),
        "{names:?}"
    );

    let log = d
        .get("log?scope=refs&refs=refs/heads/feat/one%20refs/heads/feat/two,2%20refs/heads/gone")
        .await;
    assert_eq!(subjects(&log), without(&["theirs", "tagged"]));

    let (status, v) = d.call("GET", &d.url("log?hide=--all"), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn stashes_are_rows_in_the_graph_without_their_inner_commits() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nfirst\nc\n").unwrap();
    d.ok("stash/push", json!({ "message": "First idea" })).await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nsecond\nc\n").unwrap();
    std::fs::write(d.web.join("notes.txt"), "new\n").unwrap();
    d.ok(
        "stash/push",
        json!({ "message": "Second idea", "untracked": true }),
    )
    .await;
    let log = d.get("log").await;
    let commits = log["commits"].as_array().unwrap();
    let base = d.get("state").await["head"]["sha"].clone();
    let rows: Vec<(String, Vec<&str>)> = commits
        .iter()
        .filter(|c| c["parents"] == json!([base]) && c["refs"][0]["kind"] == "stash")
        .map(|c| {
            let names = c["refs"].as_array().unwrap();
            (
                c["subject"].as_str().unwrap().to_string(),
                names.iter().map(|r| r["name"].as_str().unwrap()).collect(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("On main: Second idea".to_string(), vec!["stash@{0}"]),
            ("On main: First idea".to_string(), vec!["stash@{1}"]),
        ]
    );
    let subject = |c: &Value| c["subject"].as_str().unwrap().to_string();
    assert!(
        !commits
            .iter()
            .map(subject)
            .any(|s| s.starts_with("index on") || s.starts_with("untracked files on")),
        "{commits:#?}"
    );
    assert_eq!(commits.len(), log["graph"].as_array().unwrap().len());
    let plain = d.get("log?hide=refs/stash").await;
    assert_eq!(
        plain["commits"].as_array().unwrap().len(),
        commits.len() - 2
    );

    // The page is as long as asked, inner commits or not.
    let page = d.get("log?limit=2&order=date").await;
    assert_eq!(page["commits"].as_array().unwrap().len(), 2);
    assert_eq!(page["more"], commits.len() > 2);
    // A search finds the stash, never the commits inside it.
    let found = d.get("log?q=index%20on").await;
    assert_eq!(found["commits"].as_array().unwrap().len(), 0);
    let found = d.get("log?q=second%20idea").await;
    assert_eq!(found["commits"][0]["refs"][0]["name"], "stash@{0}");
    // Picked alone, or left out by picking a branch.
    let only = d
        .get("log?scope=refs&refs=refs/stash%20refs/heads/main")
        .await;
    assert_eq!(only["commits"].as_array().unwrap().len(), commits.len());
    let main = d.get("log?scope=refs&refs=refs/heads/main").await;
    assert_eq!(main["commits"].as_array().unwrap().len(), commits.len() - 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ref_compares_with_head_and_with_the_files_on_disk() {
    let d = Daemon::start().await;
    git(&d.web, &["tag", "v1"]);
    git(&d.web, &["checkout", "-q", "-b", "feat/x"]);
    std::fs::write(d.web.join("src/cart.ts"), "committed\n").unwrap();
    git(&d.web, &["commit", "-qam", "on the branch"]);
    let c = d.get("compare?from=refs/tags/v1&to=HEAD").await;
    assert_eq!(
        (c["only_from"].clone(), c["only_to"].clone()),
        (json!(0), json!(1))
    );
    assert_eq!(c["to"], d.get("state").await["head"]["sha"]);

    // Staged, edited since, renamed and new: all of it, once per file.
    std::fs::write(d.web.join("src/cart.ts"), "staged\n").unwrap();
    git(&d.web, &["add", "src/cart.ts"]);
    std::fs::write(d.web.join("src/cart.ts"), "on disk\n").unwrap();
    std::fs::write(d.web.join("new file.txt"), "one\ntwo\n").unwrap();
    let before = std::fs::read(d.web.join(".git/index")).unwrap();
    let diff = d.get("diff?from=tree&base=refs/tags/v1").await;
    assert_eq!(std::fs::read(d.web.join(".git/index")).unwrap(), before);
    let files = diff["files"].as_array().unwrap();
    let file = |p: &str| files.iter().find(|f| f["path"] == p).unwrap();
    assert_eq!(files.len(), 2, "{files:#?}");
    let added = |f: &Value| -> Vec<String> {
        f["hunks"][0]["lines"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["k"] == "+")
            .map(|l| l["t"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(added(file("src/cart.ts")), ["on disk"]);
    assert_eq!(file("new file.txt")["status"], "A");
    assert_eq!(added(file("new file.txt")), ["one", "two"]);
    let status = d.get("status").await;
    assert_eq!(
        status["files"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "new file.txt")
            .unwrap()["work"],
        "?",
        "comparing adds nothing"
    );
    let (status, _) = d.call("GET", &d.url("diff?from=tree"), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// `n` empty commits on `main`, fast: `old 0` is the first.
fn many_commits(dir: &Path, n: usize) {
    let mut input = String::new();
    for i in 0..n {
        let subject = format!("old {i}");
        input.push_str(&format!(
            "commit refs/heads/main\ncommitter Test <test@example.com> {} +0000\ndata {}\n{subject}\n",
            1_600_000_000 + i * 60,
            subject.len(),
        ));
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["fast-import", "--quiet", "--force"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), input.as_bytes()).unwrap();
    assert!(child.wait().unwrap().success());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sha_finds_its_commit_however_old() {
    let d = Daemon::start().await;
    many_commits(&d.web, 6000);
    let sha = |rev: &str| -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&d.web)
            .args(["rev-parse", rev])
            .output()
            .unwrap();
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    };
    let place = |log: &Value, want: &str| -> Option<usize> {
        log["commits"]
            .as_array()
            .unwrap()
            .iter()
            .position(|c| c["sha"] == want)
    };
    // Past the first page: the list reaches down to it, whole and in order.
    let near = sha("main~900");
    let log = d.get(&format!("log?limit=500&q={}", &near[..12])).await;
    assert_eq!(log["found"], json!(near));
    assert_eq!(
        (log["skip"].clone(), place(&log, &near)),
        (json!(0), Some(900))
    );
    assert_eq!(log["commits"][899]["parents"][0], json!(near));
    assert_eq!(
        log["commits"].as_array().unwrap().len(),
        log["graph"].as_array().unwrap().len()
    );
    assert_eq!(log["more"], true);
    // Past what one answer holds: it starts a little above the commit.
    let far = sha("main~5800");
    let log = d.get(&format!("log?limit=500&author=nobody&q={far}")).await;
    assert_eq!(
        log["found"],
        json!(far),
        "a SHA wins over the other filters"
    );
    assert_eq!(
        (log["skip"].clone(), place(&log, &far)),
        (json!(5750), Some(50))
    );
    assert_eq!(
        (log["width"].clone(), log["more"].clone()),
        (json!(1), json!(false))
    );
    assert_eq!(
        log["commits"].as_array().unwrap().last().unwrap()["subject"],
        "old 0"
    );
    // `at` asks for the same, for "Show the commit" elsewhere.
    let log = d.get(&format!("log?at={far}")).await;
    assert_eq!(
        (log["found"].clone(), log["skip"].clone()),
        (json!(far), json!(5750))
    );

    // One no ref reaches is listed too.
    git(&d.web, &["checkout", "-q", "--detach", "main"]);
    git(&d.web, &["commit", "-q", "--allow-empty", "-m", "lost"]);
    let lost = sha("HEAD");
    git(&d.web, &["checkout", "-q", "main"]);
    let log = d.get("log").await;
    assert_eq!(place(&log, &lost), None);
    let log = d.get(&format!("log?q={lost}")).await;
    assert!(place(&log, &lost).is_some());

    // A word is text first, and a SHA nobody has is text only.
    git(
        &d.web,
        &["commit", "-q", "--allow-empty", "-m", "added a thing"],
    );
    let log = d.get("log?q=added").await;
    assert_eq!(
        (log["found"].clone(), log["graph"].clone()),
        (Value::Null, Value::Null)
    );
    assert!(
        log["commits"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["subject"] == "added a thing")
    );
    let log = d.get("log?q=0123456789abcdef").await;
    assert_eq!(log["commits"].as_array().unwrap().len(), 0);
}

/// `text` in `path` as an agent's tool call leaves it: on disk and, with
/// the lines it inserted, in the ledger.
fn agent_writes(d: &Daemon, ledger: &braid_prov::Ledger, path: &str, text: &str) {
    let file = d.web.join(path);
    let before = std::fs::read_to_string(&file).unwrap_or_default();
    std::fs::write(&file, text).unwrap();
    let (inserted, removed) = braid_prov::inserted_lines(&before, text);
    ledger
        .record(&braid_prov::Capture {
            session: braid_prov::SessionInfo {
                key: braid_prov::session_key("claude", "one"),
                agent: braid_prov::AgentId::new("claude", "one", "test-model"),
                braid_session: None,
            },
            worktree: d.web.clone(),
            path: path.to_string(),
            inserted,
            removed,
        })
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_says_who_wrote_the_lines_it_adds() {
    let d = Daemon::start().await;
    let repo = braid_git::Repo::open(&d.web).unwrap();
    let ledger = braid_prov::Ledger::open_in(&d.web.join("../../home")).unwrap();
    let written = "export const total = (cart) => cart.length;\nexport const empty = [];\n";
    agent_writes(&d, &ledger, "src/pay.ts", written);
    // The person rewords one of its lines and adds one of their own, which
    // nothing vouches for.
    std::fs::write(
        d.web.join("src/pay.ts"),
        "export const total = (cart) => cart.size;\nexport const empty = [];\nlet mine = 1;\n",
    )
    .unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "pay"]);
    braid_prov::seal(
        Some(&ledger),
        &repo,
        "HEAD",
        &[],
        braid_prov::seal::Sources::Certain,
    )
    .unwrap();
    let who = d.get("commit/HEAD").await["authorship"].clone();
    assert_eq!(
        who,
        json!({ "ai": 1, "mixed": 1, "human": 0, "unknown": 1, "agents": ["Claude Code"],
                "people": [], "sessions": 1, "grade": "A" })
    );

    // Without a note every line is unknown, never human.
    let who = d.get("commit/HEAD~1").await["authorship"].clone();
    assert_eq!(
        (
            who["unknown"].clone(),
            who["human"].clone(),
            who["grade"].clone()
        ),
        (json!(1), json!(0), Value::Null)
    );

    // A commit that only deletes adds no lines to speak of, and a merge
    // leaves its branch's lines to the branch's commits.
    std::fs::write(d.web.join("src/cart.ts"), "a\nc\n").unwrap();
    git(&d.web, &["commit", "-qam", "less"]);
    assert_eq!(d.get("commit/HEAD").await["authorship"], Value::Null);
    git(&d.web, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    std::fs::write(d.web.join("side.ts"), "s\n").unwrap();
    git(&d.web, &["add", "-A"]);
    git(&d.web, &["commit", "-qm", "side"]);
    git(&d.web, &["merge", "-q", "--no-edit", "main"]);
    assert_eq!(d.get("commit/HEAD").await["authorship"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn line_ends_survive_the_diff_and_line_staging() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\r\nB\nc\r\n").unwrap();
    let diff = d.get("diff?from=work&path=src/cart.ts").await;
    let file = &diff["files"][0];
    let lines = file["hunks"][0]["lines"].as_array().unwrap();
    let at = |t: &str| {
        lines
            .iter()
            .position(|l| l["k"] == "+" && l["t"] == t)
            .unwrap()
    };
    d.ok(
        "lines",
        json!({ "path": "src/cart.ts", "from": "work", "action": "stage", "key": file["key"],
                "lines": [[0, at("a\r") - 1], [0, at("a\r")]], "context": 3, "ws": "none" }),
    )
    .await;
    assert_eq!(
        git(&d.web, &["cat-file", "-p", ":src/cart.ts"]),
        "a\r\nB\nc"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_editor_is_a_setting_then_what_git_uses() {
    let d = Daemon::start().await;
    git(&d.web, &["config", "core.editor", "vim"]);
    let v = d.get("editor").await;
    assert_eq!(v["setting"], Value::Null);
    let ids: Vec<&str> = v["editors"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["id"].as_str())
        .collect();
    assert!(ids.contains(&"code") && ids.contains(&"zed"), "{ids:?}");

    // Only an editor Braid knows can be set from the app; never a program.
    let (status, _) = d.post("editor", json!({ "editor": "/tmp/anything" })).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let v = d.ok("editor", json!({ "editor": "zed" })).await;
    assert_eq!(v["setting"], "zed");
    let file = v["file"].as_str().unwrap().to_string();
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "editor = \"zed\"\n"
    );

    // A command of one's own, written by hand, is what `open` runs.
    let out = d.web.join("../opened");
    let script = d.web.join("../ed.sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\nprintf '%s|' \"$@\" > '{}'\n", out.display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let command = format!("'{}' --line={{line}} {{file}}", script.display());
    std::fs::write(&file, format!("editor = {}\n", json!(command))).unwrap();
    let r = d
        .ok(
            "open",
            json!({ "what": "editor", "path": "src/cart.ts", "line": 2 }),
        )
        .await;
    assert_eq!(r["ok"], true);
    let want = format!("--line=2|{}|", d.web.join("src/cart.ts").display());
    let mut got = String::new();
    for _ in 0..100 {
        got = std::fs::read_to_string(&out).unwrap_or_default();
        if got == want {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(got, want);
    assert_eq!(d.get("editor").await["uses"]["why"], "setting");

    // A settings file that can't be read is said, not ignored.
    std::fs::write(&file, "editor = \n").unwrap();
    let (status, v) = d
        .post("open", json!({ "what": "editor", "path": "src/cart.ts" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v.to_string().contains("settings.toml"), "{v}");
    assert!(
        d.get("editor").await["problem"]
            .as_str()
            .unwrap()
            .contains("settings.toml")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_patch_is_copied_saved_checked_applied_and_undone() {
    let d = Daemon::start().await;
    std::fs::write(d.web.join("src/cart.ts"), "a\nB\nc\nd\n").unwrap();
    std::fs::write(d.web.join("new one.ts"), "n\n").unwrap();

    // As the UI asks: local changes, one file of them, a commit's file.
    let all = d.get("patch?from=tree&base=HEAD").await;
    let all = all.as_str().unwrap();
    assert!(
        all.contains("+d") && all.contains("+++ b/new one.ts"),
        "{all}"
    );
    let one = d
        .get("patch?from=work&paths=%5B%22new%20one.ts%22%5D")
        .await;
    assert!(!one.as_str().unwrap().contains("cart.ts"));
    let commit = d
        .get("patch?from=commit&sha=HEAD&parent=1&paths=%5B%22src%2Fcart.ts%22%5D")
        .await;
    assert!(commit.as_str().unwrap().contains("Subject: [PATCH] second"));
    let (status, v) = d.call("GET", &d.url("patch?from=index"), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // Saved to a new file, never over one, and never as anything else.
    let to = d.web.join("../local.patch").display().to_string();
    let save = json!({ "from": "tree", "base": "HEAD", "paths": [], "to": to });
    assert_eq!(d.ok("patch/save", save.clone()).await["bytes"], all.len());
    assert_eq!(std::fs::read_to_string(&to).unwrap(), all);
    let (status, v) = d.post("patch/save", save).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(v.to_string().contains("exists already"), "{v}");
    let rc = json!({ "from": "tree", "base": "HEAD", "paths": [], "to": d.web.join("../.zshrc") });
    assert_eq!(
        d.post("patch/save", rc).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // Here already; then, on a clean checkout, it fits and goes in.
    let check = d.ok("patch/check", json!({ "patch": all })).await;
    assert_eq!(check["here"], true, "{check}");
    git(&d.web, &["checkout", "-q", "."]);
    std::fs::remove_file(d.web.join("new one.ts")).unwrap();
    let check = d.ok("patch/check", json!({ "patch": all })).await;
    assert_eq!(
        (&check["problem"], &check["here"]),
        (&Value::Null, &json!(false))
    );
    assert_eq!(
        check["files"],
        json!([
            { "path": "new one.ts", "added": 1, "removed": 0 },
            { "path": "src/cart.ts", "added": 1, "removed": 0 },
        ])
    );
    assert_eq!(
        git(&d.web, &["status", "--porcelain"]),
        "",
        "a check changes nothing"
    );
    let r = d.ok("patch/apply", json!({ "patch": all })).await;
    let undo = r["undo"].as_str().unwrap().to_string();
    let read = |p: &str| std::fs::read_to_string(d.web.join(p)).ok();
    assert_eq!(
        (
            read("new one.ts").as_deref(),
            read("src/cart.ts").as_deref()
        ),
        (Some("n\n"), Some("a\nB\nc\nd\n"))
    );
    d.ok("undo", json!({ "id": undo })).await;
    assert_eq!(
        (read("new one.ts"), read("src/cart.ts").as_deref()),
        (None, Some("a\nB\nc\n"))
    );

    // Bytes that aren't UTF-8 travel as base64: "caf\xe9\n" here.
    let latin = "ZGlmZiAtLWdpdCBhL2wudHh0IGIvbC50eHQKbmV3IGZpbGUgbW9kZSAxMDA2NDQKLS0tIC9kZXYvbnVsbAorKysgYi9sLnR4dApAQCAtMCwwICsxIEBACitjYWbpCg==";
    d.ok("patch/apply", json!({ "base64": latin })).await;
    assert_eq!(std::fs::read(d.web.join("l.txt")).unwrap(), b"caf\xe9\n");
    for bad in [
        json!({ "patch": "hello" }),
        json!({ "patch": " \n" }),
        json!({}),
    ] {
        assert_eq!(
            d.post("patch/check", bad).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }
}

/// The counts of a `map` answer, by name.
async fn on_map(d: &Daemon, rest: &str) -> (Value, Vec<(String, u64, u64)>) {
    let v = d.get(&format!("map?{rest}")).await;
    let h = d.app.find(&d.ws).await.unwrap();
    let inner = h.lock();
    let mut named: Vec<(String, u64, u64)> = v["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            let id = n[0].as_str().unwrap().parse().unwrap();
            let name = inner.graph().node(id).unwrap().name.clone();
            (name, n[1].as_u64().unwrap(), n[2].as_u64().unwrap())
        })
        .collect();
    named.sort();
    drop(inner);
    (v, named)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_or_a_branch_shows_on_the_map() {
    let d = Daemon::start().await;
    let web = &d.web;
    git(web, &["switch", "-qc", "feat/pay"]);
    std::fs::create_dir_all(web.join("lib/deep")).unwrap();
    std::fs::write(web.join("lib/deep/pay.ts"), "1\n2\n3\n4\n5\n6\n").unwrap();
    std::fs::write(web.join("lib/old.ts"), "x\ny\nz\nw\n").unwrap();
    std::fs::write(web.join("lib/logo.png"), b"\x89PNG\0\0").unwrap();
    git(web, &["add", "-A"]);
    git(web, &["commit", "-qm", "pay"]);
    let pay = git(web, &["rev-parse", "HEAD"]);
    git(web, &["mv", "lib/old.ts", "src/moved.ts"]);
    std::fs::write(web.join("src/cart.ts"), "a\nB\nc\nd\n").unwrap();
    git(web, &["commit", "-qam", "move"]);
    // main went on: not part of what the branch changed.
    git(web, &["switch", "-q", "main"]);
    std::fs::write(web.join("main.ts"), "m\n").unwrap();
    git(web, &["add", "-A"]);
    git(web, &["commit", "-qm", "main goes on"]);
    git(web, &["switch", "-q", "feat/pay"]);
    d.app.refresh_all().await;
    let rects = |d: &Daemon| {
        let app = d.app.clone();
        let ws = d.ws.clone();
        async move {
            let h = app.find(&ws).await.unwrap();
            let inner = h.lock();
            let mut all: Vec<String> = inner
                .graph()
                .nodes()
                .map(|n| format!("{} {:?}", n.id, inner.wire(n.id).unwrap().rect))
                .collect();
            all.sort();
            all
        }
    };
    let before = rects(&d).await;

    // The commit: a file since renamed is found, a binary one counts as a
    // changed file, and folders sum up what they hold.
    let (v, named) = on_map(&d, &format!("from=commit&sha={pay}")).await;
    assert_eq!(
        (v["lines"].as_u64(), v["files"].as_u64()),
        (Some(10), Some(3))
    );
    assert_eq!(
        (v["gone_count"].as_u64(), &v["against"]),
        (Some(0), &Value::Null)
    );
    let get = |name: &str| named.iter().find(|n| n.0 == name).map(|n| (n.1, n.2));
    assert_eq!(get("pay.ts"), Some((6, 1)));
    assert_eq!(get("moved.ts"), Some((4, 1)), "renamed since");
    assert_eq!(get("logo.png"), Some((0, 1)));
    assert_eq!(get("lib"), Some((6, 2)));
    assert_eq!(get("web"), Some((10, 3)));
    assert_eq!(get("acme"), Some((10, 3)));
    assert_eq!(get("cart.ts"), None);

    // The branch, since it left main.
    let (v, named) = on_map(&d, "from=branch&sha=feat/pay").await;
    assert_eq!(
        (&v["against"], v["files"].as_u64()),
        (&json!("main"), Some(4))
    );
    let get = |name: &str| named.iter().find(|n| n.0 == name).map(|n| (n.1, n.2));
    assert_eq!((get("cart.ts"), get("main.ts")), (Some((1, 1)), None));
    let (status, e) = d
        .call("GET", &d.url("map?from=branch&sha=refs/heads/main"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    // origin's main went further than the one here, and the branch took it
    // in: not what the branch changed.
    git(web, &["merge", "-q", "--no-edit", "main"]);
    git(web, &["update-ref", "refs/remotes/origin/main", "main"]);
    git(web, &["update-ref", "refs/heads/main", "main~1"]);
    let (v, _) = on_map(&d, "from=branch&sha=refs/heads/feat/pay").await;
    assert_eq!(v["files"].as_u64(), Some(4));
    git(
        web,
        &["update-ref", "refs/heads/main", "refs/remotes/origin/main"],
    );
    git(web, &["reset", "-q", "--hard", "HEAD^"]);
    d.app.refresh_all().await;

    assert_eq!(rects(&d).await, before, "the map never moves");

    // A range the other way round, with a file that isn't here at all.
    let (v, named) = on_map(&d, "from=range&base=feat/pay&sha=main").await;
    assert_eq!(v["gone"], json!(["main.ts"]));
    assert!(named.iter().any(|n| n.0 == "moved.ts"), "{named:?}");
    // Files on disk, a new one too, once the map has it.
    std::fs::write(web.join("new.ts"), "n\n").unwrap();
    d.app.refresh_all().await;
    let (v, named) = on_map(&d, "from=tree&base=HEAD").await;
    assert_eq!(
        (v["lines"].as_u64(), named.iter().any(|n| n.0 == "new.ts")),
        (Some(1), true)
    );
    std::fs::remove_file(web.join("new.ts")).unwrap();
    d.app.refresh_all().await;
    assert_eq!(rects(&d).await.len(), before.len());

    let (status, _) = d
        .call("GET", &d.url("map?from=commit&sha=nope"), None)
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}
