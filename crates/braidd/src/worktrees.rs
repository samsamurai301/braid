//! Worktree per task in the daemon: each workspace's worktree list, kept
//! fresh from the watcher and pushed to clients as a `worktrees` frame, and
//! the panel's actions (create, set up, park, remove) through
//! `braid_ws::worktree`, the same lifecycle `braid wt` uses.
//!
//! The panel sends no commands to run: setup is the repo's own `setup`
//! from `braid.toml`, and names and bases are checked by the lifecycle
//! before they reach git.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::run::Live;
use braid_graph::RepoInfo;
use braid_stream::WireWorktree;
use braid_ws::worktree::{self, Worktree, WorktreeStatus};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

use crate::state::{AppState, WsHandle, lock};

/// Let a burst of events land before reading git.
const SETTLE: Duration = Duration::from_millis(300);
/// While someone is watching, look again this often even without events,
/// for edits the watcher can't see.
const FALLBACK: Duration = Duration::from_secs(30);

pub struct Worktrees {
    /// Workspace ID → its worktrees, as last sent.
    lists: Mutex<HashMap<String, Vec<WireWorktree>>>,
    /// The ID of a workspace whose worktrees changed.
    pub changed: broadcast::Sender<String>,
    /// Worktrees (canonical paths) whose setup is running.
    running: Mutex<HashSet<PathBuf>>,
    logs: PathBuf,
}

impl Worktrees {
    pub fn new(home: &Path) -> Self {
        Self {
            lists: Mutex::new(HashMap::new()),
            changed: broadcast::channel(64).0,
            running: Mutex::new(HashSet::new()),
            logs: home.join("logs").join("setup"),
        }
    }

    /// The workspace's worktrees as last read.
    pub fn list(&self, ws: &str) -> Vec<WireWorktree> {
        lock(&self.lists).get(ws).cloned().unwrap_or_default()
    }

    /// Drops what's known of a workspace no longer served.
    pub fn forget(&self, ws: &str) {
        lock(&self.lists).remove(ws);
    }

    fn log_path(&self, repo: &str, name: &str) -> PathBuf {
        let repo = worktree::slug(repo).unwrap_or_else(|| "repo".into());
        let name = worktree::slug(name).unwrap_or_else(|| "worktree".into());
        self.logs.join(repo).join(format!("{name}.log"))
    }
}

/// Keeps one workspace's list fresh: now, on every watcher hint, and now
/// and then while a client is subscribed.
pub fn start(app: Arc<AppState>, handle: Arc<WsHandle>) {
    tokio::spawn(async move {
        loop {
            if handle.is_closed() {
                app.worktrees.forget(&handle.id);
                return;
            }
            let (a, h) = (app.clone(), handle.clone());
            let _ = tokio::task::spawn_blocking(move || refresh(&a, &h)).await;
            loop {
                tokio::select! {
                    _ = handle.worktrees_dirty.notified() => break,
                    _ = tokio::time::sleep(FALLBACK) => {
                        if handle.tx.receiver_count() > 0 {
                            break;
                        }
                    }
                }
            }
            tokio::time::sleep(SETTLE).await;
        }
    });
}

/// Reads every repo's worktrees, watches their folders, and tells clients
/// if anything changed. Blocking.
pub fn refresh(app: &AppState, handle: &WsHandle) {
    let repos: Vec<RepoInfo> = handle
        .lock()
        .ws
        .repos()
        .into_iter()
        .filter(|r| r.error.is_none())
        .collect();
    let running = lock(&app.worktrees.running).clone();
    let mut out = Vec::new();
    let mut paths = HashSet::new();
    for repo in &repos {
        let list = match worktree::list(&repo.root) {
            Ok(list) => list,
            Err(e) => {
                // They haven't gone because git couldn't list them.
                tracing::debug!(repo = %repo.name, "can't list worktrees: {e}");
                let id = repo.id.to_string();
                for w in app.worktrees.list(&handle.id) {
                    if w.repo == id {
                        if !w.missing {
                            paths.insert(canonical(Path::new(&w.path)));
                        }
                        out.push(w);
                    }
                }
                continue;
            }
        };
        for wt in list.into_iter().filter(|w| !w.main) {
            let path = canonical(&wt.path);
            let status = worktree::status(&wt).unwrap_or_default();
            out.push(wire(app, repo, &wt, &status, running.contains(&path)));
            if !wt.missing {
                paths.insert(path);
            }
        }
    }
    out.sort_by(|a, b| (&a.repo_name, a.parked, &a.name).cmp(&(&b.repo_name, b.parked, &b.name)));
    let roots: Vec<PathBuf> = repos.iter().map(|r| canonical(&r.root)).collect();
    watch(handle, paths, &roots);
    let changed = {
        let mut lists = lock(&app.worktrees.lists);
        if lists.get(&handle.id) == Some(&out) {
            false
        } else {
            lists.insert(handle.id.clone(), out);
            true
        }
    };
    if changed {
        handle.overlaps_dirty.notify_one();
        let _ = app.worktrees.changed.send(handle.id.clone());
    }
}

/// Watches the folders of worktrees outside the repos (the repos are
/// watched already), so a save in one refreshes the list.
fn watch(handle: &WsHandle, paths: HashSet<PathBuf>, roots: &[PathBuf]) {
    let outside: HashSet<PathBuf> = paths
        .iter()
        .filter(|p| !roots.iter().any(|r| p.starts_with(r)))
        .cloned()
        .collect();
    let mut watched = lock(&handle.wt_watched);
    if let Some(watcher) = lock(&handle.watcher).as_mut() {
        use notify::Watcher;
        for p in outside.difference(&watched.clone()) {
            match watcher.watch(p, notify::RecursiveMode::Recursive) {
                Ok(()) => {
                    watched.insert(p.clone());
                }
                Err(e) => tracing::debug!(path = %p.display(), "can't watch worktree: {e}"),
            }
        }
        for p in watched.clone().difference(&outside) {
            let _ = watcher.unwatch(p);
            watched.remove(p);
        }
    }
    *lock(&handle.wt_paths) = paths;
}

fn wire(
    app: &AppState,
    repo: &RepoInfo,
    wt: &Worktree,
    s: &WorktreeStatus,
    running: bool,
) -> WireWorktree {
    let meta = wt.meta.as_ref();
    let last = meta.and_then(|m| m.setup.as_ref());
    let setup = if running {
        Some("running".to_string())
    } else {
        last.map(|r| if r.ok() { "ok" } else { "failed" }.to_string())
    };
    let log = app.worktrees.log_path(&repo.name, &wt.name);
    let count = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    WireWorktree {
        id: meta.map_or_else(|| wt.path.display().to_string(), |m| m.id.clone()),
        repo: repo.id.to_string(),
        repo_name: repo.name.clone(),
        name: wt.name.clone(),
        path: wt.path.display().to_string(),
        branch: wt.branch.clone(),
        base: meta.and_then(|m| m.base.clone()),
        parked: wt.parked(),
        missing: wt.missing,
        locked: wt.locked,
        braid: meta.is_some_and(|m| m.branch.is_some()),
        setup,
        setup_code: last.and_then(|r| r.code),
        setup_log: log.is_file().then(|| log.display().to_string()),
        changed: u32::try_from(s.changed).unwrap_or(u32::MAX),
        ahead: s.ahead_behind.map(|(a, _)| count(a)),
        behind: s.ahead_behind.map(|(_, b)| count(b)),
        created: meta.map_or(0, |m| m.created),
    }
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// The repo's `setup` command from `braid.toml`.
fn setup_command(handle: &WsHandle, repo: &RepoInfo) -> Option<String> {
    let manifest = handle.lock().ws.manifest_path().to_path_buf();
    let manifest = braid_ws::Manifest::load(&manifest).ok()?;
    manifest
        .repos()
        .find(|(_, e)| e.path == repo.path && e.name == repo.name)
        .or_else(|| manifest.repos().find(|(_, e)| e.path == repo.path))
        .and_then(|(_, e)| e.setup.clone())
        .filter(|s| !s.trim().is_empty())
}

/// Runs the repo's setup in the worktree at `path` on its own thread, its
/// output going to a log under `~/.braid/logs/setup`.
fn start_setup(
    app: Arc<AppState>,
    handle: Arc<WsHandle>,
    repo: RepoInfo,
    path: PathBuf,
    name: String,
    command: String,
) {
    let key = canonical(&path);
    if !lock(&app.worktrees.running).insert(key.clone()) {
        return;
    }
    handle.worktrees_dirty.notify_one();
    let log = app.worktrees.log_path(&repo.name, &name);
    let act = app.repos.activities.start(
        &app.repos.events,
        &handle.id,
        &repo.id.to_string(),
        &format!("Set up worktree {name}"),
    );
    let spawned = std::thread::Builder::new()
        .name("braid-setup".into())
        .spawn({
            let app = app.clone();
            let handle = handle.clone();
            let key = key.clone();
            let act = act.clone();
            move || {
                let file = Mutex::new(log_file(&log));
                let line = |l: &str| {
                    use std::io::Write;
                    if let Some(f) = lock(&file).as_mut() {
                        let _ = writeln!(f, "{l}");
                    }
                    act.line(l);
                };
                let live = Live {
                    line: Some(&line),
                    cancel: Some(&act.cancel),
                };
                let query = path.display().to_string();
                match act.watch(|| worktree::run_setup_live(&repo.root, &query, &command, live)) {
                    Ok((_, true)) => act.finish("cancelled", None),
                    Ok((run, _)) => act.finish(if run.ok() { "ok" } else { "failed" }, None),
                    Err(e) => {
                        tracing::warn!(worktree = %name, "setup didn't run: {e}");
                        act.finish("failed", Some(&e.to_string()));
                    }
                }
                lock(&app.worktrees.running).remove(&key);
                handle.worktrees_dirty.notify_one();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("can't start setup: {e}");
        act.finish("failed", Some(&e.to_string()));
        lock(&app.worktrees.running).remove(&key);
    }
}

fn log_file(log: &Path) -> Option<std::fs::File> {
    log.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::File::create(log))
        .inspect_err(|e| tracing::warn!(log = %log.display(), "can't write the setup log: {e}"))
        .ok()
}

/// Runs a worktree operation off the async threads as an activity, so the
/// panel lists the git commands behind it.
async fn as_activity<T: Send + 'static>(
    app: &AppState,
    ws: &str,
    repo: &RepoInfo,
    title: &str,
    f: impl FnOnce() -> braid_ws::Result<T> + Send + 'static,
) -> Result<braid_ws::Result<T>, tokio::task::JoinError> {
    let act = app
        .repos
        .activities
        .start_fixed(&app.repos.events, ws, &repo.id.to_string(), title);
    let worker = act.clone();
    let done = tokio::task::spawn_blocking(move || worker.watch(f)).await;
    match &done {
        Ok(Ok(_)) => act.finish("ok", None),
        Ok(Err(e)) => act.finish("failed", Some(&e.to_string())),
        Err(_) => act.finish("failed", Some("Braid's worker stopped.")),
    }
    done
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// The answer for a lifecycle error: what the person can do about it.
fn ws_error(err: braid_ws::Error) -> Response {
    use braid_ws::Error as E;
    match err {
        E::WouldLoseWork { name, loss } => (
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("{name} has {}.", loss.describe()),
                "uncommitted": loss.uncommitted,
                "commits": loss.commits,
            })),
        )
            .into_response(),
        e @ E::WorktreeLocked(_) => error(StatusCode::CONFLICT, &e.to_string()),
        e @ (E::WorktreeExists(_) | E::BranchExists(_) | E::BranchInUse { .. }) => {
            error(StatusCode::CONFLICT, &e.to_string())
        }
        e @ (E::BadWorktreeName(_) | E::NoBase(_) | E::MainCheckout(_)) => {
            error(StatusCode::BAD_REQUEST, &e.to_string())
        }
        e @ (E::NoSuchWorktree { .. } | E::AmbiguousWorktree { .. } | E::NoSuchBranch(_)) => {
            error(StatusCode::NOT_FOUND, &e.to_string())
        }
        e => {
            tracing::warn!("worktree action failed: {e}");
            error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string())
        }
    }
}

fn find_repo(handle: &WsHandle, id: &str) -> Option<RepoInfo> {
    handle
        .lock()
        .ws
        .repos()
        .into_iter()
        .find(|r| r.id.to_string() == id && r.error.is_none())
}

/// The workspace repo holding the worktree at `path`, which must be one of
/// its linked worktrees: the panel can't act on any other folder.
fn locate(handle: &WsHandle, path: &str) -> Option<(RepoInfo, Worktree)> {
    let target = canonical(Path::new(path));
    let repos = handle.lock().ws.repos();
    repos
        .into_iter()
        .filter(|r| r.error.is_none())
        .find_map(|r| {
            let list = worktree::list(&r.root).ok()?;
            let wt = list
                .into_iter()
                .find(|w| !w.main && (w.path == Path::new(path) || canonical(&w.path) == target))?;
            Some((r, wt))
        })
}

async fn find_worktree(handle: &Arc<WsHandle>, path: &str) -> Option<(RepoInfo, Worktree)> {
    let (h, path) = (handle.clone(), path.to_string());
    tokio::task::spawn_blocking(move || locate(&h, &path))
        .await
        .ok()
        .flatten()
}

#[derive(Deserialize)]
pub struct ListQuery {
    ws: String,
    /// Read git now instead of answering from the last read: for a client
    /// that has just opened the panel, or a machine where watching fails.
    #[serde(default)]
    fresh: bool,
}

pub async fn list(State(app): State<Arc<AppState>>, Query(q): Query<ListQuery>) -> Response {
    let Some(h) = app.find(&q.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    if q.fresh || !lock(&app.worktrees.lists).contains_key(&h.id) {
        let a = app.clone();
        let _ = tokio::task::spawn_blocking(move || refresh(&a, &h)).await;
    }
    Json(app.worktrees.list(&q.ws)).into_response()
}

#[derive(Deserialize)]
pub struct CreateIn {
    ws: String,
    /// The repo node.
    repo: String,
    /// The task's name. With `branch` it only names the folder, and may be
    /// empty.
    name: String,
    /// A branch or commit to start from; the repo's default branch if None.
    from: Option<String>,
    /// Check out this branch (`feat`, or `origin/feat`) instead of making
    /// one for the task.
    #[serde(default)]
    branch: Option<String>,
    /// Run the repo's setup (default true).
    setup: Option<bool>,
}

pub async fn create(State(app): State<Arc<AppState>>, Json(body): Json<CreateIn>) -> Response {
    let Some(h) = app.find(&body.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let Some(repo) = find_repo(&h, &body.repo) else {
        return error(StatusCode::NOT_FOUND, "No such repo.");
    };
    let from = body.from.filter(|f| !f.trim().is_empty());
    let branch = body.branch.filter(|b| !b.trim().is_empty());
    let (root, name) = (repo.root.clone(), body.name.clone());
    let title = match &branch {
        Some(b) => format!("Check out {} as a worktree", b.trim()),
        None => format!("Create worktree {}", name.trim()),
    };
    let created = as_activity(&app, &h.id, &repo, &title, move || match branch {
        Some(b) => worktree::check_out(&root, Some(&name), &b),
        None => worktree::create(&root, &name, from.as_deref().map(str::trim)),
    })
    .await;
    let wt = match created {
        Ok(Ok(wt)) => wt,
        Ok(Err(e)) => return ws_error(e),
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Creating the worktree failed.",
            );
        }
    };
    let command = setup_command(&h, &repo).filter(|_| body.setup != Some(false));
    if let Some(command) = command.clone() {
        start_setup(
            app.clone(),
            h.clone(),
            repo.clone(),
            wt.path.clone(),
            wt.name.clone(),
            command,
        );
    }
    let at = wt.clone();
    let status = tokio::task::spawn_blocking(move || worktree::status(&at))
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_default();
    let out = wire(&app, &repo, &wt, &status, command.is_some());
    h.worktrees_dirty.notify_one();
    (StatusCode::CREATED, Json(out)).into_response()
}

#[derive(Deserialize)]
pub struct ParkIn {
    ws: String,
    path: String,
    parked: bool,
}

pub async fn park(State(app): State<Arc<AppState>>, Json(body): Json<ParkIn>) -> Response {
    let Some(h) = app.find(&body.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let Some((repo, wt)) = find_worktree(&h, &body.path).await else {
        return ws_error(no_such(&body.path));
    };
    let title = format!(
        "{} worktree {}",
        if body.parked { "Park" } else { "Unpark" },
        wt.name
    );
    let root = repo.root.clone();
    let done = as_activity(&app, &h.id, &repo, &title, move || {
        let query = wt.path.display().to_string();
        worktree::set_parked(&root, &query, body.parked).map(|_| ())
    })
    .await;
    h.worktrees_dirty.notify_one();
    match done {
        Ok(Ok(())) => Json(json!({ "ok": true })).into_response(),
        Ok(Err(e)) => ws_error(e),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "Parking failed."),
    }
}

#[derive(Deserialize)]
pub struct PathIn {
    ws: String,
    path: String,
    #[serde(default)]
    force: bool,
}

pub async fn setup(State(app): State<Arc<AppState>>, Json(body): Json<PathIn>) -> Response {
    let Some(h) = app.find(&body.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let Some((repo, wt)) = find_worktree(&h, &body.path).await else {
        return ws_error(no_such(&body.path));
    };
    let Some(command) = setup_command(&h, &repo) else {
        return error(
            StatusCode::BAD_REQUEST,
            &format!(
                "{} has no setup command. Add one to its repo entry in braid.toml, e.g. setup = \"pnpm install\".",
                repo.name
            ),
        );
    };
    start_setup(app.clone(), h, repo, wt.path, wt.name, command);
    (StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response()
}

pub async fn remove(State(app): State<Arc<AppState>>, Json(body): Json<PathIn>) -> Response {
    let Some(h) = app.find(&body.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let running = lock(&app.worktrees.running).contains(&canonical(Path::new(&body.path)));
    if running {
        return error(
            StatusCode::CONFLICT,
            "Setup is still running in this worktree. Remove it once setup finishes.",
        );
    }
    let Some((repo, wt)) = find_worktree(&h, &body.path).await else {
        return ws_error(no_such(&body.path));
    };
    let title = format!("Remove worktree {}", wt.name);
    let root = repo.root.clone();
    let done = as_activity(&app, &h.id, &repo, &title, move || {
        let query = wt.path.display().to_string();
        worktree::remove(&root, &query, body.force)
    })
    .await;
    h.worktrees_dirty.notify_one();
    match done {
        Ok(Ok(r)) => Json(json!({
            "path": r.path.display().to_string(),
            "deleted_branch": r.deleted_branch,
            "kept_branch": r.kept_branch,
        }))
        .into_response(),
        Ok(Err(e)) => ws_error(e),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Removing the worktree failed.",
        ),
    }
}

fn no_such(path: &str) -> braid_ws::Error {
    braid_ws::Error::NoSuchWorktree {
        name: path.to_string(),
        repo: PathBuf::from("this workspace"),
    }
}
