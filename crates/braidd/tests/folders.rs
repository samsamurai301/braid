//! Adding a workspace from the app: look at a folder, map it, stop mapping
//! it. Driven through the router in-process, with no socket.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use serde_json::{Value, json};
use tower::ServiceExt;

const PORT: u16 = 7471;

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

fn repo(dir: &Path, file: &str) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q"]);
    std::fs::write(dir.join(file), "export const x = 1;\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "first"]);
}

async fn call(
    app: &Arc<braidd::AppState>,
    token: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(path)
        .header("host", format!("127.0.0.1:{PORT}"))
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let res = braidd::router(app.clone()).oneshot(req).await.unwrap();
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn look_map_forget_and_map_again() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    let root = base.join("acme");
    repo(&root.join("apps/web"), "cart.ts");
    repo(&root.join("api"), "server.ts");
    std::fs::create_dir_all(root.join("notes")).unwrap();

    std::fs::create_dir_all(&home).unwrap();
    let token = braidd::token::load_or_create(&home).unwrap();
    let app = Arc::new(braidd::AppState::new(
        home.clone(),
        token.clone(),
        PORT,
        false,
    ));
    app.load_registry().await;
    let (_, list) = call(&app, &token, "GET", "/v1/workspaces", None).await;
    assert_eq!(list, json!([]));

    // Looking writes nothing.
    let folder = json!({ "path": root });
    let (status, seen) = call(
        &app,
        &token,
        "POST",
        "/v1/folders/preview",
        Some(folder.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{seen}");
    assert_eq!(seen["name"], "acme");
    assert_eq!(seen["has_manifest"], false);
    assert_eq!(seen["mapped"], Value::Null);
    let repos: Vec<&str> = seen["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    assert_eq!(repos, vec!["api", "apps/web"]);
    assert_eq!(seen["repos"][1]["group"], "apps");
    assert!(!root.join("braid.toml").exists());

    // Mapping writes braid.toml, registers it and serves it at once.
    let (status, added) = call(&app, &token, "POST", "/v1/workspaces", Some(folder.clone())).await;
    assert_eq!(status, StatusCode::CREATED, "{added}");
    assert_eq!(added["created"], true);
    assert_eq!(added["repos"], 2);
    let id = added["id"].as_str().unwrap().to_string();
    assert!(root.join("braid.toml").is_file());
    let (_, list) = call(&app, &token, "GET", "/v1/workspaces", None).await;
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["files"], 2);
    let registry = std::fs::read_to_string(home.join("workspaces.toml")).unwrap();
    assert!(registry.contains(&id));

    // Asking again, or looking again, points at the one already served.
    let (status, again) = call(&app, &token, "POST", "/v1/workspaces", Some(folder.clone())).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        (again["id"].as_str(), again["already"].as_bool()),
        (Some(id.as_str()), Some(true))
    );
    let (_, seen) = call(
        &app,
        &token,
        "POST",
        "/v1/folders/preview",
        Some(folder.clone()),
    )
    .await;
    assert_eq!(seen["mapped"], id.as_str());
    assert_eq!(seen["has_manifest"], true);
    let inside = json!({ "path": root.join("apps") });
    let (_, seen) = call(&app, &token, "POST", "/v1/folders/preview", Some(inside)).await;
    assert_eq!(seen["overlaps"], "acme");

    // Forgetting stops serving it and leaves the folder as it was.
    let (status, _) = call(
        &app,
        &token,
        "POST",
        "/v1/workspaces/forget",
        Some(json!({ "ws": id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, list) = call(&app, &token, "GET", "/v1/workspaces", None).await;
    assert_eq!(list, json!([]));
    assert!(
        !std::fs::read_to_string(home.join("workspaces.toml"))
            .unwrap()
            .contains(&id)
    );
    assert!(root.join("braid.toml").is_file());
    assert!(root.join("apps/web/cart.ts").is_file());
    let (status, _) = call(
        &app,
        &token,
        "POST",
        "/v1/workspaces/forget",
        Some(json!({ "ws": id })),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Mapping it again brings back the same workspace, from its braid.toml.
    let (status, back) = call(&app, &token, "POST", "/v1/workspaces", Some(folder)).await;
    assert_eq!(status, StatusCode::CREATED, "{back}");
    assert_eq!(
        (back["id"].as_str(), back["created"].as_bool()),
        (Some(id.as_str()), Some(false))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_a_folder_wont_do() {
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let home = base.join("home");
    std::fs::create_dir_all(base.join("empty/docs")).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let token = braidd::token::load_or_create(&home).unwrap();
    let app = Arc::new(braidd::AppState::new(home, token.clone(), PORT, false));

    for (path, says) in [
        (base.join("empty").display().to_string(), "No git repos"),
        (base.join("nope").display().to_string(), "no folder at"),
        ("relative/path".to_string(), "full path"),
        ("/".to_string(), "not the whole disk"),
    ] {
        let (status, body) = call(
            &app,
            &token,
            "POST",
            "/v1/workspaces",
            Some(json!({ "path": path })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}: {body}");
        let msg = body["error"].as_str().unwrap();
        assert!(msg.contains(says), "{path}: {msg}");
    }
    assert!(!base.join("empty/braid.toml").exists());

    // Looking at an empty folder isn't an error: it finds nothing.
    let (status, seen) = call(
        &app,
        &token,
        "POST",
        "/v1/folders/preview",
        Some(json!({ "path": base.join("empty") })),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(seen["repos"], json!([]));

    // Suggestions answer even with nothing to suggest, and need the token.
    let (status, _) = call(&app, &token, "GET", "/v1/folders/suggest", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&app, "wrong", "GET", "/v1/folders/suggest", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}
