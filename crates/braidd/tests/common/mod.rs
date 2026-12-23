//! A workspace with one real repo and the daemon's router in-process, for
//! the git client's route tests. No socket, so it runs anywhere.

#![allow(clippy::unwrap_used, dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

const PORT: u16 = 7471;

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_EDITOR", "true")
        .output()
        .unwrap()
}

/// Runs git as a person's own terminal would, outside Braid.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = run(dir, args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// [`git`] where stopping on conflicts is expected.
pub fn git_stops(dir: &Path, args: &[&str]) {
    let out = run(dir, args);
    assert!(!out.status.success(), "git {args:?} should have stopped");
}

/// Local config wins over whatever the machine's global config says.
pub fn pin(dir: &Path) {
    for (k, v) in [
        ("user.name", "Test"),
        ("user.email", "test@example.com"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("merge.conflictStyle", "merge"),
        ("core.hooksPath", ".git/hooks"),
        ("core.autocrlf", "false"),
        ("pull.rebase", "false"),
        ("rebase.autoSquash", "false"),
        ("rebase.updateRefs", "false"),
        ("push.default", "simple"),
        ("push.recurseSubmodules", "no"),
        ("fetch.prune", "false"),
        ("protocol.file.allow", "always"),
    ] {
        git(dir, &["config", k, v]);
    }
}

pub struct Daemon {
    pub app: Arc<braidd::AppState>,
    pub token: String,
    pub ws: String,
    pub repo: String,
    pub home: PathBuf,
    /// The workspace's folder.
    pub root: PathBuf,
    /// Its one repo, `web`.
    pub web: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Daemon {
    /// `acme/web` with two commits on `main`, both to `src/cart.ts`.
    pub async fn start() -> Self {
        Self::start_with(|_| ()).await
    }

    /// [`Daemon::start`] with more in the workspace: `more` gets its folder.
    pub async fn start_with(more: impl FnOnce(&Path)) -> Self {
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
        more(&root);
        braid_ws::init_workspace(&root, 4, &home).unwrap();
        let token = braidd::token::load_or_create(&home).unwrap();
        let app = Arc::new(braidd::AppState::new(
            home.clone(),
            token.clone(),
            PORT,
            false,
        ));
        app.load_registry().await;
        let mut d = Daemon {
            app,
            token,
            ws: String::new(),
            repo: String::new(),
            home,
            root,
            web,
            _tmp: tmp,
        };
        let (_, list) = d.call("GET", "/v1/workspaces", None).await;
        d.ws = list[0]["id"].as_str().unwrap().to_string();
        let repos = list[0]["repos"].as_array().unwrap();
        let web = repos.iter().find(|r| r["name"] == "web").unwrap();
        d.repo = web["id"].as_str().unwrap().to_string();
        d
    }

    pub fn url(&self, rest: &str) -> String {
        format!("/v1/repos/{}/{}/{rest}", self.ws, self.repo)
    }

    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        self.call_as("", method, path, body).await
    }

    /// A call whose activity has the ID the client picked, as the UI's have.
    pub async fn call_as(
        &self,
        activity: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("x-braid-activity", activity)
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

    pub async fn get(&self, rest: &str) -> Value {
        let (status, v) = self.call("GET", &self.url(rest), None).await;
        assert_eq!(status, StatusCode::OK, "GET {rest}: {v}");
        v
    }

    pub async fn post(&self, rest: &str, body: Value) -> (StatusCode, Value) {
        self.call("POST", &self.url(rest), Some(body)).await
    }

    /// Posts and expects 200 and `ok: true`.
    pub async fn ok(&self, rest: &str, body: Value) -> Value {
        let (status, v) = self.post(rest, body).await;
        assert_eq!(status, StatusCode::OK, "POST {rest}: {v}");
        assert_eq!(v["ok"], true, "POST {rest}: {v}");
        // Whatever a write did, the activity list names the command.
        if let Some(id) = v["activity"].as_str() {
            let act = self.activity(id).await.unwrap();
            assert_ne!(act["command"], "", "POST {rest} lists nothing: {act}");
        }
        v
    }

    /// Posts and expects it to stop part-way: 200 and `ok: false`.
    pub async fn stops(&self, rest: &str, body: Value) -> Value {
        let (status, v) = self.post(rest, body).await;
        assert_eq!(status, StatusCode::OK, "POST {rest}: {v}");
        assert_eq!(v["ok"], false, "POST {rest}: {v}");
        v
    }

    pub async fn post_as(&self, activity: &str, rest: &str, body: Value) -> (StatusCode, Value) {
        self.call_as(activity, "POST", &self.url(rest), Some(body))
            .await
    }

    /// The activity with this ID, None when there's none.
    pub async fn activity(&self, id: &str) -> Option<Value> {
        let path = format!("/v1/activity?ws={}", self.ws);
        let (_, acts) = self.call("GET", &path, None).await;
        let list = acts.as_array().unwrap();
        list.iter().find(|a| a["id"] == id).cloned()
    }

    /// Waits until an activity is in this state, for ten seconds at most.
    pub async fn wait_for(&self, id: &str, state: &str) -> Value {
        let mut last = None;
        for _ in 0..400 {
            last = self.activity(id).await;
            if let Some(a) = &last
                && a["state"] == state
            {
                return a.clone();
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("{id} never was {state}: {last:?}");
    }

    pub fn write(&self, rel: &str, text: &str) {
        let path = self.web.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    pub fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.web.join(rel)).unwrap()
    }

    /// Writes a file and commits it, outside Braid; returns the commit.
    pub fn commit(&self, rel: &str, text: &str, message: &str) -> String {
        self.write(rel, text);
        git(&self.web, &["add", "-A"]);
        git(&self.web, &["commit", "-qm", message]);
        self.tip("HEAD")
    }

    pub fn git(&self, args: &[&str]) -> String {
        git(&self.web, args)
    }

    /// Makes a bare repo to push to, as the remote `name`, and gives it
    /// `main`, tracked when it's the first remote.
    pub fn remote(&self, name: &str) -> PathBuf {
        let bare = self.root.join(format!("{name}.git"));
        let path = bare.display().to_string();
        self.git(&["init", "-q", "--bare", "-b", "main", &path]);
        let first = self.git(&["remote"]).is_empty();
        self.git(&["remote", "add", name, &path]);
        let track = if first { "-qu" } else { "-q" };
        self.git(&["push", track, name, "main"]);
        bare
    }

    pub fn origin(&self) -> PathBuf {
        self.remote("origin")
    }

    pub fn tip(&self, rev: &str) -> String {
        git(&self.web, &["rev-parse", rev])
    }

    /// Where a branch is, None when there's no such branch.
    pub fn at(&self, branch: &str) -> Option<String> {
        let r = format!("refs/heads/{branch}");
        let out = run(&self.web, &["rev-parse", "--verify", "-q", &r]);
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Some(sha).filter(|s| !s.is_empty())
    }

    pub fn branch(&self) -> String {
        git(&self.web, &["branch", "--show-current"])
    }

    /// `git status --porcelain`, empty when clean.
    pub fn dirt(&self) -> String {
        git(&self.web, &["status", "--porcelain"])
    }

    /// Undoes the newest action, checking it's the one that was meant.
    pub async fn undo(&self, title: &str) -> Value {
        let list = self.get("undo").await;
        assert_eq!(list[0]["title"], title, "{list}");
        assert_eq!(list[0]["available"], true, "{list}");
        self.ok("undo", json!({ "id": list[0]["id"] })).await
    }
}

/// Programs that stand in for the ones Braid runs outside git (`claude`,
/// `open`, `gh`…): each writes its arguments and its input to
/// `$SAID/<name>`, then prints `answer`. They come first on PATH, so the
/// test runs again in a process of its own that has them; true in there.
pub fn with_programs(test: &str, programs: &[(&str, &str)]) -> bool {
    if std::env::var_os("SAID").is_some() {
        return true;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (bin, said) = (tmp.path().join("bin"), tmp.path().join("said"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&said).unwrap();
    for (name, answer) in programs {
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$SAID/{name}.args\"\npwd > \"$SAID/{name}.dir\"\n{answer}\n"
        );
        let path = bin.join(name);
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let path = std::env::var("PATH").unwrap_or_default();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("PATH", format!("{}:{path}", bin.display()))
        .env("SAID", &said)
        .env("HOME", tmp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

/// Where a stand-in program writes what it was given: `args`, `dir` or
/// `input`.
pub fn said_file(name: &str, what: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("SAID").unwrap()).join(format!("{name}.{what}"))
}

/// What a stand-in program was given, once it has written it.
pub fn said(name: &str, what: &str) -> String {
    let path = said_file(name, what);
    // Programs Braid starts and leaves running answer in their own time.
    for _ in 0..100 {
        if let Ok(text) = std::fs::read_to_string(&path)
            && !text.is_empty()
        {
            return text;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("{} was never written", path.display());
}
