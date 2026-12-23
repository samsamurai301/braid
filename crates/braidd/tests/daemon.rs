//! End-to-end tests of the daemon: guards, the token exchange and the live
//! stream, against a real git workspace.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use braid_stream::{ServerMsg, decode_server};
use futures_util::{SinkExt, StreamExt};
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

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

struct Server {
    port: u16,
    token: String,
    ws: String,
    repo: String,
    web: PathBuf,
    _tmp: tempfile::TempDir,
}

async fn start() -> Server {
    start_with(|_, _| {}).await
}

/// Like `start`, with a chance to set up braidd's home (given with the
/// repo's path) before braidd opens it.
async fn start_with(prep: impl FnOnce(&Path, &Path)) -> Server {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = tmp.path().join("acme");
    let web = root.join("web");
    std::fs::create_dir_all(web.join("src")).unwrap();
    git(&web, &["init", "-q"]);
    std::fs::write(web.join("src/app.ts"), "export const a = 1;\n").unwrap();
    git(&web, &["add", "-A"]);
    git(&web, &["commit", "-qm", "first"]);
    braid_ws::init_workspace(&root, 4, &home).unwrap();
    prep(&home, &web.canonicalize().unwrap());

    let token = braidd::token::load_or_create(&home).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = Arc::new(braidd::AppState::new(home, token.clone(), port, false));
    app.load_registry().await;
    let (ws, repo) = {
        let handles = app.workspaces.read().await;
        let h = handles.first().unwrap();
        let repo = h.lock().ws.repos()[0].id.to_string();
        (h.id.clone(), repo)
    };
    tokio::spawn(braidd::serve(listener, app));
    Server {
        port,
        token,
        ws,
        repo,
        web: web.canonicalize().unwrap(),
        _tmp: tmp,
    }
}

/// A tiny blocking HTTP/1.1 client, enough for these tests.
fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
        req.push_str(&format!("Host: 127.0.0.1:{port}\r\n"));
    }
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!(
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        ));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let status = text[9..12].parse().unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let body = if head.to_lowercase().contains("transfer-encoding: chunked") {
        dechunk(body)
    } else {
        body.to_string()
    };
    (status, body)
}

fn dechunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let n = usize::from_str_radix(size.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&rest[..n]);
        s = &rest[n + 2..];
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejects_foreign_hosts_origins_and_missing_tokens() {
    let srv = start().await;
    let port = srv.port;
    let bearer = format!("Bearer {}", srv.token);
    tokio::task::spawn_blocking(move || {
        assert_eq!(http(port, "GET", "/v1/health", &[], "").0, 200);
        assert_eq!(
            http(
                port,
                "GET",
                "/v1/health",
                &[("Host", "evil.example:7471")],
                ""
            )
            .0,
            403
        );
        assert_eq!(
            http(
                port,
                "GET",
                "/v1/workspaces",
                &[
                    ("Authorization", &bearer),
                    ("Origin", "https://evil.example")
                ],
                ""
            )
            .0,
            403
        );
        assert_eq!(http(port, "GET", "/v1/workspaces", &[], "").0, 401);
        assert_eq!(
            http(
                port,
                "GET",
                "/v1/workspaces",
                &[("Authorization", "Bearer nope")],
                ""
            )
            .0,
            401
        );
        let (status, body) = http(
            port,
            "GET",
            "/v1/workspaces",
            &[("Authorization", &bearer)],
            "",
        );
        assert_eq!(status, 200);
        assert!(body.contains("\"name\":\"web\""), "{body}");

        let (_, page) = http(port, "GET", "/app/", &[], "");
        assert!(page.contains("<title>Braid"), "{page}");
    })
    .await
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_one_time_code_trades_for_the_token_once() {
    let srv = start().await;
    let port = srv.port;
    let bearer = format!("Bearer {}", srv.token);
    let token = srv.token.clone();
    tokio::task::spawn_blocking(move || {
        let (status, body) = http(port, "POST", "/v1/code", &[("Authorization", &bearer)], "");
        assert_eq!(status, 200);
        let code: serde_json::Value = serde_json::from_str(&body).unwrap();
        let req = serde_json::json!({ "code": code["code"] }).to_string();
        let (status, body) = http(port, "POST", "/v1/session", &[], &req);
        assert_eq!(status, 200);
        assert!(body.contains(&token));
        assert_eq!(http(port, "POST", "/v1/session", &[], &req).0, 401);
    })
    .await
    .unwrap();
}

async fn connect(
    port: u16,
    token: &str,
) -> Result<
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>,
    tokio_tungstenite::tungstenite::Error,
> {
    let mut req = format!("ws://127.0.0.1:{port}/v1/stream")
        .into_client_request()
        .unwrap();
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        format!("braid.v1, braid.token.{token}").parse().unwrap(),
    );
    tokio_tungstenite::connect_async(req)
        .await
        .map(|(ws, _)| ws)
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The next message about the map itself (or an error), skipping the rest.
async fn next_msg(ws: &mut Socket) -> ServerMsg {
    loop {
        let msg = next_any(ws).await;
        if matches!(
            msg,
            ServerMsg::Snapshot { .. }
                | ServerMsg::Diff { .. }
                | ServerMsg::Nodes { .. }
                | ServerMsg::Error { .. }
        ) {
            return msg;
        }
    }
}

async fn next_any(ws: &mut Socket) -> ServerMsg {
    loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => return decode_server(&b).unwrap(),
            _ => continue,
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_client_gets_everything_after_the_snapshot() {
    let srv = start().await;
    let mut ws = connect(srv.port, &srv.token).await.unwrap();
    let sub = serde_json::json!({ "t": "subscribe", "ws": srv.ws });
    ws.send(Message::Text(sub.to_string().into()))
        .await
        .unwrap();
    let mut got = Vec::new();
    while got.len() < 5 {
        got.push(match next_any(&mut ws).await {
            ServerMsg::Snapshot { .. } => "snapshot",
            ServerMsg::Sessions { .. } => "sessions",
            ServerMsg::Worktrees { .. } => "worktrees",
            ServerMsg::Overlaps { overlaps, .. } => {
                assert!(overlaps.is_empty());
                "overlaps"
            }
            ServerMsg::Heat { all, nodes, .. } => {
                assert!(all && nodes.is_empty());
                "heat"
            }
            // The first look at the worktrees may land in between.
            _ => continue,
        });
        got.dedup();
    }
    assert_eq!(got[0], "snapshot");
    for want in ["sessions", "worktrees", "overlaps", "heat"] {
        assert!(got.contains(&want), "{got:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn streams_a_snapshot_then_a_saved_file_within_a_second() {
    let srv = start().await;
    assert!(connect(srv.port, "wrong").await.is_err());

    let mut ws = connect(srv.port, &srv.token).await.unwrap();
    let sub = serde_json::json!({ "t": "subscribe", "ws": srv.ws, "open": [srv.repo] });
    ws.send(Message::Text(sub.to_string().into()))
        .await
        .unwrap();
    let ServerMsg::Snapshot { nodes, version, .. } = next_msg(&mut ws).await else {
        panic!("expected a snapshot");
    };
    let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
    assert!(
        names.contains(&"web") && names.contains(&"src"),
        "{names:?}"
    );
    // Children of src aren't open yet.
    assert!(!names.contains(&"app.ts"));

    // Opening a container sends its children.
    let src = nodes.iter().find(|n| n.name == "src").unwrap().id.clone();
    ws.send(Message::Text(
        serde_json::json!({ "t": "open", "ids": [src] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    let ServerMsg::Nodes { nodes: kids, .. } = next_msg(&mut ws).await else {
        panic!("expected nodes");
    };
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].name, "app.ts");

    // Give the watcher a moment to arm, then save a file.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let saved = Instant::now();
    std::fs::write(srv.web.join("src/cart.ts"), "export const cart = [];\n").unwrap();
    let deadline = Duration::from_secs(5);
    let arrived = loop {
        let msg = tokio::time::timeout(deadline, next_msg(&mut ws))
            .await
            .expect("no diff");
        if let ServerMsg::Diff { upserts, from, .. } = msg
            && upserts.iter().any(|n| n.name == "cart.ts")
        {
            assert!(from >= version);
            break saved.elapsed();
        }
    };
    println!("saved file to stream diff: {} ms", arrived.as_millis());
    assert!(arrived < Duration::from_secs(1), "took {arrived:?}");
}

// Agents (ADR-012) ---------------------------------------------------------

/// A hook fixture from braid-agents, moved into this test's repo.
fn fixture(srv: &Server, agent_dir: &str, name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../braid-agents/tests/fixtures")
        .join(agent_dir)
        .join(name);
    std::fs::read_to_string(&path)
        .unwrap()
        .replace("/home/dev/acme/web", &srv.web.display().to_string())
}

const CC: &str = "claude-code/2.1.267";
const CX: &str = "codex/docs-2026-11-06";

fn hook(srv: &Server, agent: &str, body: &str) -> (u16, String, Duration) {
    let bearer = format!("Bearer {}", srv.token);
    let started = Instant::now();
    let (status, reply) = http(
        srv.port,
        "POST",
        &format!("/hooks/{agent}"),
        &[("Authorization", &bearer)],
        body,
    );
    (status, reply, started.elapsed())
}

/// Waits for a sessions frame that satisfies `want`.
async fn sessions_until(
    ws: &mut Socket,
    within: Duration,
    want: impl Fn(&[braid_stream::WireSession]) -> bool,
) -> Vec<braid_stream::WireSession> {
    let deadline = Instant::now() + within;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = tokio::time::timeout(left, next_any(ws))
            .await
            .expect("no matching sessions frame in time");
        if let ServerMsg::Sessions { sessions, .. } = msg
            && want(&sessions)
        {
            return sessions;
        }
    }
}

/// Up to the snapshot: the sessions as they are now come next.
async fn with_snapshot(srv: &Server) -> Socket {
    let mut ws = connect(srv.port, &srv.token).await.unwrap();
    let sub = serde_json::json!({ "t": "subscribe", "ws": srv.ws, "open": [srv.repo] });
    ws.send(Message::Text(sub.to_string().into()))
        .await
        .unwrap();
    assert!(matches!(
        next_any(&mut ws).await,
        ServerMsg::Snapshot { .. }
    ));
    ws
}

async fn subscribed(srv: &Server) -> Socket {
    let mut ws = with_snapshot(srv).await;
    // The fleet as it is now follows every subscription.
    assert!(matches!(
        next_any(&mut ws).await,
        ServerMsg::Sessions { .. }
    ));
    ws
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hooks_answer_fast_with_no_decision_and_need_the_token() {
    let srv = start().await;
    let port = srv.port;
    let bodies: Vec<String> = [
        "session-start.json",
        "pre-tool-use-edit.json",
        "permission-request-bash.docs.json",
        "post-tool-use-edit.json",
        "stop.json",
    ]
    .iter()
    .map(|n| fixture(&srv, CC, n))
    .collect();
    let codex = fixture(&srv, CX, "permission-request-bash.docs.json");
    let srv = Arc::new(srv);
    let s2 = srv.clone();
    let times = tokio::task::spawn_blocking(move || {
        let srv = s2;
        let mut times = Vec::new();
        for i in 0..200 {
            let body = &bodies[i % bodies.len()];
            let (status, reply, took) = hook(&srv, "claude-code", body);
            assert_eq!(status, 200, "{reply}");
            // Never a decision: an empty object, whatever the event.
            assert_eq!(reply, "{}");
            times.push(took);
        }
        let (status, reply, _) = hook(&srv, "codex", &codex);
        assert_eq!((status, reply.as_str()), (200, "{}"));
        assert_eq!(hook(&srv, "cursor", &codex).0, 404);
        assert_eq!(hook(&srv, "codex", "not json").0, 400);
        let (status, _) = http(port, "POST", "/hooks/codex", &[], &codex);
        assert_eq!(status, 401);
        let (status, _) = http(port, "POST", "/hooks/git", &[], "{}");
        assert_eq!(status, 401);
        times
    })
    .await
    .unwrap();
    let mut ms: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p50 = ms[ms.len() / 2];
    let p95 = ms[ms.len() * 95 / 100];
    println!("hook round trip: p50 {p50:.2} ms, p95 {p95:.2} ms");
    assert!(p95 < 20.0, "p95 {p95:.2} ms is over the 20 ms budget");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_appears_within_two_seconds_and_its_marker_reaches_the_file_within_one() {
    let srv = start().await;
    let mut ws = subscribed(&srv).await;
    let start_body = fixture(&srv, CC, "session-start.json");
    let s = Arc::new(srv);
    let s2 = s.clone();
    let sent = Instant::now();
    tokio::task::spawn_blocking(move || assert_eq!(hook(&s2, "claude-code", &start_body).0, 200))
        .await
        .unwrap();
    let list = sessions_until(&mut ws, Duration::from_secs(2), |l| !l.is_empty()).await;
    println!("session start to fleet: {} ms", sent.elapsed().as_millis());
    assert!(sent.elapsed() < Duration::from_secs(2));
    assert_eq!(list[0].name, "Claude Code");
    assert_eq!(list[0].monogram, "CC");
    assert_eq!(list[0].state, "idle");
    assert_eq!(list[0].repo.as_deref(), Some(s.repo.as_str()));
    assert_eq!(list[0].branch.as_deref(), Some("main"));

    // The agent starts editing src/app.ts: its marker moves there.
    let pre = fixture(&s, CC, "pre-tool-use-edit.json").replace("cart.ts", "src/app.ts");
    let s3 = s.clone();
    let sent = Instant::now();
    tokio::task::spawn_blocking(move || assert_eq!(hook(&s3, "claude-code", &pre).0, 200))
        .await
        .unwrap();
    let list = sessions_until(&mut ws, Duration::from_secs(1), |l| {
        l.first().and_then(|x| x.file.as_deref()) == Some("src/app.ts")
    })
    .await;
    println!("hook to marker target: {} ms", sent.elapsed().as_millis());
    assert!(sent.elapsed() < Duration::from_secs(1));
    assert_eq!(list[0].state, "working");
    // workspace → group → repo → src → app.ts
    assert_eq!(list[0].target.len(), 5);
    assert_eq!(list[0].target[2], s.repo);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn events_spooled_while_braidd_was_down_come_back_as_sessions() {
    use braid_agents::session::Terminal;
    use braid_agents::spool::{Spooled, append};
    let srv = start_with(|home, web| {
        let body = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../braid-agents/tests/fixtures/claude-code/2.1.267/post-tool-use-edit.json"),
        )
        .unwrap()
        .replace("/home/dev/acme/web", &web.display().to_string());
        let event = braid_agents::parse(braid_agents::Agent::ClaudeCode, body.as_bytes()).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        append(home, &Spooled::new(&event, now, Terminal::default())).unwrap();
    })
    .await;
    // Replayed before the subscription, they're in its first frame.
    let mut ws = with_snapshot(&srv).await;
    let list = sessions_until(&mut ws, Duration::from_secs(2), |l| !l.is_empty()).await;
    assert_eq!(list[0].state, "working");
    assert_eq!(list[0].repo.as_deref(), Some(srv.repo.as_str()));
    assert_eq!((list[0].added, list[0].removed), (1, 1));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_in_another_checkout_keeps_the_session_in_its_own_repo() {
    let srv = start().await;
    let mut ws = subscribed(&srv).await;
    // A git repo outside the workspace, like a sibling clone it reads.
    let other = srv._tmp.path().join("elsewhere");
    std::fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    std::fs::write(other.join("lib.ts"), "export {};\n").unwrap();
    let other = other.canonicalize().unwrap();
    let start_body = fixture(&srv, CC, "session-start.json");
    let pre = fixture(&srv, CC, "pre-tool-use-edit.json").replace(
        &format!("{}/cart.ts", srv.web.display()),
        &format!("{}/lib.ts", other.display()),
    );
    let s = Arc::new(srv);
    let s2 = s.clone();
    tokio::task::spawn_blocking(move || {
        assert_eq!(hook(&s2, "claude-code", &start_body).0, 200);
        assert_eq!(hook(&s2, "claude-code", &pre).0, 200);
    })
    .await
    .unwrap();
    let list = sessions_until(&mut ws, Duration::from_secs(2), |l| {
        l.first().is_some_and(|x| x.state == "working")
    })
    .await;
    // It still runs in web: its repo, branch and marker stay there.
    assert_eq!(list[0].repo.as_deref(), Some(s.repo.as_str()));
    assert_eq!(list[0].branch.as_deref(), Some("main"));
    assert_eq!(list[0].target.get(2), Some(&s.repo));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn permission_prompts_and_finished_turns_fill_the_inbox_and_codex_too() {
    let srv = start().await;
    let mut ws = subscribed(&srv).await;
    let ask = fixture(&srv, CC, "permission-request-bash.docs.json");
    let stop = fixture(&srv, CC, "stop.json");
    let cx_start = fixture(&srv, CX, "session-start.docs.json");
    let cx_ask = fixture(&srv, CX, "permission-request-bash.docs.json");
    let s = Arc::new(srv);
    let s2 = s.clone();
    tokio::task::spawn_blocking(move || {
        assert_eq!(hook(&s2, "claude-code", &ask).0, 200);
        assert_eq!(hook(&s2, "codex", &cx_start).0, 200);
        assert_eq!(hook(&s2, "codex", &cx_ask).0, 200);
    })
    .await
    .unwrap();
    let list = sessions_until(&mut ws, Duration::from_secs(2), |l| {
        l.len() == 2 && l.iter().all(|x| x.state == "waiting")
    })
    .await;
    for x in &list {
        assert!(x.inbox);
        assert_eq!(x.reason.as_deref(), Some("permission"));
        assert_eq!(x.summary.as_deref(), Some("Wants to run npm test"));
    }
    let codex = list.iter().find(|x| x.agent == "codex").unwrap();
    assert_eq!(codex.model.as_deref(), Some("gpt-5.5-codex"));

    let s3 = s.clone();
    tokio::task::spawn_blocking(move || assert_eq!(hook(&s3, "claude-code", &stop).0, 200))
        .await
        .unwrap();
    let list = sessions_until(&mut ws, Duration::from_secs(2), |l| {
        l.iter()
            .any(|x| x.agent == "claude-code" && x.state == "ready")
    })
    .await;
    let cc = list
        .iter()
        .find(|x| x.agent == "claude-code")
        .unwrap()
        .clone();
    assert!(cc.inbox);

    // Marking a finished turn as seen takes it out of the inbox.
    let s4 = s.clone();
    let id = cc.id.clone();
    tokio::task::spawn_blocking(move || {
        let bearer = format!("Bearer {}", s4.token);
        let path = format!("/v1/sessions/{id}/seen");
        assert_eq!(
            http(s4.port, "POST", &path, &[("Authorization", &bearer)], "").0,
            200
        );
        let (status, body) = http(
            s4.port,
            "GET",
            &format!("/v1/sessions?ws={}", s4.ws),
            &[("Authorization", &bearer)],
            "",
        );
        assert_eq!(status, 200);
        assert!(body.contains("\"monogram\":\"CX\""));
    })
    .await
    .unwrap();
    sessions_until(&mut ws, Duration::from_secs(2), |l| {
        l.iter()
            .any(|x| x.agent == "claude-code" && x.seen && !x.inbox)
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_commit_sealed_through_the_daemon_shows_on_the_map() {
    let srv = start().await;
    let mut ws = subscribed(&srv).await;
    // The tool wrote the file; then its hook arrives.
    std::fs::write(
        srv.web.join("hello.ts"),
        "export function hello(): string { return 'hi'; }\n",
    )
    .unwrap();
    let post = fixture(&srv, CC, "post-tool-use-write-create.json");
    let s = Arc::new(srv);
    let s2 = s.clone();
    let reply = tokio::task::spawn_blocking(move || {
        assert_eq!(hook(&s2, "claude-code", &post).0, 200);
        std::thread::sleep(Duration::from_millis(300));
        git(&s2.web, &["add", "-A"]);
        git(&s2.web, &["commit", "-qm", "hello"]);
        let bearer = format!("Bearer {}", s2.token);
        let body = serde_json::json!({ "cwd": s2.web, "hook": "post-commit" }).to_string();
        let (status, reply) = http(
            s2.port,
            "POST",
            "/hooks/git",
            &[("Authorization", &bearer)],
            &body,
        );
        assert_eq!(status, 200, "{reply}");
        reply
    })
    .await
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(v["sealed"][0]["ai"], 1);

    // The overlay reaches the map: hello.ts now has one AI line.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = tokio::time::timeout(left, next_msg(&mut ws))
            .await
            .expect("no authorship on the map");
        let nodes = match msg {
            ServerMsg::Diff { upserts, .. } => upserts,
            ServerMsg::Snapshot { nodes, .. } | ServerMsg::Nodes { nodes, .. } => nodes,
            _ => continue,
        };
        if nodes.iter().any(|n| n.name == "hello.ts" && n.ai == 1) {
            let repo = nodes.iter().find(|n| n.id == s.repo);
            if let Some(r) = repo {
                assert!(r.ai >= 1);
            }
            break;
        }
    }
}
