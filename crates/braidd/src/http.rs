//! The HTTP API. Every request must name the daemon's own host. Every API
//! call carries the per-install token, except `/v1/health` and the
//! one-time `/v1/session` exchange.

use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use braid_graph::NodeId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::state::{AppState, WsHandle};
use crate::token;

/// Origin of the Vite dev server, accepted with `--dev`.
const DEV_ORIGINS: [&str; 2] = ["http://localhost:5173", "http://127.0.0.1:5173"];

pub fn router(app: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/v1/workspaces", get(workspaces).post(crate::folders::add))
        .route("/v1/workspaces/forget", post(crate::folders::forget))
        .route("/v1/folders/suggest", get(crate::folders::suggestions))
        .route("/v1/folders/preview", post(crate::folders::preview))
        .route("/v1/search", get(search))
        .route("/v1/git", get(git))
        .route("/v1/node/{ws}/{id}", get(node))
        .route("/v1/tidy/{ws}", post(tidy))
        .route("/v1/reload", post(reload))
        .route("/v1/code", post(code))
        .route("/v1/shutdown", post(shutdown))
        .route("/v1/sessions", get(sessions))
        .route("/v1/sessions/{id}", get(crate::sessions::detail))
        .route("/v1/sessions/{id}/timeline", get(crate::sessions::timeline))
        .route("/v1/usage", get(crate::sessions::usage))
        .route("/v1/overlaps", get(crate::overlaps::list))
        .route("/v1/overlaps/dismiss", post(crate::overlaps::dismiss))
        .route("/v1/sessions/{id}/seen", post(seen))
        .route("/v1/sessions/{id}/focus", post(focus))
        .route(
            "/v1/worktrees",
            get(crate::worktrees::list).post(crate::worktrees::create),
        )
        .route("/v1/worktrees/park", post(crate::worktrees::park))
        .route("/v1/worktrees/setup", post(crate::worktrees::setup))
        .route("/v1/worktrees/remove", post(crate::worktrees::remove))
        .merge(crate::repo::routes())
        .route("/hooks/git", post(crate::hooks::git))
        .route("/hooks/{agent}", post(crate::hooks::agent))
        .layer(DefaultBodyLimit::max(braid_agents::MAX_PAYLOAD))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_token));
    Router::new()
        .route("/v1/health", get(health))
        .route("/v1/session", post(session))
        .route("/v1/stream", get(crate::stream::handler))
        .merge(api)
        .route("/", get(|| async { Redirect::temporary("/app/") }))
        .route("/app", get(|| async { Redirect::temporary("/app/") }))
        .route("/app/", get(crate::assets::index))
        .route("/app/{*path}", get(crate::assets::file))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

fn allowed_host(host: &str, port: u16) -> bool {
    host == format!("127.0.0.1:{port}") || host == format!("localhost:{port}")
}

fn allowed_origin(origin: &str, app: &AppState) -> bool {
    let port = app.port;
    origin == format!("http://127.0.0.1:{port}")
        || origin == format!("http://localhost:{port}")
        || (app.dev && DEV_ORIGINS.contains(&origin))
}

/// Rejects DNS rebinding (wrong Host) and cross-site calls (wrong Origin),
/// and adds the security headers.
async fn guard(State(app): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !allowed_host(host, app.port) {
        return (StatusCode::FORBIDDEN, "Host not allowed.").into_response();
    }
    if let Some(origin) = req.headers().get(header::ORIGIN) {
        let ok = origin.to_str().is_ok_and(|o| allowed_origin(o, &app));
        if !ok {
            return (StatusCode::FORBIDDEN, "Origin not allowed.").into_response();
        }
    }
    let mut res = next.run(req).await;
    let port = app.port;
    let h = res.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    // No remote scripts, styles, fonts or connections: the UI is fully local.
    let csp = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
         img-src 'self' data: blob:; font-src 'self'; \
         connect-src 'self' ws://127.0.0.1:{port} ws://localhost:{port}; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'none'"
    );
    if let Ok(v) = HeaderValue::from_str(&csp) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    res
}

async fn require_token(State(app): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| token::same(t, &app.token));
    if !ok {
        return error(StatusCode::UNAUTHORIZED, "Missing or wrong token.");
    }
    next.run(req).await
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// Runs `f` on a workspace under its lock, off the async threads.
async fn with_ws<T: Send + 'static>(
    h: Arc<WsHandle>,
    f: impl FnOnce(&crate::state::WsInner) -> T + Send + 'static,
) -> Option<T> {
    tokio::task::spawn_blocking(move || f(&h.lock())).await.ok()
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "version": env!("CARGO_PKG_VERSION") }))
}

/// The git on this machine, asked again each time: it can be updated while
/// braidd runs.
async fn git() -> Json<braid_git::version::Git> {
    let check = tokio::task::spawn_blocking(braid_git::version::check);
    Json(check.await.unwrap_or_default())
}

#[derive(Serialize)]
struct WorkspaceOut {
    id: String,
    name: String,
    root: String,
    version: u64,
    files: u64,
    lines: u64,
    changes: u64,
    repos: Vec<RepoOut>,
}

#[derive(Serialize)]
struct RepoOut {
    id: String,
    name: String,
    path: String,
    branch: Option<String>,
    sha: Option<String>,
    error: Option<String>,
    files: u64,
    changes: u64,
}

async fn workspaces(State(app): State<Arc<AppState>>) -> Json<Vec<WorkspaceOut>> {
    let handles = app.workspaces.read().await.clone();
    let mut out = Vec::new();
    for h in handles {
        let item = with_ws(h, |inner| {
            let g = inner.graph();
            let root = g.root().and_then(|r| g.node(r));
            WorkspaceOut {
                id: inner.ws.id.clone(),
                name: inner.ws.name.clone(),
                root: inner.ws.root.display().to_string(),
                version: inner.log.version(),
                files: root.map_or(0, |n| n.files),
                lines: root.map_or(0, |n| n.lines),
                changes: root.map_or(0, |n| n.changes),
                repos: inner
                    .ws
                    .repos()
                    .into_iter()
                    .map(|r| {
                        let n = g.node(r.id);
                        RepoOut {
                            id: r.id.to_string(),
                            name: r.name,
                            path: r.path,
                            branch: r.branch,
                            sha: r.sha,
                            error: r.error,
                            files: n.map_or(0, |n| n.files),
                            changes: n.map_or(0, |n| n.changes),
                        }
                    })
                    .collect(),
            }
        })
        .await;
        out.extend(item);
    }
    Json(out)
}

#[derive(Deserialize)]
struct SearchQuery {
    ws: String,
    q: String,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct Hit {
    id: String,
    kind: String,
    name: String,
    path: String,
    /// IDs from the workspace down to the hit, for fly-to.
    lineage: Vec<String>,
}

async fn search(State(app): State<Arc<AppState>>, Query(q): Query<SearchQuery>) -> Response {
    let Some(h) = app.find(&q.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let limit = q.limit.unwrap_or(20).min(100);
    let hits = with_ws(h, move |inner| {
        let g = inner.graph();
        g.search(&q.q, limit)
            .into_iter()
            .filter_map(|id| {
                let n = g.node(id)?;
                Some(Hit {
                    id: id.to_string(),
                    kind: format!("{:?}", n.kind).to_lowercase(),
                    name: n.name.clone(),
                    path: g.display_path(id),
                    lineage: g.lineage(id).iter().map(NodeId::to_string).collect(),
                })
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Json(hits).into_response()
}

#[derive(Serialize)]
struct Crumb {
    id: String,
    name: String,
    kind: String,
}

#[derive(Serialize)]
struct CommitOut {
    sha: String,
    author: String,
    time: i64,
    subject: String,
}

async fn node(
    State(app): State<Arc<AppState>>,
    Path((ws, id)): Path<(String, String)>,
) -> Response {
    let (Some(h), Ok(nid)) = (app.find(&ws).await, id.parse::<NodeId>()) else {
        return error(StatusCode::NOT_FOUND, "No such node.");
    };
    let out = with_ws(h, move |inner| {
        let g = inner.graph();
        let wire = inner.wire(nid)?.clone();
        let lineage = g
            .lineage(nid)
            .into_iter()
            .filter_map(|i| g.node(i))
            .map(|n| Crumb {
                id: n.id.to_string(),
                name: n.name.clone(),
                kind: format!("{:?}", n.kind).to_lowercase(),
            })
            .collect::<Vec<_>>();
        let commits = inner
            .ws
            .log(nid, 8)
            .unwrap_or_default()
            .into_iter()
            .map(|c| CommitOut {
                sha: c.sha,
                author: c.author,
                time: c.time,
                subject: c.subject,
            })
            .collect::<Vec<_>>();
        Some(json!({
            "node": wire,
            "path": g.display_path(nid),
            "lineage": lineage,
            "commits": commits,
        }))
    })
    .await
    .flatten();
    match out {
        Some(v) => Json(v).into_response(),
        None => error(StatusCode::NOT_FOUND, "No such node."),
    }
}

async fn tidy(State(app): State<Arc<AppState>>, Path(ws): Path<String>) -> Response {
    let Some(h) = app.find(&ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let version = tokio::task::spawn_blocking(move || h.tidy())
        .await
        .unwrap_or(0);
    Json(json!({ "version": version })).into_response()
}

async fn reload(State(app): State<Arc<AppState>>) -> Response {
    app.load_registry().await;
    let ids: Vec<String> = app
        .workspaces
        .read()
        .await
        .iter()
        .map(|w| w.id.clone())
        .collect();
    Json(json!({ "workspaces": ids })).into_response()
}

async fn code(State(app): State<Arc<AppState>>) -> Response {
    match app.new_code() {
        Ok(code) => Json(json!({ "code": code })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[derive(Deserialize)]
struct SessionIn {
    code: String,
}

async fn session(State(app): State<Arc<AppState>>, Json(body): Json<SessionIn>) -> Response {
    if app.redeem_code(&body.code) {
        Json(json!({ "token": app.token })).into_response()
    } else {
        error(
            StatusCode::UNAUTHORIZED,
            "This link has expired. Run `braid open` again.",
        )
    }
}

async fn shutdown(State(app): State<Arc<AppState>>) -> Response {
    app.shutdown.notify_one();
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

#[derive(Deserialize)]
struct SessionsQuery {
    ws: String,
}

async fn sessions(State(app): State<Arc<AppState>>, Query(q): Query<SessionsQuery>) -> Response {
    let list = crate::state::lock(&app.agents.fleet).wire(&q.ws, crate::agents::now_ms());
    Json(list).into_response()
}

async fn seen(State(app): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    if crate::state::lock(&app.agents.fleet).by_id(&id).is_none() {
        return error(StatusCode::NOT_FOUND, "No such session.");
    }
    app.agents.send(crate::agents::Job::Seen(id));
    Json(json!({ "ok": true })).into_response()
}

/// Brings the session's terminal forward. It never types into it: answers
/// happen in the agent's own window.
async fn focus(State(app): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    let terminal = crate::state::lock(&app.agents.fleet)
        .by_id(&id)
        .map(|s| (s.terminal.clone(), s.cwd.display().to_string()));
    let Some((terminal, cwd)) = terminal else {
        return error(StatusCode::NOT_FOUND, "No such session.");
    };
    let (focused, message) = tokio::task::spawn_blocking(move || crate::agents::focus(&terminal))
        .await
        .unwrap_or((false, "Braid can't bring this terminal forward.".into()));
    Json(json!({ "focused": focused, "message": message, "cwd": cwd })).into_response()
}
