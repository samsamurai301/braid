//! Agent observability (ADR-014) through the router in-process: hooks go
//! in, and what a session did, used and committed comes out, against real
//! git and session files shaped like the agents' own. No socket.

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

struct Lab {
    app: Arc<braidd::AppState>,
    token: String,
    ws: String,
    repo: String,
    web: PathBuf,
    base: PathBuf,
    _tmp: tempfile::TempDir,
}

impl Lab {
    async fn start() -> Lab {
        Self::start_with(|_| {}).await
    }

    async fn start_with(prep: impl FnOnce(&Path)) -> Lab {
        Self::start_beside(&[], prep).await
    }

    /// With more repos next to `web`.
    async fn start_beside(more: &[&str], prep: impl FnOnce(&Path)) -> Lab {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let root = base.join("acme");
        let web = root.join("web");
        for name in ["web"].iter().chain(more) {
            let dir = root.join(name);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            for (k, v) in [
                ("user.name", "Test"),
                ("user.email", "test@example.com"),
                ("commit.gpgsign", "false"),
                ("core.hooksPath", "/dev/null"),
            ] {
                git(&dir, &["config", k, v]);
            }
            std::fs::write(dir.join("src/cart.ts"), "a\nb\nc\n").unwrap();
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-qm", "first"]);
        }
        braid_ws::init_workspace(&root, 4, &home).unwrap();
        prep(&home);
        let token = braidd::token::load_or_create(&home).unwrap();
        let app = Arc::new(braidd::AppState::new(home, token.clone(), PORT, false));
        app.load_registry().await;
        app.agents.start(app.clone());
        let mut lab = Lab {
            app,
            token,
            ws: String::new(),
            repo: String::new(),
            web,
            base,
            _tmp: tmp,
        };
        let list = lab.get("/v1/workspaces").await;
        lab.ws = list[0]["id"].as_str().unwrap().to_string();
        lab.repo = list[0]["repos"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["name"] == "web")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_string();
        lab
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

    async fn get(&self, path: &str) -> Value {
        let (status, v) = self.call("GET", path, None).await;
        assert_eq!(status, StatusCode::OK, "GET {path}: {v}");
        v
    }

    /// One Claude Code hook event of a session.
    async fn hook(&self, session: &str, name: &str, more: Value) {
        self.hook_in(&self.web, session, name, more).await;
    }

    async fn hook_in(&self, dir: &Path, session: &str, name: &str, more: Value) {
        let mut body = json!({
            "hook_event_name": name,
            "session_id": session,
            "cwd": dir,
            "transcript_path": self.transcript(session),
        });
        body.as_object_mut()
            .unwrap()
            .extend(more.as_object().cloned().unwrap_or_default());
        let (status, reply) = self.call("POST", "/hooks/claude-code", Some(body)).await;
        assert_eq!((status, reply), (StatusCode::OK, json!({})));
    }

    /// The agent writes a file: its hooks, and the file on disk.
    async fn write(&self, session: &str, call: &str, path: &str, text: &str) {
        self.write_in(&self.web, session, call, path, text).await;
    }

    async fn write_in(&self, dir: &Path, session: &str, call: &str, path: &str, text: &str) {
        let full = dir.join(path);
        let before = std::fs::read_to_string(&full).ok();
        let input = json!({ "file_path": full, "content": text });
        let tool = json!({ "tool_name": "Write", "tool_use_id": call, "tool_input": input });
        self.hook_in(dir, session, "PreToolUse", tool.clone()).await;
        std::fs::write(&full, text).unwrap();
        let mut done = tool;
        done["tool_response"] = json!({ "content": text, "originalFile": before });
        self.hook_in(dir, session, "PostToolUse", done).await;
    }

    /// Waits for the overlaps to be as `ready` says.
    async fn overlaps(&self, what: &str, ready: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let started = Instant::now();
        let path = format!("/v1/overlaps?ws={}", self.ws);
        let mut last = Vec::new();
        while started.elapsed() < Duration::from_secs(10) {
            last = self.get(&path).await.as_array().unwrap().clone();
            if ready(&last) {
                println!("{what}: {} ms", started.elapsed().as_millis());
                return last;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{what}: never; last: {last:#?}");
    }

    async fn id_of(&self, agent_session: &str) -> String {
        self.until(agent_session, |_| true).await["session"]["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn transcript(&self, session: &str) -> PathBuf {
        self.base
            .join("transcripts")
            .join(format!("{session}.jsonl"))
    }

    /// A response in the session's own file, on two content blocks.
    fn respond(&self, file: &Path, id: &str, model: &str, output: u64) {
        use std::io::Write;
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let line = json!({
            "type": "assistant",
            "timestamp": iso(now()),
            "requestId": format!("req_{id}"),
            "message": {
                "id": id, "model": model, "role": "assistant",
                "content": [{ "type": "text", "text": "the words hunter2 stay in the file" }],
                "usage": { "input_tokens": 1000, "output_tokens": output,
                    "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 },
            },
        });
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .unwrap();
        for _ in 0..2 {
            writeln!(f, "{line}").unwrap();
        }
    }

    async fn session(&self, agent_session: &str) -> Option<Value> {
        let key = braid_prov::session_key("claude", agent_session);
        let id = {
            let fleet = self.app.agents.fleet.lock().unwrap();
            fleet
                .sessions
                .values()
                .find(|s| s.key == key)
                .map(|s| s.id.clone())
        }?;
        Some(self.get(&format!("/v1/sessions/{id}")).await)
    }

    /// Waits for the daemon's threads to catch up.
    async fn until(&self, session: &str, ready: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        let mut last = Value::Null;
        while started.elapsed() < Duration::from_secs(10) {
            if let Some(v) = self.session(session).await {
                if ready(&v) {
                    return v;
                }
                last = v;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never got there; last: {last:#}");
    }

    /// Another braidd on the same home, and the heat it starts with.
    async fn restart(&self) -> (Arc<braidd::AppState>, Vec<braid_stream::WireHeat>) {
        let app = Arc::new(braidd::AppState::new(
            self.base.join("home"),
            self.token.clone(),
            PORT,
            false,
        ));
        app.load_registry().await;
        let mut heat = app.agents.edits.changed.subscribe();
        app.agents.start(app.clone());
        let nodes = heat.recv().await.unwrap().nodes.to_vec();
        (app, nodes)
    }

    async fn commit(&self, message: &str) -> String {
        git(&self.web, &["add", "-A"]);
        git(&self.web, &["commit", "-qm", message]);
        self.seal(json!({ "hook": "post-commit" })).await;
        git(&self.web, &["rev-parse", "HEAD"])
    }

    async fn seal(&self, hook: Value) {
        let mut body = json!({ "cwd": self.web });
        body.as_object_mut()
            .unwrap()
            .extend(hook.as_object().unwrap().clone());
        let (status, v) = self.call("POST", "/hooks/git", Some(body)).await;
        assert_eq!(status, StatusCode::OK, "{v}");
    }
}

fn now() -> i64 {
    braid_prov::ledger::now_ms()
}

/// Unix milliseconds as the agents write them.
fn iso(ms: i64) -> String {
    let (days, rest) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, min, s) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    format!(
        "{y:04}-{m:02}-{d:02}T{h:02}:{min:02}:{s:02}.{:03}Z",
        rest % 1000
    )
}

const MODEL: &str = "claude-opus-5-6";

/// An agent that writes and commits in one go: the commit comes while its
/// events still wait their turn.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_right_after_the_write_is_still_the_agents() {
    let lab = Lab::start().await;
    lab.hook("one", "UserPromptSubmit", json!({})).await;
    lab.id_of("one").await;
    // The daemon has its hands full for a moment.
    let app = lab.app.clone();
    let (full, held) = std::sync::mpsc::channel();
    let busy = std::thread::spawn(move || {
        let _fleet = app.agents.fleet.lock().unwrap();
        full.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(800));
    });
    held.recv().unwrap();
    lab.write("one", "c1", "src/pay.ts", "one\ntwo\nthree\n")
        .await;
    let sha = lab.commit("Add pay").await;
    busy.join().unwrap();
    let c = lab
        .get(&format!("/v1/repos/{}/{}/commit/{sha}", lab.ws, lab.repo))
        .await;
    assert_eq!(c["sessions"][0]["lines"], 3, "{c:#}");
    assert_eq!(c["sessions"][0]["grade"], "A");
}

/// The same work, in a worktree git made and Braid didn't.
#[tokio::test(flavor = "multi_thread")]
async fn a_commit_in_a_linked_worktree_is_the_sessions_too() {
    let lab = Lab::start().await;
    let dir = lab.web.with_file_name("web.worktrees").join("express");
    let to = dir.to_str().unwrap();
    git(
        &lab.web,
        &["worktree", "add", "-q", "-b", "braid/express", to],
    );
    lab.hook_in(&dir, "one", "UserPromptSubmit", json!({}))
        .await;
    lab.write_in(&dir, "one", "c1", "src/pay.ts", "one\ntwo\n")
        .await;
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-qm", "Add pay"]);
    let body = json!({ "cwd": dir, "hook": "post-commit" });
    let (status, v) = lab.call("POST", "/hooks/git", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    lab.write_in(&dir, "one", "c2", "src/cart.ts", "three\n")
        .await;
    let v = lab
        .until("one", |v| {
            v["files"].as_array().is_some_and(|f| f.len() == 2)
        })
        .await;
    assert_eq!(v["outcome"]["committed"], 2, "{v:#}");
    assert_eq!(v["commits"][0]["subject"], "Add pay");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_tells_what_it_did_used_and_committed() {
    let lab = Lab::start().await;
    let file = lab.transcript("one");
    lab.hook("one", "UserPromptSubmit", json!({ "prompt": "hunter2" }))
        .await;
    lab.respond(&file, "msg_1", MODEL, 100);
    lab.write("one", "c1", "src/pay.ts", "one\ntwo\nthree\n")
        .await;
    let bash = json!({ "tool_name": "Bash", "tool_use_id": "c2",
        "tool_input": { "command": "TOKEN=hunter2 npm test" } });
    lab.hook("one", "PreToolUse", bash.clone()).await;
    lab.hook("one", "PostToolUseFailure", bash).await;
    // A subagent's own file belongs to the session.
    lab.respond(
        &file.with_extension("").join("subagents/agent-1.jsonl"),
        "msg_2",
        "some-local-model",
        7,
    );
    lab.hook("one", "Stop", json!({})).await;
    let v = lab
        .until("one", |v| v["session"]["usage"]["requests"] == 2)
        .await;

    // 1,000 × $4 + 100 × $20 per million, and a model nobody has a price for.
    let u = &v["session"]["usage"];
    assert_eq!((&u["input"], &u["output"]), (&json!(2000), &json!(107)));
    assert_eq!((&u["cost"], &u["unpriced"]), (&json!(6000), &json!(1)));
    assert_eq!(v["models"][0]["model"], MODEL);
    assert_eq!(v["models"][1]["cost"], Value::Null);
    assert_eq!(v["files"][0]["path"], "src/pay.ts");
    assert_eq!(v["files"][0]["added"], 3);
    assert_eq!(
        v["outcome"],
        json!({ "written": 3, "committed": 0, "changed": 0, "pending": 3 })
    );
    assert_eq!(v["commits"], json!([]));

    // The person changes a line, then commits: both ways, the link holds.
    std::fs::write(
        lab.web.join("src/pay.ts"),
        "one\nexport const total = price * count;\nthree\n",
    )
    .unwrap();
    let sha = lab.commit("Add pay").await;
    let v = lab.session("one").await.unwrap();
    assert_eq!(v["commits"][0]["sha"], sha.as_str());
    assert_eq!(v["commits"][0]["subject"], "Add pay");
    assert_eq!(v["commits"][0]["repo"], lab.repo.as_str());
    assert_eq!(v["outcome"]["committed"], 2);
    assert_eq!(v["outcome"]["pending"], 0);
    let id = v["session"]["id"].as_str().unwrap();
    let c = lab
        .get(&format!("/v1/repos/{}/{}/commit/{sha}", lab.ws, lab.repo))
        .await;
    assert_eq!(c["sessions"][0]["id"], id);
    assert_eq!(c["sessions"][0]["name"], "Claude Code");
    assert_eq!(c["sessions"][0]["lines"], 2);
    assert_eq!(c["sessions"][0]["grade"], "A");

    // The turn, with its steps folded, its usage and its commit.
    let t = lab.get(&format!("/v1/sessions/{id}/timeline")).await;
    assert_eq!(t["more"], Value::Null);
    let turn = &t["turns"][0];
    assert_eq!(turn["prompt"], true);
    assert_eq!(turn["usage"]["requests"], 2);
    let kinds: Vec<&str> = turn["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["edit", "run", "commit"]);
    assert_eq!(turn["steps"][1]["text"], "TOKEN=… npm test");
    assert_eq!(turn["steps"][1]["failed"], 1);
    assert_eq!(turn["steps"][2]["sha"], sha.as_str());

    // The day adds up to its sessions, in the workspace's own repo.
    let day = now() - 3_600_000;
    let u = lab
        .get(&format!(
            "/v1/usage?ws={}&starts={},{day}",
            lab.ws,
            day - 86_400_000
        ))
        .await;
    assert_eq!(u["reading"], true);
    assert_eq!(u["days"][0]["by"], json!([]));
    let by = u["days"][1]["by"].as_array().unwrap();
    assert_eq!(by.len(), 2);
    assert_eq!(by[0]["model"], MODEL);
    assert_eq!(by[0]["repo_name"], "web");
    assert_eq!(by[0]["usage"]["cost"], 6000);
    assert_eq!(u["days"][1]["commits"], 1);
    assert_eq!(u["days"][1]["lines"], 2);
    assert_eq!(u["sessions"][0]["id"], id);
    assert_eq!(u["elsewhere"], Value::Null);

    // Nothing the agent or the person wrote is in Braid's log.
    for f in ["events.db", "events.db-wal"] {
        let bytes = std::fs::read(lab.base.join("home").join(f)).unwrap_or_default();
        assert!(!bytes.windows(7).any(|w| w == b"hunter2"), "{f}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn long_logs_come_a_page_at_a_time() {
    let lab = Lab::start().await;
    for i in 0..5 {
        lab.hook("many", "UserPromptSubmit", json!({})).await;
        let read = json!({ "tool_name": "Read", "tool_use_id": format!("r{i}"),
            "tool_input": { "file_path": lab.web.join("src/cart.ts") } });
        lab.hook("many", "PreToolUse", read.clone()).await;
        lab.hook("many", "PostToolUse", read).await;
    }
    let v = lab
        .until("many", |v| v["session"]["state"] == "working")
        .await;
    // No session file was ever written: missing, not zero.
    assert_eq!(v["session"]["usage"], Value::Null);
    assert_eq!(v["models"], json!([]));
    let id = v["session"]["id"].as_str().unwrap().to_string();
    let first = lab
        .get(&format!("/v1/sessions/{id}/timeline?limit=2"))
        .await;
    let turns = first["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0]["end"], Value::Null);
    assert!(turns[0]["start"].as_i64() >= turns[1]["start"].as_i64());
    let more = first["more"].as_i64().unwrap();
    let rest = lab
        .get(&format!("/v1/sessions/{id}/timeline?limit=9&before={more}"))
        .await;
    assert_eq!(rest["turns"].as_array().unwrap().len(), 3);
    assert_eq!(rest["more"], Value::Null);
    // The next prompt ended the newest of the older ones.
    assert!(rest["turns"][0]["end"].is_i64());

    let (status, _) = lab.call("GET", "/v1/sessions/nope/timeline", None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let bad = format!("/v1/usage?ws={}&starts=5,4", lab.ws);
    let (status, _) = lab.call("GET", &bad, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_isnt_read_when_the_person_says_no() {
    // The second has a mistake after it, which doesn't undo the no.
    for text in ["usage = false\n", "usage = false\neditor = \n"] {
        usage_stays_unread(text).await;
    }
}

async fn usage_stays_unread(settings: &'static str) {
    let lab = Lab::start_with(move |home| {
        std::fs::write(home.join("settings.toml"), settings).unwrap();
    })
    .await;
    lab.respond(&lab.transcript("off"), "msg_1", MODEL, 100);
    lab.hook("off", "UserPromptSubmit", json!({})).await;
    lab.until("off", |v| v["session"]["state"] == "working")
        .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    let v = lab.session("off").await.unwrap();
    assert_eq!(v["reading"], false);
    assert_eq!(v["session"]["usage"], Value::Null);
}

const TWELVE: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";

fn edited(at: usize, with: &str) -> String {
    let mut lines: Vec<&str> = TWELVE.lines().collect();
    lines[at - 1] = with;
    lines.join("\n") + "\n"
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_in_two_worktrees_are_told_before_they_collide() {
    let lab = Lab::start().await;
    std::fs::write(lab.web.join("src/cart.ts"), TWELVE).unwrap();
    git(&lab.web, &["commit", "-qam", "twelve"]);
    let new = |name: &str| json!({ "ws": lab.ws, "repo": lab.repo, "name": name, "setup": false });
    let mut dirs = Vec::new();
    for name in ["one", "two"] {
        let (status, v) = lab.call("POST", "/v1/worktrees", Some(new(name))).await;
        assert!(status.is_success(), "{v}");
        dirs.push(lab.web.with_file_name("web.worktrees").join(name));
    }
    let [one, two] = [&dirs[0], &dirs[1]];

    // Different lines of the same file: listed, no warning.
    for (dir, s, at) in [(one, "a", 2), (two, "b", 10)] {
        lab.hook_in(dir, s, "UserPromptSubmit", json!({})).await;
        lab.write_in(dir, s, s, "src/cart.ts", &edited(at, s)).await;
    }
    let list = lab
        .overlaps("the same file", |l| l.len() == 1 && l[0]["count"] == 1)
        .await;
    assert_eq!(list[0]["level"], "file");
    let (a, b) = (lab.id_of("a").await, lab.id_of("b").await);
    assert_eq!(lab.session("a").await.unwrap()["session"]["overlaps"], 0);

    // The same line: git couldn't merge them, and both agents' cards say so.
    let started = Instant::now();
    lab.write_in(two, "b", "b2", "src/cart.ts", &edited(2, "b"))
        .await;
    let list = lab
        .overlaps("a conflict", |l| {
            l.first().is_some_and(|o| o["level"] == "conflict")
        })
        .await;
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(list.len(), 1);
    let o = &list[0];
    assert_eq!(
        (&o["a"]["name"], &o["b"]["name"]),
        (&json!("one"), &json!("two"))
    );
    assert_eq!(o["a"]["branch"], "braid/one");
    assert_eq!(o["a"]["sessions"], json!([a]));
    assert_eq!(o["b"]["sessions"], json!([b]));
    assert_eq!(o["files"][0]["path"], "src/cart.ts");
    assert_eq!(o["files"][0]["a"], json!([[2, 2]]));
    assert_eq!(o["files"][0]["b"], json!([[2, 2]]));
    // The map knows where: from the workspace down to the file.
    assert!(o["files"][0]["target"].as_array().unwrap().len() >= 4);
    assert_eq!(lab.session("a").await.unwrap()["session"]["overlaps"], 1);

    // Put aside, it stays aside, until it gets worse.
    let quiet = |undo: bool| json!({ "ws": lab.ws, "id": o["id"], "undo": undo });
    let (status, _) = lab
        .call("POST", "/v1/overlaps/dismiss", Some(quiet(false)))
        .await;
    assert_eq!(status, StatusCode::OK);
    let list = lab
        .overlaps("put aside", |l| l[0]["dismissed"] == true)
        .await;
    assert_eq!(list[0]["level"], "conflict");
    assert_eq!(lab.session("a").await.unwrap()["session"]["overlaps"], 0);
    for (dir, s) in [(one, "a"), (two, "b")] {
        lab.write_in(dir, s, &format!("{s}3"), "src/new.ts", s)
            .await;
    }
    let list = lab
        .overlaps("worse", |l| {
            l[0]["dismissed"] == false && l[0]["count"] == 2
        })
        .await;
    assert_eq!(list[0]["files"][1]["path"], "src/new.ts");

    // Git fails in a third one: what's known of the others stands.
    let (status, _) = lab
        .call("POST", "/v1/overlaps/dismiss", Some(quiet(false)))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = lab.call("POST", "/v1/worktrees", Some(new("three"))).await;
    assert!(status.is_success(), "{v}");
    let three = lab.web.with_file_name("web.worktrees").join("three");
    std::fs::write(three.join(".git"), "gitdir: /nowhere\n").unwrap();
    lab.write_in(one, "a", "a5", "src/cart.ts", &edited(2, "aa"))
        .await;
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(4) {
        let list = lab.get(&format!("/v1/overlaps?ws={}", lab.ws)).await;
        assert_eq!(list[0]["dismissed"], true, "{list:#}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // One side takes its change back: over.
    std::fs::remove_file(two.join("src/new.ts")).unwrap();
    lab.write_in(two, "b", "b4", "src/cart.ts", TWELVE).await;
    lab.overlaps("over", <[Value]>::is_empty).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_agents_in_one_folder_are_told_while_both_work() {
    let lab = Lab::start().await;
    for s in ["a", "b"] {
        lab.hook(s, "UserPromptSubmit", json!({})).await;
        lab.write(s, s, "src/cart.ts", &format!("{s}\n")).await;
    }
    let list = lab.overlaps("one folder", |l| l.len() == 1).await;
    assert_eq!(list[0]["level"], "folder");
    let ids = [lab.id_of("a").await, lab.id_of("b").await];
    let mut told = [&list[0]["a"]["sessions"][0], &list[0]["b"]["sessions"][0]].map(|v| v.clone());
    told.sort_by_key(ToString::to_string);
    let mut ids = ids.map(Value::from);
    ids.sort_by_key(ToString::to_string);
    assert_eq!(told, ids);
    assert_eq!(lab.session("b").await.unwrap()["session"]["overlaps"], 1);
    // One after the other is how people work: no warning once a turn ends.
    lab.hook("a", "Stop", json!({})).await;
    lab.overlaps("one finished", <[Value]>::is_empty).await;
    assert_eq!(lab.session("b").await.unwrap()["session"]["overlaps"], 0);

    // Put aside, it stays aside from one turn to the next.
    lab.hook("a", "UserPromptSubmit", json!({})).await;
    let list = lab.overlaps("both again", |l| l.len() == 1).await;
    assert_eq!(list[0]["dismissed"], false);
    let quiet = json!({ "ws": lab.ws, "id": list[0]["id"] });
    let (status, _) = lab.call("POST", "/v1/overlaps/dismiss", Some(quiet)).await;
    assert_eq!(status, StatusCode::OK);
    lab.hook("a", "Stop", json!({})).await;
    lab.overlaps("one finished again", <[Value]>::is_empty)
        .await;
    lab.hook("a", "UserPromptSubmit", json!({})).await;
    let list = lab.overlaps("a new turn", |l| l.len() == 1).await;
    assert_eq!(list[0]["dismissed"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lens_knows_where_agents_wrote_and_when() {
    let lab = Lab::start().await;
    let mut heat = lab.app.agents.edits.changed.subscribe();
    lab.hook("a", "UserPromptSubmit", json!({})).await;
    let before = now();
    let started = Instant::now();
    lab.write("a", "a1", "src/cart.ts", "a\nb\nc\nd\n").await;
    let told = heat.recv().await.unwrap();
    // The person sees it within a second of the edit.
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(told.ws, lab.ws);
    // The file, its folders, its repo, up to the workspace, all alike.
    assert!(told.nodes.len() >= 4, "{:?}", told.nodes);
    for n in told.nodes.iter() {
        assert!(n.at >= before);
        assert_eq!((n.added, n.sessions), (1, 1));
        assert_eq!(n.by[0].name, "Claude Code");
        assert_eq!(n.by[0].place, "web");
    }

    // It survives a restart of braidd: the log has it all.
    let (_, again) = lab.restart().await;
    let sum = |n: &[braid_stream::WireHeat]| {
        let mut v: Vec<_> = n.iter().map(|h| (h.id.clone(), h.at, h.added)).collect();
        v.sort();
        v
    };
    assert_eq!(sum(&again), sum(&told.nodes));
}

/// An agent that moves between folders and repos: its files and commits
/// stay where they were, on its page and after a restart.
#[tokio::test(flavor = "multi_thread")]
async fn work_stays_where_it_was_done_when_the_agent_moves() {
    let lab = Lab::start_beside(&["api"], |_| {}).await;
    let api = lab.web.with_file_name("api");
    lab.hook("m", "UserPromptSubmit", json!({})).await;
    lab.write("m", "1", "src/pay.ts", "one\ntwo\n").await;
    let sha = lab.commit("Add pay").await;
    let src = api.join("src");
    lab.write_in(&src, "m", "2", "cart.ts", "x\n").await;
    // Outside the folder it is in, by either kind of name.
    lab.write_in(&src, "m", "3", "../../web/README.md", "hi\n")
        .await;
    let secret = lab.base.join("elsewhere.txt");
    lab.write_in(&src, "m", "4", secret.to_str().unwrap(), "x\n")
        .await;
    let v = lab
        .until("m", |v| v["files"].as_array().is_some_and(|f| f.len() == 4))
        .await;
    let files: Vec<_> = v["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["repo_name"].as_str(), f["path"].as_str().unwrap()))
        .collect();
    assert_eq!(
        files,
        [
            (None, secret.to_str().unwrap()),
            (Some("web"), "README.md"),
            (Some("api"), "src/cart.ts"),
            (Some("web"), "src/pay.ts"),
        ]
    );
    assert_eq!(v["files"][3]["repo"], lab.repo.as_str());

    let id = v["session"]["id"].as_str().unwrap();
    let t = lab.get(&format!("/v1/sessions/{id}/timeline")).await;
    let steps = t["turns"][0]["steps"].as_array().unwrap();
    let commit = steps.iter().find(|s| s["kind"] == "commit").unwrap();
    assert_eq!(commit["sha"], sha.as_str());
    assert_eq!(commit["repo"], lab.repo.as_str());

    let (app, _) = lab.restart().await;
    let mut wrote: Vec<_> = app
        .agents
        .edits
        .by_file(&lab.ws, 0)
        .into_keys()
        .map(|(_, checkout, path)| (checkout, path))
        .collect();
    wrote.sort();
    assert_eq!(
        wrote,
        [
            (api, "src/cart.ts".to_string()),
            (lab.web.clone(), "README.md".to_string()),
            (lab.web.clone(), "src/pay.ts".to_string()),
        ]
    );
}
