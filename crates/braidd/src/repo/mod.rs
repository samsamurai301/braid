//! The git client in the daemon (ADR-013): `/v1/repos/{ws}/{repo}/…` reads
//! and writes for the Repository view, activities for every git command,
//! undo, and the `repo` and `activity` frames.
//!
//! A route reaches only repos the workspace already maps, and a linked
//! worktree (`?wt=`) only when git lists it for that repo. Writes wait for
//! the checkout's lock, so two clicks can't race git's own index lock.

pub mod activity;
mod ai;
mod commands;
mod editor;
pub mod fetch;
mod forge;
mod onmap;
mod patch;
mod reads;
mod tools;
pub mod undo;
mod writes;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{DefaultBodyLimit, Request};
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use braid_git::Repo;
use braid_git::ops::Outcome;
use braid_git::run::Live;
use braid_stream::WireActivity;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;

use crate::state::{AppState, lock};

/// Bodies can carry a whole resolved file or a patch.
const BODY_MAX: usize = 32 << 20;

#[derive(Clone, Debug)]
pub enum RepoEvent {
    Changed { ws: String, repo: String },
    Activity(WireActivity),
}

/// The notes ref's SHA when read, and the commits it notes.
type AiMarks = (Option<String>, Arc<HashSet<String>>);

pub struct Repos {
    pub events: broadcast::Sender<RepoEvent>,
    pub activities: activity::Activities,
    pub undo: undo::Log,
    locks: Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>,
    /// Repo → (notes ref SHA, commits with an AI note).
    ai: Mutex<HashMap<PathBuf, AiMarks>>,
    pub quiet: fetch::Quiet,
    opened: Arc<Opened>,
    /// Repos whose commit graph was seen to since the daemon started.
    graphed: Mutex<HashSet<PathBuf>>,
    /// Checkout → the index last looked at for a slow status.
    refreshed: Mutex<HashMap<PathBuf, (SystemTime, u64)>>,
}

/// Checkouts found to be repos, and when. Checking that one is takes a
/// process, so it's done once a minute instead of before every command.
#[derive(Debug, Default)]
pub struct Opened(Mutex<HashMap<PathBuf, (Repo, Instant)>>);

const OPENED: Duration = Duration::from_secs(60);

impl Opened {
    pub fn with<T>(
        &self,
        at: &Path,
        f: impl FnOnce(&Repo) -> braid_git::Result<T>,
    ) -> braid_git::Result<T> {
        let known = lock(&self.0)
            .get(at)
            .filter(|(_, when)| when.elapsed() < OPENED)
            .map(|(repo, _)| repo.clone());
        let repo = match known {
            Some(repo) => repo,
            None => {
                let repo = Repo::open(at)?;
                lock(&self.0).insert(at.to_path_buf(), (repo.clone(), Instant::now()));
                repo
            }
        };
        f(&repo).map_err(|e| {
            // Maybe it isn't a repo any more: then that's what went wrong.
            lock(&self.0).remove(at);
            match e {
                braid_git::Error::Failed { .. } => Repo::open(at).err().unwrap_or(e),
                e => e,
            }
        })
    }
}

/// A log slower than this has no commit graph to go by, or an old one.
const SLOW_LOG: Duration = Duration::from_millis(100);
/// A status slower than this may be reading files it knew before.
const SLOW_STATUS: Duration = Duration::from_millis(75);

impl Repos {
    pub fn new(home: &Path) -> Self {
        Self {
            events: broadcast::channel(256).0,
            activities: activity::Activities::default(),
            undo: undo::Log::new(home),
            locks: Mutex::new(HashMap::new()),
            ai: Mutex::new(HashMap::new()),
            quiet: fetch::Quiet::default(),
            opened: Arc::default(),
            graphed: Mutex::default(),
            refreshed: Mutex::default(),
        }
    }

    /// After a slow status: has git note in the background which files it
    /// needn't read again, once for each state of the index and never while
    /// a write runs.
    pub fn after_status(&self, at: &Path, repo: &Repo, took: Duration) {
        if took < SLOW_STATUS {
            return;
        }
        let Some(stamp) = repo.index_stamp() else {
            return;
        };
        if lock(&self.refreshed).insert(at.to_path_buf(), stamp) == Some(stamp) {
            return;
        }
        let (gate, repo) = (self.lock_for(at), repo.clone());
        std::thread::spawn(move || {
            if let Ok(_guard) = gate.try_lock()
                && let Err(e) = repo.refresh_index()
            {
                tracing::debug!("the index of {}: {e}", repo.root().display());
            }
        });
    }

    /// After a log of a repo with more commits than were asked for: if it
    /// was slow, writes git's commit graph in the background, once.
    pub fn after_log(&self, repo: &Repo, took: Duration) {
        if took < SLOW_LOG || !lock(&self.graphed).insert(repo.root().to_path_buf()) {
            return;
        }
        let repo = repo.clone();
        std::thread::spawn(move || match repo.write_commit_graph() {
            Ok(true) => tracing::info!("wrote the commit graph of {}", repo.root().display()),
            Ok(false) => {}
            Err(e) => tracing::warn!("no commit graph for {}: {e}", repo.root().display()),
        });
    }

    /// Tells clients a repo changed.
    pub fn changed(&self, ws: &str, repo: &str) {
        let _ = self.events.send(RepoEvent::Changed {
            ws: ws.to_string(),
            repo: repo.to_string(),
        });
    }

    fn lock_for(&self, at: &Path) -> Arc<tokio::sync::Mutex<()>> {
        lock(&self.locks)
            .entry(at.to_path_buf())
            .or_default()
            .clone()
    }

    /// Commits with a note in `refs/notes/ai`, cached until the notes ref
    /// moves.
    pub fn ai_marks(&self, repo: &Repo) -> Arc<HashSet<String>> {
        let key = repo.root().to_path_buf();
        let tip = repo.ref_target(braid_prov::AI_REF).ok().flatten();
        if let Some((cached_tip, set)) = lock(&self.ai).get(&key)
            && *cached_tip == tip
        {
            return set.clone();
        }
        let set: Arc<HashSet<String>> = Arc::new(match &tip {
            Some(_) => repo
                .noted_commits(braid_prov::AI_REF)
                .unwrap_or_default()
                .into_iter()
                .collect(),
            None => HashSet::new(),
        });
        lock(&self.ai).insert(key, (tip, set.clone()));
        set
    }
}

pub fn routes() -> Router<Arc<AppState>> {
    let r = "/v1/repos/{ws}/{repo}";
    Router::new()
        .route(&format!("{r}/state"), get(reads::state))
        .route(&format!("{r}/status"), get(reads::status))
        .route(&format!("{r}/refs"), get(reads::refs))
        .route(&format!("{r}/log"), get(reads::log))
        .route(&format!("{r}/commit/{{sha}}"), get(reads::commit))
        .route(&format!("{r}/diff"), get(reads::diff))
        .route(&format!("{r}/compare"), get(reads::compare))
        .route(&format!("{r}/map"), get(onmap::get))
        .route(&format!("{r}/blob"), get(reads::blob))
        .route(&format!("{r}/blame"), get(reads::blame))
        .route(&format!("{r}/history"), get(reads::history))
        .route(&format!("{r}/reflog"), get(reads::reflog))
        .route(&format!("{r}/conflict"), get(reads::conflict))
        .route(&format!("{r}/rebase/plan"), get(reads::rebase_plan))
        .route(&format!("{r}/message"), get(reads::message))
        .route(&format!("{r}/files"), get(reads::files))
        .route(&format!("{r}/patch"), get(patch::get))
        .route(
            &format!("{r}/undo"),
            get(reads::undo_list).post(writes::undo),
        )
        .route(&format!("{r}/stage"), post(writes::stage))
        .route(&format!("{r}/unstage"), post(writes::unstage))
        .route(&format!("{r}/discard"), post(writes::discard))
        .route(&format!("{r}/lines"), post(writes::lines))
        .route(&format!("{r}/commit"), post(writes::commit))
        .route(&format!("{r}/checkout"), post(writes::checkout))
        .route(&format!("{r}/branch/create"), post(writes::branch_create))
        .route(&format!("{r}/branch/rename"), post(writes::branch_rename))
        .route(&format!("{r}/branch/delete"), post(writes::branch_delete))
        .route(
            &format!("{r}/branch/upstream"),
            post(writes::branch_upstream),
        )
        .route(&format!("{r}/branch/ff"), post(writes::branch_ff))
        .route(&format!("{r}/tag"), get(tools::tag))
        .route(&format!("{r}/tag/create"), post(writes::tag_create))
        .route(&format!("{r}/tag/delete"), post(writes::tag_delete))
        .route(&format!("{r}/tag/push"), post(writes::tag_push))
        .route(&format!("{r}/merge"), post(writes::merge))
        .route(&format!("{r}/rebase"), post(writes::rebase))
        .route(&format!("{r}/cherry-pick"), post(writes::cherry_pick))
        .route(&format!("{r}/revert"), post(writes::revert))
        .route(&format!("{r}/reset"), post(writes::reset))
        .route(&format!("{r}/reset-file"), post(writes::reset_file))
        .route(&format!("{r}/stash/push"), post(writes::stash_push))
        .route(&format!("{r}/stash/apply"), post(writes::stash_apply))
        .route(&format!("{r}/stash/drop"), post(writes::stash_drop))
        .route(&format!("{r}/op"), post(writes::op))
        .route(&format!("{r}/resolve"), post(writes::resolve))
        .route(&format!("{r}/remote/add"), post(writes::remote_add))
        .route(&format!("{r}/remote/edit"), post(writes::remote_edit))
        .route(&format!("{r}/remote/remove"), post(writes::remote_remove))
        .route(&format!("{r}/remote/test"), post(writes::remote_test))
        .route(
            &format!("{r}/remote/delete-branch"),
            post(writes::remote_delete_branch),
        )
        .route(&format!("{r}/fetch"), post(writes::fetch))
        .route(&format!("{r}/pull"), post(writes::pull))
        .route(&format!("{r}/push"), post(writes::push))
        .route(&format!("{r}/push/branches"), post(writes::push_branches))
        .route(&format!("{r}/bisect"), post(writes::bisect))
        .route(&format!("{r}/ignore"), post(writes::ignore))
        .route(&format!("{r}/patch/apply"), post(patch::apply))
        .route(&format!("{r}/patch/check"), post(patch::check))
        .route(&format!("{r}/patch/save"), post(patch::save))
        .route(&format!("{r}/submodule"), post(writes::submodule))
        .route(&format!("{r}/submodule/open"), post(tools::submodule_open))
        .route(&format!("{r}/push/submodules"), get(tools::push_submodules))
        .route(&format!("{r}/lfs"), get(tools::lfs).post(tools::lfs_write))
        .route(&format!("{r}/lfs/locks"), get(tools::lfs_locks))
        .route(&format!("{r}/flow"), get(tools::flow))
        .route(&format!("{r}/flow/init"), post(tools::flow_init))
        .route(&format!("{r}/flow/start"), post(tools::flow_start))
        .route(&format!("{r}/flow/finish"), post(tools::flow_finish))
        .route(&format!("{r}/commands"), get(commands::list))
        .route(&format!("{r}/commands/trust"), post(commands::trust))
        .route(&format!("{r}/commands/run"), post(commands::run))
        .route(&format!("{r}/stats"), get(tools::stats))
        .route(&format!("{r}/branches/stale"), get(tools::stale))
        .route(&format!("{r}/predict"), get(tools::predict))
        .route(&format!("{r}/stash/rename"), post(tools::stash_rename))
        .route(&format!("{r}/external"), post(tools::external))
        .route(&format!("{r}/open"), post(tools::open))
        .route(&format!("{r}/editor"), get(editor::get).post(editor::set))
        .route(&format!("{r}/forge"), get(forge::forge))
        .route(&format!("{r}/prs"), get(forge::prs))
        .route(&format!("{r}/pr/create"), post(forge::create))
        .route(&format!("{r}/pr/checkout"), post(forge::checkout))
        .route(&format!("{r}/ai/message"), post(ai::message))
        .route(&format!("{r}/ai/review"), post(ai::review))
        .route("/v1/ai/agents", get(ai::agents))
        .route("/v1/init", post(tools::init))
        .route(&format!("{r}/ignore/match"), get(reads::ignore_match))
        .route(
            &format!("{r}/ignore/templates"),
            get(tools::ignore_templates),
        )
        .route(
            &format!("{r}/ignore/template"),
            post(tools::ignore_template),
        )
        .route("/v1/clone", post(writes::clone))
        .route("/v1/forge/repos", get(forge::repos))
        .route("/v1/fetch", post(fetch::fetch_all))
        .route(
            "/v1/settings/git",
            get(fetch::git_settings).post(fetch::set_git_settings),
        )
        .route("/v1/repos/{ws}", get(reads::briefs))
        .route("/v1/activity", get(reads::activity_list))
        .route("/v1/activity/{id}/cancel", post(writes::activity_cancel))
        .layer(DefaultBodyLimit::max(BODY_MAX))
        .layer(axum::middleware::from_fn(to_the_end))
}

/// Runs every write to its end, also when the page that asked for it is
/// closed meanwhile: git goes on regardless, so its lock, its activity and
/// its undo entry must too. Notes the activity ID the client picked.
async fn to_the_end(req: Request, next: Next) -> Response {
    if req.method() != Method::POST {
        return next.run(req).await;
    }
    let id = req
        .headers()
        .get("x-braid-activity")
        .and_then(|v| v.to_str().ok())
        .filter(|v| (4..=64).contains(&v.len()))
        .filter(|v| v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        .map(str::to_string);
    let done = tokio::spawn(activity::WANTED.scope(id, next.run(req))).await;
    done.unwrap_or_else(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."))
}

/// `?wt=` on every repo route.
#[derive(Deserialize, Default)]
pub struct At {
    pub wt: Option<String>,
}

/// A checkout the routes may act on.
#[derive(Clone, Debug)]
pub struct Target {
    pub ws: String,
    /// The repo's node ID.
    pub repo: String,
    /// The checkout: the repo's own, or a linked worktree.
    pub at: PathBuf,
    opened: Arc<Opened>,
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Resolves `{ws}/{repo}` and `?wt=` to a checkout the workspace maps.
pub async fn target(
    app: &AppState,
    ws: &str,
    repo: &str,
    wt: Option<String>,
) -> Result<Target, Response> {
    let Some(h) = app.find(ws).await else {
        return Err(err(StatusCode::NOT_FOUND, "No such workspace."));
    };
    let root = h
        .lock()
        .ws
        .repos()
        .into_iter()
        .find(|r| r.id.to_string() == repo && r.error.is_none())
        .map(|r| r.root);
    let Some(root) = root else {
        return Err(err(
            StatusCode::NOT_FOUND,
            "No such repo in this workspace.",
        ));
    };
    let at = match wt.filter(|w| !w.is_empty()) {
        None => canonical(&root),
        Some(w) => {
            let wanted = canonical(Path::new(&w));
            let found = tokio::task::spawn_blocking(move || {
                let list = Repo::open(&root).and_then(|r| r.worktrees()).ok()?;
                list.into_iter()
                    .map(|e| canonical(&e.path))
                    .find(|p| *p == wanted)
            })
            .await
            .ok()
            .flatten();
            match found {
                Some(p) => p,
                None => {
                    return Err(err(
                        StatusCode::NOT_FOUND,
                        "That folder isn't a worktree of this repo.",
                    ));
                }
            }
        }
    };
    Ok(Target {
        ws: ws.to_string(),
        repo: repo.to_string(),
        at,
        opened: app.repos.opened.clone(),
    })
}

pub fn err(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

/// A git error as the person should read it: what went wrong and what to
/// do, with git's own words kept as `output`.
pub fn git_err(e: braid_git::Error, activity: Option<String>) -> Response {
    use braid_git::Error as E;
    match e {
        E::Invalid(m) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": m, "activity": activity })),
        )
            .into_response(),
        E::Stale => (
            StatusCode::CONFLICT,
            Json(json!({ "error": E::Stale.to_string(), "activity": activity })),
        )
            .into_response(),
        E::Unmerged(ref list) => {
            let list: Vec<_> = list
                .iter()
                .map(|(name, n)| json!({ "name": name, "commits": n }))
                .collect();
            (
                StatusCode::CONFLICT,
                Json(json!({ "error": e.to_string(), "unmerged": list, "activity": activity })),
            )
                .into_response()
        }
        E::InTheWay(ref files) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": e.to_string(), "in_the_way": files, "activity": activity })),
        )
            .into_response(),
        E::Untracked(_) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": e.to_string(), "activity": activity })),
        )
            .into_response(),
        E::Cancelled => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "Cancelled.", "cancelled": true, "activity": activity })),
        )
            .into_response(),
        E::Failed { stderr, .. } => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": friendly(&stderr), "output": stderr, "activity": activity })),
        )
            .into_response(),
        E::NotARepo(p) => err(
            StatusCode::NOT_FOUND,
            &format!("{} is not a git repo.", p.display()),
        ),
        other => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": other.to_string(), "activity": activity })),
        )
            .into_response(),
    }
}

/// What went wrong, in one line for the person.
fn words(e: &braid_git::Error) -> String {
    match e {
        braid_git::Error::Failed { stderr, .. } => friendly(stderr),
        other => other.to_string(),
    }
}

/// Plain words for git's most common failures.
pub fn friendly(stderr: &str) -> String {
    let s = stderr;
    let has = |n: &str| s.contains(n);
    if has("Authentication failed")
        || has("could not read Username")
        || has("terminal prompts disabled")
        || has("Permission denied (publickey")
    {
        return "Git couldn't sign in to the remote. Set up a credential helper or an SSH key, then try again.".into();
    }
    if has("stale info") {
        return "The remote moved since you last fetched. Fetch, then push again.".into();
    }
    if has("[rejected]") || has("non-fast-forward") || has("fetch first") {
        return "The remote has commits you don't have. Pull first, or push with lease.".into();
    }
    if has("Could not resolve host") || has("Connection refused") || has("Network is unreachable") {
        return "Git can't reach the remote. Check the network and the remote's URL.".into();
    }
    if has("would be overwritten by") {
        return "Your local changes would be overwritten. Commit or stash them first.".into();
    }
    if has("Please tell me who you are")
        || has("Author identity unknown")
        || has("empty ident name")
    {
        return "Git doesn't know who you are. Set user.name and user.email, then try again."
            .into();
    }
    if has("gpg failed to sign")
        || has("cannot run gpg")
        || has("failed to write commit object") && has("sign")
    {
        return "Git couldn't sign the commit. Check your signing setup, or commit without signing.".into();
    }
    if has("nothing to commit") || has("no changes added to commit") {
        return "There is nothing staged to commit.".into();
    }
    if has("not something we can merge") {
        return "Git can't find that branch or commit to merge.".into();
    }
    if has("hook") && (has("pre-commit") || has("commit-msg")) {
        return "A hook stopped the commit. Its output is below.".into();
    }
    // Git ends with these when a remote doesn't answer, after the reason.
    let vague = |l: &&str| {
        l.contains("Could not read from remote repository") || l.contains("could not fetch ")
    };
    let line = s
        .lines()
        .rev()
        .map(str::trim)
        .filter(|l| !vague(l))
        .find(|l| l.starts_with("fatal:") || l.starts_with("error:"))
        .or_else(|| s.lines().map(str::trim).find(|l| !l.is_empty()))
        .unwrap_or("Git failed.");
    let line = line
        .trim_start_matches("fatal:")
        .trim_start_matches("error:")
        .trim();
    let mut out = line.to_string();
    if let Some(first) = out.get(..1) {
        out = first.to_uppercase() + &out[1..];
    }
    if !out.ends_with('.') {
        out.push('.');
    }
    out
}

/// What a write is, for the activity panel and undo.
pub struct Write {
    pub title: String,
    /// The kind of command. The panel shows the commands that really ran
    /// instead, and this only for a write Braid does itself (`edit …`).
    pub command: String,
    pub plan: undo::Plan,
}

#[derive(Serialize)]
struct WriteOut {
    ok: bool,
    activity: String,
    sha: Option<String>,
    conflicts: Vec<String>,
    undo: Option<String>,
    output: String,
}

/// Runs a write: waits for the checkout's lock, records an activity with
/// live output and cancel, notes what undo needs, and tells clients the
/// repo changed.
pub async fn run_write<F>(app: Arc<AppState>, t: Target, w: Write, f: F) -> Response
where
    F: FnOnce(&Repo, Live<'_>) -> braid_git::Result<Outcome> + Send + 'static,
{
    let act = app
        .repos
        .activities
        .start(&app.repos.events, &t.ws, &t.repo, &w.title);
    let gate = app.repos.lock_for(&t.at);
    let Some(_guard) = turn(&gate, &act).await else {
        act.finish("cancelled", None);
        return git_err(braid_git::Error::Cancelled, Some(act.id()));
    };
    let _asked = if fetch::talks_to_remotes(&w.command) {
        Some(app.repos.quiet.step_aside(&t.repo).await)
    } else {
        None
    };
    let worker = act.clone();
    let at = t.at.clone();
    let plan = w.plan.clone();
    let opened = t.opened.clone();
    let work = move |repo: &Repo| {
        let start = repo.op_start().ok().flatten();
        let before = undo::before(repo, &plan)?;
        let line = |l: &str| worker.line(l);
        let live = Live {
            line: Some(&line),
            cancel: Some(&worker.cancel),
        };
        let out = worker.watch(|| f(repo, live));
        // Even when it failed: some of it may have happened.
        let left = undo::record(repo, &plan, before, start.as_ref());
        Ok((out, left))
    };
    let done = tokio::task::spawn_blocking(move || opened.with(&at, work)).await;
    let done = done.map(|r| {
        r.and_then(|(out, left)| {
            let undo = left.map(|(title, action)| {
                app.repos
                    .undo
                    .push(&t.at, title.as_deref().unwrap_or(&w.title), action)
            });
            out.map(|o| (o, undo))
        })
    });
    app.repos.changed(&t.ws, &t.repo);
    let id = act.id();
    match done {
        Ok(Ok((out, undo))) => {
            if w.command.starts_with("edit ") && act.snapshot().command.is_empty() {
                act.ran(&w.command);
            }
            act.finish(if out.ok { "ok" } else { "failed" }, Some(&out.output));
            Json(WriteOut {
                ok: out.ok,
                activity: id,
                sha: out.sha,
                conflicts: out.conflicts,
                undo,
                output: out.output,
            })
            .into_response()
        }
        Ok(Err(e)) => {
            finish_with(&act, &e);
            git_err(e, Some(id))
        }
        Err(_) => {
            act.finish("failed", Some("Braid's worker stopped."));
            err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped.")
        }
    }
}

/// Waits until the checkout's other write has finished; None when this one
/// is cancelled first.
async fn turn<'a>(
    gate: &'a tokio::sync::Mutex<()>,
    act: &activity::Act,
) -> Option<tokio::sync::MutexGuard<'a, ()>> {
    if let Ok(guard) = gate.try_lock() {
        return Some(guard);
    }
    act.line("Waiting for the git command before it to finish.");
    // One place in the queue, kept: a commit asked for after a stage runs
    // after it.
    let mine = gate.lock();
    tokio::pin!(mine);
    loop {
        tokio::select! {
            guard = &mut mine => return Some(guard),
            () = tokio::time::sleep(Duration::from_millis(50)) => {
                if act.cancel.load(Ordering::Relaxed) {
                    return None;
                }
            }
        }
    }
}

/// How long a program that runs beside the client has to fail before Braid
/// answers that it's open.
pub const OPENING: Duration = Duration::from_millis(1500);

/// Runs something that changes nothing git keeps: an activity with output and
/// cancel, but no lock and no undo, so everything else keeps working
/// meanwhile. Answers when it has ended. Something that stays open until the
/// person closes it, like a diff or merge tool, has `opens`: it's answered
/// for once that has passed.
pub async fn run_beside<F>(
    app: Arc<AppState>,
    t: Target,
    w: Write,
    opens: Option<Duration>,
    f: F,
) -> Response
where
    F: FnOnce(&Repo, Live<'_>) -> braid_git::Result<Outcome> + Send + 'static,
{
    let act = app
        .repos
        .activities
        .start(&app.repos.events, &t.ws, &t.repo, &w.title);
    let id = act.id();
    let (tell, told) = tokio::sync::oneshot::channel();
    // A thread of its own: the daemon can stop while the tool is open.
    std::thread::spawn(move || {
        let line = |l: &str| act.line(l);
        let live = Live {
            line: Some(&line),
            cancel: Some(&act.cancel),
        };
        let done = act.watch(|| Repo::open(&t.at).and_then(|r| f(&r, live)));
        match &done {
            Ok(out) => act.finish(if out.ok { "ok" } else { "failed" }, Some(&out.output)),
            Err(e) => finish_with(&act, e),
        }
        // A merge tool leaves a resolved file behind.
        app.repos.changed(&t.ws, &t.repo);
        let _ = tell.send(done);
    });
    let told = match opens {
        Some(after) => tokio::time::timeout(after, told).await,
        None => Ok(told.await),
    };
    let out = match told {
        Ok(Ok(Err(e))) => return git_err(e, Some(id)),
        Ok(Ok(Ok(out))) if !out.ok => {
            let e = braid_git::Error::Failed {
                repo: PathBuf::new(),
                args: w.command,
                stderr: out.output,
            };
            return git_err(e, Some(id));
        }
        Ok(Ok(Ok(out))) => out.output,
        Ok(Err(_)) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
        // Still open.
        Err(_) => String::new(),
    };
    Json(WriteOut {
        ok: true,
        activity: id,
        sha: None,
        conflicts: Vec::new(),
        undo: None,
        output: out,
    })
    .into_response()
}

/// Ends an activity with what went wrong.
fn finish_with(act: &activity::Act, e: &braid_git::Error) {
    let state = if matches!(e, braid_git::Error::Cancelled) {
        "cancelled"
    } else {
        "failed"
    };
    let text = match e {
        braid_git::Error::Failed { stderr, .. } => stderr.clone(),
        other => other.to_string(),
    };
    act.finish(state, Some(&text));
}

/// Runs a read off the async threads.
pub async fn read<T, F>(t: &Target, f: F) -> Response
where
    T: Serialize + Send + 'static,
    F: FnOnce(&Repo) -> braid_git::Result<T> + Send + 'static,
{
    let at = t.at.clone();
    let opened = t.opened.clone();
    match tokio::task::spawn_blocking(move || opened.with(&at, f)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => git_err(e, None),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    }
}

#[cfg(test)]
mod tests {
    use super::friendly;

    #[test]
    fn common_failures_read_plainly() {
        assert!(friendly("fatal: Authentication failed for 'https://x'").contains("sign in"));
        assert!(friendly(" ! [rejected] main -> main (fetch first)").contains("Pull first"));
        assert_eq!(
            friendly("error: pathspec 'x' did not match"),
            "Pathspec 'x' did not match."
        );
        assert_eq!(friendly(""), "Git failed.");
        let gone = "fatal: '/x.git' does not appear to be a git repository\n\
                    fatal: Could not read from remote repository.\n\n\
                    Please make sure you have the correct access rights\n\
                    and the repository exists.\nerror: could not fetch origin\n";
        assert_eq!(
            friendly(gone),
            "'/x.git' does not appear to be a git repository."
        );
        let key = "Host key verification failed.\nfatal: Could not read from remote repository.";
        assert_eq!(friendly(key), "Host key verification failed.");
    }
}
