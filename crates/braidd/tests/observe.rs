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
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let root = base.join("acme");
        let web = root.join("web");
        std::fs::create_dir_all(web.join("src")).unwrap();
        git(&web, &["init", "-q", "-b", "main"]);
        for (k, v) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", "/dev/null"),
        ] {
            git(&web, &["config", k, v]);
        }
        std::fs::write(web.join("src/cart.ts"), "a\nb\nc\n").unwrap();
        git(&web, &["add", "-A"]);
        git(&web, &["commit", "-qm", "first"]);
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
        lab.repo = list[0]["repos"][0]["id"].as_str().unwrap().to_string();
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
        let mut body = json!({
            "hook_event_name": name,
            "session_id": session,
            "cwd": self.web,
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
        let full = self.web.join(path);
        let before = std::fs::read_to_string(&full).ok();
        let input = json!({ "file_path": full, "content": text });
        let tool = json!({ "tool_name": "Write", "tool_use_id": call, "tool_input": input });
        self.hook(session, "PreToolUse", tool.clone()).await;
        std::fs::write(&full, text).unwrap();
        let mut done = tool;
        done["tool_response"] = json!({ "content": text, "originalFile": before });
        self.hook(session, "PostToolUse", done).await;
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
    let lab = Lab::start_with(|home| {
        std::fs::write(home.join("settings.toml"), "usage = false\n").unwrap();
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
