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

async fn next_msg(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> ServerMsg {
    loop {
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => return decode_server(&b).unwrap(),
            _ => continue,
        }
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
