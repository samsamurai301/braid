//! Fetching every repo of a workspace: at once when asked, and in the
//! background once the person turned that on in `~/.braid/settings.toml`.
//! Off is the default: Braid makes no network call nobody configured.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::Repo;
use braid_git::run::Live;
use braid_ws::{Settings, settings};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::activity::Act;
use super::{err, finish_with, turn, words};
use crate::state::{AppState, lock};

/// Repos fetched side by side.
const AT_ONCE: usize = 4;
/// How often the background looks whether it's some repo's turn.
const LOOK_EVERY: Duration = Duration::from_secs(30);
/// A background fetch that takes longer is stopped, and tried again at the
/// repo's next turn.
const LONGEST: Duration = Duration::from_secs(300);

/// What fetches in the background, and what must not meet it: two commands
/// that move the same remote branches make one of them fail.
#[derive(Default)]
pub struct Quiet {
    now: Mutex<Now>,
    /// When each repo was last tried, by its folder.
    tried: Mutex<HashMap<PathBuf, Instant>>,
    /// One change of the settings file at a time.
    settings: Mutex<()>,
}

#[derive(Default)]
struct Now {
    /// Background fetches by repo ID.
    quiet: HashMap<String, Arc<Running>>,
    /// The person's own commands that talk to a remote, by repo ID.
    asked: HashMap<String, usize>,
}

struct Running {
    act: Arc<Act>,
    /// Held until it has ended.
    ends: Arc<tokio::sync::Mutex<()>>,
    /// Stopped for the person's own command, not by them.
    aside: AtomicBool,
}

/// The person's command is running; the background keeps away.
pub struct Asked<'a> {
    of: &'a Quiet,
    repo: String,
}

impl Drop for Asked<'_> {
    fn drop(&mut self) {
        let mut now = lock(&self.of.now);
        if let Some(n) = now.asked.get_mut(&self.repo) {
            *n -= 1;
            if *n == 0 {
                now.asked.remove(&self.repo);
            }
        }
    }
}

impl Quiet {
    /// Stops the repo's background fetch, and keeps the next one away until
    /// what this returns is dropped.
    pub async fn step_aside(&self, repo: &str) -> Asked<'_> {
        let running = {
            let mut now = lock(&self.now);
            *now.asked.entry(repo.to_string()).or_default() += 1;
            now.quiet.get(repo).cloned()
        };
        let asked = Asked {
            of: self,
            repo: repo.to_string(),
        };
        if let Some(r) = running {
            r.aside.store(true, Ordering::Relaxed);
            r.act.cancel.store(true, Ordering::Relaxed);
            let _ended = r.ends.lock().await;
        }
        asked
    }
}

/// Whether a command moves what a background fetch moves too.
pub fn talks_to_remotes(command: &str) -> bool {
    command.split(", ").any(|c| {
        !c.starts_with("git ")
            || ["git fetch", "git pull", "git push", "git remote"]
                .iter()
                .any(|r| c.starts_with(r))
    })
}

/// A repo of a workspace, to fetch.
struct One {
    ws: String,
    id: String,
    name: String,
    root: PathBuf,
}

async fn repos_of(app: &AppState, ws: Option<&str>) -> Vec<One> {
    let mut out = Vec::new();
    for h in app.workspaces.read().await.iter() {
        if ws.is_some_and(|w| w != h.id) {
            continue;
        }
        let repos = h.lock().ws.repos();
        out.extend(
            repos
                .into_iter()
                .filter(|r| r.error.is_none())
                .map(|r| One {
                    ws: h.id.clone(),
                    id: r.id.to_string(),
                    name: r.name,
                    root: super::canonical(&r.root),
                }),
        );
    }
    out
}

// Every repo, when asked --------------------------------------------------

#[derive(Deserialize)]
pub struct FetchAllIn {
    ws: String,
    #[serde(default)]
    prune: bool,
}

#[derive(Serialize, Default)]
struct FetchedAll {
    ok: bool,
    activity: String,
    /// Repos by name.
    fetched: Vec<String>,
    failed: Vec<Failed>,
    without_remotes: Vec<String>,
}

#[derive(Serialize)]
struct Failed {
    repo: String,
    error: String,
}

/// What became of one repo's fetch.
enum Fetch {
    Done,
    NoRemotes,
    Failed(braid_git::Error),
}

pub async fn fetch_all(State(app): State<Arc<AppState>>, Json(b): Json<FetchAllIn>) -> Response {
    if app.find(&b.ws).await.is_none() {
        return err(StatusCode::NOT_FOUND, "No such workspace.");
    }
    let repos = repos_of(&app, Some(&b.ws)).await;
    let total = repos.len();
    let act = app
        .repos
        .activities
        .start(&app.repos.events, &b.ws, "", "Fetch all repos");
    let few = Arc::new(Semaphore::new(AT_ONCE));
    let mut running = JoinSet::new();
    for (i, one) in repos.into_iter().enumerate() {
        let (app, act, few) = (app.clone(), act.clone(), few.clone());
        running.spawn(async move {
            let _place = few.acquire_owned().await;
            let out = fetch_one(&app, &act, &one, b.prune).await;
            (i, one.name, out)
        });
    }
    let mut all = Vec::with_capacity(total);
    while let Some(done) = running.join_next().await {
        let Ok(done) = done else { continue };
        all.push(done);
        let n = all.len();
        act.line(&format!("{n} of {total} repos ({}%)", n * 100 / total));
    }
    if act.cancel.load(Ordering::Relaxed) {
        act.finish("cancelled", None);
        return super::git_err(braid_git::Error::Cancelled, Some(act.id()));
    }
    all.sort_by_key(|(i, ..)| *i);
    let mut out = FetchedAll {
        activity: act.id(),
        ..FetchedAll::default()
    };
    for (_, repo, fetch) in all {
        match fetch {
            Fetch::Done => out.fetched.push(repo),
            Fetch::NoRemotes => out.without_remotes.push(repo),
            Fetch::Failed(e) => out.failed.push(Failed {
                repo,
                error: words(&e),
            }),
        }
    }
    out.ok = out.failed.is_empty();
    act.finish(if out.ok { "ok" } else { "failed" }, None);
    Json(out).into_response()
}

async fn fetch_one(app: &AppState, act: &Arc<Act>, one: &One, prune: bool) -> Fetch {
    let gate = app.repos.lock_for(&one.root);
    let Some(_turn) = turn(&gate, act).await else {
        return Fetch::Failed(braid_git::Error::Cancelled);
    };
    let _asked = app.repos.quiet.step_aside(&one.id).await;
    let (worker, name, root) = (act.clone(), one.name.clone(), one.root.clone());
    let done = tokio::task::spawn_blocking(move || {
        let repo = Repo::open(&root)?;
        if !repo.has_remotes()? {
            return Ok(false);
        }
        let line = |l: &str| worker.line(&format!("{name}: {l}"));
        let live = Live {
            line: Some(&line),
            cancel: Some(&worker.cancel),
        };
        worker.watch(|| repo.fetch_plainly(prune, live))?;
        Ok::<_, braid_git::Error>(true)
    })
    .await;
    app.repos.changed(&one.ws, &one.id);
    match done {
        Ok(Ok(true)) => Fetch::Done,
        Ok(Ok(false)) => Fetch::NoRemotes,
        Ok(Err(e)) => {
            if !matches!(e, braid_git::Error::Cancelled) {
                act.line(&format!("{}: {}", one.name, words(&e)));
            }
            Fetch::Failed(e)
        }
        Err(_) => Fetch::Failed(braid_git::Error::Invalid("Braid's worker stopped.".into())),
    }
}

// In the background ---------------------------------------------------------

/// Starts the background fetch: it does nothing while the setting is off.
pub fn watch(app: Arc<AppState>) {
    tokio::spawn(async move {
        let mut look = tokio::time::interval(LOOK_EVERY);
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            look.tick().await;
            background_round(&app).await;
        }
    });
}

/// Fetches every repo whose turn it is. Answers how many were tried.
pub async fn background_round(app: &Arc<AppState>) -> usize {
    let every = match fetch_every(&app.home) {
        Ok(Some(minutes)) => Duration::from_secs(u64::from(minutes) * 60),
        Ok(None) => {
            lock(&app.repos.quiet.tried).clear();
            return 0;
        }
        Err(e) => {
            tracing::warn!("no background fetch: {e}");
            return 0;
        }
    };
    let due: Vec<One> = {
        let all = repos_of(app, None).await;
        let mut tried = lock(&app.repos.quiet.tried);
        tried.retain(|root, _| all.iter().any(|r| r.root == *root));
        all.into_iter()
            .filter(|r| {
                let due = tried.get(&r.root).is_none_or(|t| t.elapsed() >= every);
                if due {
                    // A repo mapped by two workspaces is fetched once.
                    tried.insert(r.root.clone(), Instant::now());
                }
                due
            })
            .collect()
    };
    let few = Arc::new(Semaphore::new(AT_ONCE));
    let mut running = JoinSet::new();
    for one in due {
        let (app, few) = (app.clone(), few.clone());
        running.spawn(async move {
            let _place = few.acquire_owned().await;
            let root = one.root.clone();
            let tried = fetch_quietly(&app, one).await;
            if tried == Tried::Stopped {
                // Its turn is still to come.
                lock(&app.repos.quiet.tried).remove(&root);
            }
            tried
        });
    }
    let mut n = 0;
    while let Some(done) = running.join_next().await {
        n += usize::from(done.is_ok_and(|t| t == Tried::Yes));
    }
    n
}

#[derive(PartialEq)]
enum Tried {
    Yes,
    /// No remote to fetch from.
    No,
    /// The person's own command came first.
    Stopped,
}

async fn fetch_quietly(app: &Arc<AppState>, one: One) -> Tried {
    let root = one.root.clone();
    let remotes = tokio::task::spawn_blocking(move || Repo::open(&root)?.has_remotes()).await;
    if !matches!(remotes, Ok(Ok(true))) {
        return Tried::No;
    }
    let ends = Arc::new(tokio::sync::Mutex::new(()));
    let until_it_ends = ends.clone().lock_owned().await;
    let running = {
        let mut now = lock(&app.repos.quiet.now);
        if now.asked.contains_key(&one.id) {
            return Tried::Stopped;
        }
        // One entry per repo in the activity panel, however often it runs.
        let act = app.repos.activities.start_again(
            &app.repos.events,
            &format!("fetch-{}", one.id),
            &one.ws,
            &one.id,
            "Fetch in the background",
        );
        let running = Arc::new(Running {
            act,
            ends,
            aside: AtomicBool::new(false),
        });
        now.quiet.insert(one.id.clone(), running.clone());
        running
    };
    let act = &running.act;
    // A thread of its own: the daemon can stop while git waits for a remote.
    let (tell, mut told) = tokio::sync::oneshot::channel();
    let (worker, root) = (act.clone(), one.root.clone());
    std::thread::spawn(move || {
        let line = |l: &str| worker.line(l);
        let live = Live {
            line: Some(&line),
            cancel: Some(&worker.cancel),
        };
        let done = worker.watch(|| Repo::open(&root).and_then(|r| r.fetch_unasked(live)));
        let _ = tell.send(done);
    });
    let mut late = false;
    let done = match tokio::time::timeout(LONGEST, &mut told).await {
        Ok(done) => done,
        Err(_) => {
            late = true;
            act.cancel.store(true, Ordering::Relaxed);
            told.await
        }
    };
    lock(&app.repos.quiet.now).quiet.remove(&one.id);
    drop(until_it_ends);
    match done {
        Ok(Ok(news)) => {
            act.finish("ok", (!news).then_some("Nothing new."));
            if news {
                app.repos.changed(&one.ws, &one.id);
            }
            Tried::Yes
        }
        Ok(Err(braid_git::Error::Cancelled)) if late => {
            act.finish("failed", Some("The remote took too long to answer."));
            Tried::Yes
        }
        Ok(Err(e)) => {
            finish_with(act, &e);
            if running.aside.load(Ordering::Relaxed) {
                Tried::Stopped
            } else {
                Tried::Yes
            }
        }
        Err(_) => {
            act.finish("failed", Some("Braid's worker stopped."));
            Tried::Yes
        }
    }
}

// The setting ----------------------------------------------------------------

#[derive(Deserialize)]
pub struct GitSettingsIn {
    /// Minutes between background fetches; null or 0 turns them off.
    fetch_every: Option<u32>,
}

/// The setting as it's used: 0 is as good as none.
fn fetch_every(home: &Path) -> braid_ws::Result<Option<u32>> {
    let set = Settings::load(home)?.fetch_every_minutes;
    Ok(set.filter(|minutes| *minutes > 0))
}

fn answer(done: braid_ws::Result<Option<u32>>) -> Response {
    match done {
        Ok(minutes) => Json(json!({ "fetch_every": minutes })).into_response(),
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()),
    }
}

pub async fn git_settings(State(app): State<Arc<AppState>>) -> Response {
    answer(fetch_every(&app.home))
}

pub async fn set_git_settings(
    State(app): State<Arc<AppState>>,
    Json(b): Json<GitSettingsIn>,
) -> Response {
    let saved = {
        let _one = lock(&app.repos.quiet.settings);
        let every = b.fetch_every.filter(|minutes| *minutes > 0);
        let every = every.map(|minutes| toml::Value::from(i64::from(minutes)));
        settings::set(&app.home, "fetch_every_minutes", every).and_then(|()| fetch_every(&app.home))
    };
    if matches!(saved, Ok(Some(_))) {
        // On means now, not after the next look.
        let app = app.clone();
        tokio::spawn(async move { background_round(&app).await });
    }
    answer(saved)
}
