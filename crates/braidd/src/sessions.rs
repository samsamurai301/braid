//! What a session did, used and left behind, and what all of them used
//! together (ADR-014). Everything is read when asked for: the event log,
//! the usage table and the repos' own notes are the records.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_agents::capture::canonical_file;
use braid_agents::events::LoggedRow;
use braid_agents::timeline::{self, Step, StepKind};
use braid_agents::usage::Total;
use braid_agents::{EventLog, Session, State as Doing};
use braid_git::Repo;
use braid_graph::NodeId;
use braid_stream::WireUsage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agents::Placement;
use crate::state::{AppState, WsHandle, lock};
use crate::usage::wire as wire_usage;

/// Repos whose notes are read at once.
const AT_ONCE: usize = 8;
/// Sessions the overview names.
const TOP: usize = 12;
/// Days one overview may cover.
const MAX_DAYS: usize = 92;

type Answer = Result<Value, (StatusCode, String)>;

async fn answer(work: impl FnOnce() -> Answer + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((status, message))) => (status, Json(json!({ "error": message }))).into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "Braid couldn't read its log." })),
        )
            .into_response(),
    }
}

fn failed(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

fn with_store<T>(
    app: &AppState,
    f: impl FnOnce(&EventLog) -> braid_agents::Result<T>,
) -> Result<T, (StatusCode, String)> {
    match lock(&app.agents.store).as_ref() {
        Some(s) => f(s).map_err(failed),
        None => Err(failed("Braid's event log can't be opened.")),
    }
}

/// A repo of an open workspace.
#[derive(Clone)]
struct Home {
    ws: String,
    repo: NodeId,
    name: String,
    root: PathBuf,
}

fn homes(handles: &[Arc<WsHandle>]) -> Vec<Home> {
    let mut out = Vec::new();
    for h in handles {
        for r in h.lock().ws.repos() {
            if r.error.is_none() {
                out.push(Home {
                    ws: h.id.clone(),
                    repo: r.id,
                    name: r.name,
                    root: r.root,
                });
            }
        }
    }
    out
}

/// Runs `f` on every repo, a few at a time, keeping their order.
fn each_repo<T: Send>(homes: &[Home], f: impl Fn(&Home) -> Vec<T> + Sync) -> Vec<T> {
    let mut out = Vec::new();
    for some in homes.chunks(AT_ONCE) {
        std::thread::scope(|s| {
            let running: Vec<_> = some.iter().map(|h| s.spawn(|| f(h))).collect();
            for r in running {
                out.extend(r.join().unwrap_or_default());
            }
        });
    }
    out
}

/// A session, live or long over, and where it worked.
fn find(
    app: &AppState,
    handles: &[Arc<WsHandle>],
    id: &str,
) -> Result<(Session, Placement), (StatusCode, String)> {
    {
        let fleet = lock(&app.agents.fleet);
        if let Some(s) = fleet.by_id(id) {
            let p = fleet.placed.get(id).cloned().unwrap_or_default();
            return Ok((s.clone(), p));
        }
    }
    let s = with_store(app, |l| l.session(id))?.ok_or((
        StatusCode::NOT_FOUND,
        "Braid no longer has this session.".to_string(),
    ))?;
    let p = placed_by_path(handles, &s.cwd);
    Ok((s, p))
}

/// Where Braid puts a repo's worktrees.
fn beside(root: &Path) -> PathBuf {
    let mut out = root.to_path_buf().into_os_string();
    out.push(".worktrees");
    PathBuf::from(out)
}

/// Where a finished session worked, from its folder's path: its worktree
/// may be long gone.
fn placed_by_path(handles: &[Arc<WsHandle>], cwd: &Path) -> Placement {
    let mut best: Option<(usize, Placement)> = None;
    for h in homes(handles) {
        let beside = beside(&h.root);
        let (root, worktree) = if cwd.starts_with(&h.root) {
            (h.root.clone(), None)
        } else if let Ok(rest) = cwd.strip_prefix(&beside) {
            let name = rest
                .components()
                .next()
                .map(|c| c.as_os_str().to_string_lossy().into_owned());
            (beside, name)
        } else {
            continue;
        };
        let depth = root.components().count();
        if best.as_ref().is_none_or(|(d, _)| depth > *d) {
            best = Some((
                depth,
                Placement {
                    ws: Some(h.ws),
                    repo: Some(h.repo),
                    repo_name: Some(h.name),
                    worktree,
                    ..Placement::default()
                },
            ));
        }
    }
    best.map(|(_, p)| p).unwrap_or_default()
}

#[derive(Clone, Serialize)]
struct SessionCommit {
    ws: String,
    repo: String,
    repo_name: String,
    sha: String,
    subject: String,
    /// Lines as the agent wrote them.
    lines: u64,
    /// Lines a person changed before committing.
    mixed: u64,
    /// Unix milliseconds.
    at: i64,
}

/// The commits that still hold a session's lines, newest first.
fn commits_of(app: &AppState, homes: &[Home], key: &str) -> Vec<SessionCommit> {
    let mut out = each_repo(homes, |h| {
        let read = || -> Option<Vec<SessionCommit>> {
            let repo = Repo::open(&h.root).ok()?;
            let links = app.agents.links(&repo).ok()?;
            let written = lock(&links).of_session(key);
            if written.is_empty() {
                return None;
            }
            let shas: Vec<String> = written.iter().map(|w| w.commit.clone()).collect();
            let by_sha: HashMap<&str, _> = written.iter().map(|w| (w.commit.as_str(), w)).collect();
            Some(
                repo.live_commits(&shas)
                    .ok()?
                    .into_iter()
                    .filter_map(|c| {
                        let w = by_sha.get(c.sha.as_str())?;
                        Some(SessionCommit {
                            ws: h.ws.clone(),
                            repo: h.repo.to_string(),
                            repo_name: h.name.clone(),
                            lines: w.lines,
                            mixed: w.mixed,
                            at: c.time * 1000,
                            subject: c.subject,
                            sha: c.sha,
                        })
                    })
                    .collect(),
            )
        };
        read().unwrap_or_default()
    });
    out.sort_by_key(|c| std::cmp::Reverse(c.at));
    out
}

/// A file a session wrote.
#[derive(Serialize)]
struct SessionFile {
    /// Within its repo when it is in one, whichever checkout it was.
    path: String,
    repo: Option<String>,
    repo_name: Option<String>,
    added: u64,
    removed: u64,
    edits: u32,
    last: i64,
}

fn files_of(app: &AppState, homes: &[Home], cwd: &Path, rows: &[LoggedRow]) -> Vec<SessionFile> {
    let mut roots: Vec<(PathBuf, &Home)> = Vec::new();
    for h in homes {
        roots.push((canonical_file(&h.root), h));
        let id = h.repo.to_string();
        for w in app.worktrees.list(&h.ws) {
            if w.repo == id {
                roots.push((canonical_file(Path::new(&w.path)), h));
            }
        }
    }
    let within = |file: &Path| {
        let known = roots
            .iter()
            .filter_map(|(root, h)| {
                Some((root.components().count(), file.strip_prefix(root).ok()?, *h))
            })
            .max_by_key(|(depth, ..)| *depth)
            .map(|(_, rest, h)| (rest.to_path_buf(), h));
        // Its worktree may be long gone.
        known.or_else(|| {
            homes.iter().find_map(|h| {
                let mut rest = file.strip_prefix(beside(&h.root)).ok()?.components();
                rest.next();
                Some((rest.as_path().to_path_buf(), h))
            })
        })
    };
    timeline::files(rows, cwd)
        .into_iter()
        .map(|f| {
            let full = canonical_file(&f.path);
            let found = within(&full);
            let path = match &found {
                Some((rest, _)) => rest,
                None => f.path.strip_prefix(cwd).unwrap_or(&f.path),
            };
            SessionFile {
                path: path.display().to_string(),
                repo: found.as_ref().map(|(_, h)| h.repo.to_string()),
                repo_name: found.as_ref().map(|(_, h)| h.name.clone()),
                added: f.added,
                removed: f.removed,
                edits: f.edits,
                last: f.last,
            }
        })
        .collect()
}

/// A session with lines in a commit, for the commit's details.
#[derive(Serialize)]
pub struct CommitSession {
    key: String,
    /// Braid's ID, when Braid still has the session to show.
    id: Option<String>,
    name: String,
    model: Option<String>,
    lines: u64,
    mixed: u64,
    grade: char,
}

pub fn in_commit(app: &AppState, repo: &Repo, sha: &str) -> Vec<CommitSession> {
    let shares = braid_prov::links::in_commit(repo, sha).unwrap_or_default();
    let store = lock(&app.agents.store);
    shares
        .into_iter()
        .map(|s| CommitSession {
            id: store.as_ref().and_then(|l| l.session_id(&s.key).ok()?),
            name: s.agent.tool_name(),
            model: Some(s.agent.model).filter(|m| !m.is_empty() && m != "unknown"),
            lines: s.lines,
            mixed: s.mixed,
            grade: s.grade.letter(),
            key: s.key,
        })
        .collect()
}

#[derive(Serialize)]
struct ModelUse {
    model: String,
    #[serde(flatten)]
    usage: WireUsage,
}

pub async fn detail(State(app): State<Arc<AppState>>, UrlPath(id): UrlPath<String>) -> Response {
    let handles = app.workspaces.read().await.clone();
    answer(move || {
        let (s, place) = find(&app, &handles, &id)?;
        let (models, rows) = with_store(&app, |l| {
            Ok((
                l.usage_by_model(&s.key)?,
                l.last_turns(s.agent, &s.agent_session, None, usize::MAX)?.0,
            ))
        })?;
        let near: Vec<Home> = homes(&handles)
            .into_iter()
            .filter(|h| place.ws.as_ref().is_none_or(|ws| *ws == h.ws))
            .collect();
        let commits = commits_of(&app, &near, &s.key);
        let files = files_of(&app, &near, &s.cwd, &rows);
        let pending = lock(&app.agents.ledger)
            .as_ref()
            .and_then(|l| l.uncommitted(&s.key).ok())
            .unwrap_or(0);
        // A cherry-picked line is in two commits, but was written once.
        let committed = commits.iter().map(|c| c.lines).sum::<u64>().min(s.added);
        let changed = commits
            .iter()
            .map(|c| c.mixed)
            .sum::<u64>()
            .min(s.added - committed);
        let mut session = lock(&app.agents.fleet).one(&s, &place);
        let mut sum = Total::default();
        for (_, t) in &models {
            sum.add(t);
        }
        session.usage = (sum.requests > 0).then(|| wire_usage(&sum));
        Ok(json!({
            "session": session,
            "ws": place.ws,
            "reading": app.agents.usage.on(),
            "prices_read": braid_agents::prices::Prices::built_in().read,
            "models": models
                .into_iter()
                .map(|(model, t)| ModelUse { model, usage: wire_usage(&t) })
                .collect::<Vec<_>>(),
            "files": files,
            "commits": commits,
            "outcome": {
                "written": s.added,
                "committed": committed,
                "changed": changed,
                "pending": pending.min(s.added - committed - changed),
            },
        }))
    })
    .await
}

#[derive(Deserialize)]
pub struct Page {
    before: Option<i64>,
    limit: Option<usize>,
}

#[derive(Serialize)]
struct WireTurn {
    #[serde(flatten)]
    turn: timeline::Turn,
    usage: Option<WireUsage>,
}

pub async fn timeline(
    State(app): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
    Query(page): Query<Page>,
) -> Response {
    let handles = app.workspaces.read().await.clone();
    answer(move || {
        let (s, place) = find(&app, &handles, &id)?;
        let limit = page.limit.unwrap_or(20).clamp(1, 200);
        let (rows, more, over) = with_store(&app, |l| {
            let (rows, more) = l.last_turns(s.agent, &s.agent_session, page.before, limit)?;
            let over = match page.before {
                Some(b) => l.time_of(b)?,
                // The last thing heard, not when Braid gave up listening.
                None => (s.state == Doing::Ended).then_some(s.last_event),
            };
            Ok((rows, more, over))
        })?;
        let mut turns: Vec<WireTurn> = timeline::turns(&rows, over)
            .into_iter()
            .map(|turn| WireTurn { turn, usage: None })
            .collect();
        let Some(since) = turns.first().map(|t| t.turn.start) else {
            return Ok(json!({ "turns": [], "more": Value::Null }));
        };
        // Which turn a moment belongs to: a response can be written down
        // after its turn ended, so a turn runs until the next one starts.
        let starts: Vec<i64> = turns.iter().map(|t| t.turn.start).collect();
        let until = page.before.and(over).unwrap_or(i64::MAX);
        let turn_at = |at: i64| {
            (at < until)
                .then(|| starts.partition_point(|s| *s <= at))
                .and_then(|n| n.checked_sub(1))
        };
        let mut sums: Vec<Total> = vec![Total::default(); turns.len()];
        for (at, t) in with_store(&app, |l| l.usage_since(&s.key, since))? {
            if let Some(i) = turn_at(at) {
                sums[i].add(&t);
            }
        }
        for (t, sum) in turns.iter_mut().zip(&sums) {
            t.usage = (sum.requests > 0).then(|| wire_usage(sum));
        }
        let near: Vec<Home> = homes(&handles)
            .into_iter()
            .filter(|h| place.ws.as_ref().is_none_or(|ws| *ws == h.ws))
            .collect();
        for c in commits_of(&app, &near, &s.key) {
            // Git keeps whole seconds: a commit made just after the prompt
            // may seem to come just before it.
            if let Some(i) = turn_at(c.at + 999) {
                let steps = &mut turns[i].turn.steps;
                let at = steps.partition_point(|s| s.at <= c.at + 999);
                steps.insert(
                    at,
                    Step {
                        kind: StepKind::Commit,
                        at: c.at,
                        ms: None,
                        count: 1,
                        failed: 0,
                        files: Vec::new(),
                        text: Some(c.subject),
                        added: c.lines + c.mixed,
                        removed: 0,
                        sha: Some(c.sha),
                        repo: Some(c.repo),
                    },
                );
            }
        }
        let more = more.then(|| turns[0].turn.id);
        turns.reverse();
        Ok(json!({ "turns": turns, "more": more }))
    })
    .await
}

#[derive(Deserialize)]
pub struct Range {
    ws: String,
    /// When each day starts, oldest first, in Unix milliseconds: the
    /// browser knows the person's time zone, and its changes of clock.
    starts: String,
}

#[derive(Default)]
struct Day {
    by: BTreeMap<(String, Option<NodeId>, String), Total>,
    commits: u32,
    lines: u64,
    mixed: u64,
}

pub async fn usage(State(app): State<Arc<AppState>>, Query(range): Query<Range>) -> Response {
    let all = app.workspaces.read().await.clone();
    answer(move || {
        let bad = |m: &str| (StatusCode::UNPROCESSABLE_ENTITY, m.to_string());
        let starts: Vec<i64> = range
            .starts
            .split(',')
            .map(|s| s.trim().parse().map_err(|_| bad("Days start at a time.")))
            .collect::<Result<_, _>>()?;
        if starts.len() > MAX_DAYS || !starts.is_sorted_by(|a, b| a < b) {
            return Err(bad("Ask for up to 92 days, oldest first."));
        }
        let Some(h) = all.iter().find(|h| h.id == range.ws) else {
            return Err((StatusCode::NOT_FOUND, "No such workspace.".into()));
        };
        let here = homes(std::slice::from_ref(h));
        let root = h.lock().ws.root.clone();
        let root = root.canonicalize().unwrap_or(root);
        let by_dir: HashMap<String, &Home> = here
            .iter()
            .filter_map(|r| {
                let dir = app.agents.common_dir(&r.root)?;
                Some((dir.display().to_string(), r))
            })
            .collect();
        let (known, first) = with_store(&app, |l| Ok((l.sessions_by_key()?, l.first_usage()?)))?;

        let mut days: Vec<Day> = Vec::new();
        let mut elsewhere = Total::default();
        type Spent<'a> = (Total, Option<&'a Home>, BTreeMap<String, u64>);
        let mut per_session: HashMap<String, Spent<'_>> = HashMap::new();
        for (i, from) in starts.iter().enumerate() {
            let to = starts.get(i + 1).copied().unwrap_or(i64::MAX);
            let mut day = Day::default();
            for s in with_store(&app, |l| l.usage_between(*from, to))? {
                let repo = s.repo.as_deref().and_then(|d| by_dir.get(d)).copied();
                let inside = repo.is_some()
                    || known.get(&s.session).is_some_and(|k| {
                        k.cwd.starts_with(&root)
                            || k.cwd.canonicalize().is_ok_and(|c| c.starts_with(&root))
                    });
                if !inside {
                    elsewhere.add(&s.total);
                    continue;
                }
                day.by
                    .entry((s.model.clone(), repo.map(|r| r.repo), s.agent.clone()))
                    .or_default()
                    .add(&s.total);
                let one = per_session.entry(s.session).or_default();
                one.0.add(&s.total);
                one.1 = one.1.or(repo);
                *one.2.entry(s.model).or_default() += s.total.tokens.output;
            }
            days.push(day);
        }

        // What came of it: the commits of those days that hold agents' lines.
        for (at, lines, mixed) in each_repo(&here, |r| {
            let read = || -> Option<Vec<(i64, u64, u64)>> {
                let repo = Repo::open(&r.root).ok()?;
                let links = app.agents.links(&repo).ok()?;
                let written = lock(&links).all();
                let shas: Vec<String> = written.iter().map(|w| w.commit.clone()).collect();
                let by_sha: HashMap<&str, _> =
                    written.iter().map(|w| (w.commit.as_str(), w)).collect();
                Some(
                    repo.live_commits(&shas)
                        .ok()?
                        .into_iter()
                        .filter_map(|c| {
                            let w = by_sha.get(c.sha.as_str())?;
                            Some((c.time * 1000, w.lines, w.mixed))
                        })
                        .collect(),
                )
            };
            read().unwrap_or_default()
        }) {
            if let Some(i) = starts.partition_point(|s| *s <= at).checked_sub(1) {
                days[i].commits += 1;
                days[i].lines += lines;
                days[i].mixed += mixed;
            }
        }

        let mut top: Vec<_> = per_session.into_iter().collect();
        top.sort_by(|(ka, a), (kb, b)| {
            let size = |t: &Total| (t.cost.unwrap_or(0), t.tokens.output);
            size(&b.0).cmp(&size(&a.0)).then_with(|| ka.cmp(kb))
        });
        let count = top.len();
        let sessions: Vec<Value> = top
            .into_iter()
            .take(TOP)
            .map(|(key, (t, home, models))| {
                let s = known.get(&key);
                let model = models.into_iter().max_by_key(|(_, out)| *out).map(|m| m.0);
                json!({
                    "key": key,
                    "id": s.map(|s| &s.id),
                    "name": s.map(|s| s.agent.name()),
                    "monogram": s.map(|s| s.agent.monogram()),
                    "model": model,
                    "repo_name": home.map(|h| &h.name),
                    "started": s.map(|s| s.started),
                    "last": s.map(|s| s.last_event),
                    "added": s.map(|s| s.added),
                    "removed": s.map(|s| s.removed),
                    "usage": wire_usage(&t),
                })
            })
            .collect();
        let names: HashMap<NodeId, &str> = here.iter().map(|h| (h.repo, h.name.as_str())).collect();
        let days: Vec<Value> = starts
            .iter()
            .zip(days)
            .map(|(start, d)| {
                let by: Vec<Value> =
                    d.by.into_iter()
                        .map(|((model, repo, agent), t)| {
                            json!({
                                "model": model,
                                "repo": repo.map(|r| r.to_string()),
                                "repo_name": repo.and_then(|r| names.get(&r)),
                                "agent": agent,
                                "usage": wire_usage(&t),
                            })
                        })
                        .collect();
                json!({
                    "start": start,
                    "by": by,
                    "commits": d.commits,
                    "lines": d.lines,
                    "mixed": d.mixed,
                })
            })
            .collect();
        Ok(json!({
            "reading": app.agents.usage.on(),
            "prices_read": braid_agents::prices::Prices::built_in().read,
            "first": first,
            "days": days,
            "sessions": sessions,
            "session_count": count,
            "elsewhere": (elsewhere.requests > 0).then(|| wire_usage(&elsewhere)),
        }))
    })
    .await
}
