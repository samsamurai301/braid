//! Reads for the Repository view, in the shapes `docs/plan/06-git-client.md`
//! lists in its appendix.

use std::collections::HashSet;
use std::path::{Component, Path};
use std::sync::Arc;
use std::time::Instant;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use braid_git::Repo;
use braid_git::diff::{DiffOpts, DiffSpec, Whitespace};
use braid_git::log::{LogCommit, LogQuery};
use braid_git::show::ChangedFile;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{At, err, git_err, read, target};
use crate::state::AppState;

/// Log windows are at most this long.
const LOG_MAX: usize = 5_000;
/// Commits to push and to pull, looked at for the marks in the log.
const UNSYNCED_MAX: usize = 20_000;
/// Blobs larger than this aren't sent.
const BLOB_MAX: u64 = 20 << 20;

#[derive(Serialize)]
struct Head {
    branch: Option<String>,
    sha: Option<String>,
    detached: bool,
    unborn: bool,
}

#[derive(Serialize)]
struct Upstream {
    name: String,
    ahead: u64,
    behind: u64,
    gone: bool,
}

#[derive(Serialize, Default)]
struct Counts {
    staged: u32,
    unstaged: u32,
    untracked: u32,
    conflicted: u32,
}

#[derive(Serialize)]
struct StateOut {
    root: String,
    head: Head,
    upstream: Option<Upstream>,
    op: Option<braid_git::status::OpState>,
    counts: Counts,
    stashes: usize,
}

pub async fn state(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    read(&t, |r| {
        let s = r.status()?;
        let mut counts = Counts::default();
        for f in &s.files {
            if f.conflict.is_some() {
                counts.conflicted += 1;
            } else if f.untracked() {
                counts.untracked += 1;
            } else {
                counts.staged += u32::from(f.staged());
                counts.unstaged += u32::from(f.unstaged());
            }
        }
        let mut op = r.op_state()?;
        if let Some(o) = op.as_mut()
            && o.label.is_none()
            && o.kind != "rebase"
        {
            o.label = o.head_name.clone();
        }
        Ok(StateOut {
            root: r.root().display().to_string(),
            head: Head {
                detached: s.branch.is_none(),
                unborn: s.sha.is_none(),
                branch: s.branch,
                sha: s.sha,
            },
            upstream: s.upstream.map(|name| Upstream {
                name,
                ahead: s.ahead,
                behind: s.behind,
                gone: s.gone,
            }),
            op,
            counts,
            stashes: r.stash_list()?.len(),
        })
    })
    .await
}

/// One repo of a workspace at a glance, for the Repository view's tabs.
#[derive(Serialize)]
struct RepoBrief {
    id: String,
    name: String,
    branch: Option<String>,
    sha: Option<String>,
    /// Paths with uncommitted changes, conflicts and new files included.
    changed: usize,
    conflicted: usize,
    ahead: u64,
    behind: u64,
    /// Why its status couldn't be read.
    error: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct BriefParams {
    /// Only this repo.
    repo: Option<String>,
}

/// `git status` of several repos at once is bounded by the disk, not the
/// CPU: a few at a time.
const BRIEFS_AT_ONCE: usize = 8;

/// Every repo of the workspace, read from git now.
pub async fn briefs(
    State(app): State<Arc<AppState>>,
    UrlPath(ws): UrlPath<String>,
    Query(p): Query<BriefParams>,
) -> Response {
    let Some(h) = app.find(&ws).await else {
        return err(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let only = some(p.repo);
    let repos: Vec<braid_graph::RepoInfo> = h
        .lock()
        .ws
        .repos()
        .into_iter()
        .filter(|r| r.error.is_none())
        .filter(|r| only.as_ref().is_none_or(|o| r.id.to_string() == *o))
        .collect();
    let gate = Arc::new(tokio::sync::Semaphore::new(BRIEFS_AT_ONCE));
    let jobs: Vec<_> = repos
        .into_iter()
        .map(|r| {
            let gate = gate.clone();
            tokio::spawn(async move {
                let _turn = gate.acquire_owned().await;
                tokio::task::spawn_blocking(move || brief(r)).await
            })
        })
        .collect();
    let mut out = Vec::with_capacity(jobs.len());
    for job in jobs {
        if let Ok(Ok(b)) = job.await {
            out.push(b);
        }
    }
    Json(json!({ "repos": out })).into_response()
}

fn brief(r: braid_graph::RepoInfo) -> RepoBrief {
    let mut out = RepoBrief {
        id: r.id.to_string(),
        name: r.name,
        branch: None,
        sha: None,
        changed: 0,
        conflicted: 0,
        ahead: 0,
        behind: 0,
        error: None,
    };
    match Repo::open(&r.root).and_then(|repo| repo.status()) {
        Ok(s) => {
            out.branch = s.branch;
            out.sha = s.sha;
            out.changed = s.files.len();
            out.conflicted = s.files.iter().filter(|f| f.conflict.is_some()).count();
            out.ahead = s.ahead;
            out.behind = s.behind;
        }
        Err(e) => out.error = Some(e.to_string()),
    }
    out
}

pub async fn status(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let checkout = t.at.clone();
    read(&t, move |r| {
        let started = Instant::now();
        let files = r.status()?.files;
        app.repos.after_status(&checkout, r, started.elapsed());
        Ok(json!({ "files": files }))
    })
    .await
}

#[derive(Serialize)]
struct WorktreeRef {
    path: String,
    branch: Option<String>,
    sha: Option<String>,
    main: bool,
    current: bool,
    locked: bool,
    prunable: bool,
}

pub async fn refs(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let here = t.at.clone();
    read(&t, move |r| {
        let worktrees: Vec<WorktreeRef> = r
            .worktrees()?
            .into_iter()
            .enumerate()
            .map(|(i, w)| WorktreeRef {
                current: std::fs::canonicalize(&w.path).unwrap_or(w.path.clone()) == here,
                path: w.path.display().to_string(),
                branch: w.branch,
                sha: w.head,
                main: i == 0,
                locked: w.locked,
                prunable: w.prunable,
            })
            .collect();
        Ok(json!({
            "head": r.head()?.branch,
            "default_branch": r.default_branch()?,
            "branches": r.branches()?,
            "remotes": r.remotes()?,
            "tags": r.tags()?,
            "stashes": r.stash_list()?,
            "worktrees": worktrees,
            "submodules": r.submodules()?,
        }))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct LogParams {
    wt: Option<String>,
    limit: Option<usize>,
    order: Option<String>,
    scope: Option<String>,
    /// With `scope=refs`: full ref names, separated by spaces, which no ref
    /// name can hold.
    refs: Option<String>,
    /// Refs left out of `scope=all`, the same way; `refs/remotes/x/*` hides
    /// a whole remote.
    hide: Option<String>,
    first_parent: Option<String>,
    reflog: Option<String>,
    q: Option<String>,
    author: Option<String>,
    path: Option<String>,
    content: Option<String>,
    /// A commit to list whatever the scope and however old, with its
    /// neighbours: `skip` says how many newer ones were left out.
    at: Option<String>,
    /// Merges to collapse: SHAs separated by commas, or `all`.
    collapse: Option<String>,
}

fn flag(v: &Option<String>) -> bool {
    matches!(v.as_deref(), Some("1" | "true" | "yes"))
}

fn some(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

const STASHES: &str = "refs/stash";
/// Commits listed around one that was asked for by its SHA.
const AROUND: usize = 50;

/// The one commit whose SHA starts with `text`.
fn commit_named(r: &Repo, text: &str) -> Option<String> {
    let hex = text.len() >= 4 && text.bytes().all(|b| b.is_ascii_hexdigit());
    // A branch can have such a name as well.
    r.commit_sha(text)
        .ok()
        .filter(|sha| hex && sha.starts_with(&text.to_ascii_lowercase()))
}

/// Whether hex text is meant as a SHA: `added` and `facade` are words.
fn reads_as_sha(text: &str) -> bool {
    text.len() >= 7 || text.bytes().any(|b| b.is_ascii_digit())
}

/// Ref names separated by spaces.
fn names(list: Option<&str>) -> Vec<String> {
    list.unwrap_or_default()
        .split_whitespace()
        .map(str::to_string)
        .collect()
}

pub async fn log(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<LogParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let mut refs = match p.scope.as_deref() {
        Some("head") => Some(Vec::new()),
        Some("refs") => Some(names(p.refs.as_deref())),
        _ => None,
    };
    let hide = names(p.hide.as_deref());
    // Stashes are picked and hidden like a ref, as `refs/stash`.
    let stashes = match &mut refs {
        None => !hide.iter().any(|h| h == STASHES),
        Some(picked) => {
            let before = picked.len();
            picked.retain(|r| r != STASHES);
            picked.len() < before
        }
    };
    let q = some(p.q.clone());
    let collapse = some(p.collapse.clone());
    let at = some(p.at);
    let mut query = LogQuery {
        limit: p.limit.unwrap_or(500).clamp(1, LOG_MAX),
        date_order: p.order.as_deref() == Some("date"),
        refs,
        hide,
        stashes,
        also: None,
        first_parent: flag(&p.first_parent),
        reflog: flag(&p.reflog),
        grep: q.clone(),
        author: some(p.author),
        path: some(p.path),
        content: some(p.content),
    };
    let app2 = app.clone();
    read(&t, move |r| {
        // A SHA in the search finds its commit in the whole history: the
        // filters step aside for it.
        let named = q.as_deref().and_then(|q| commit_named(r, q));
        if let (Some(q), Some(_)) = (&q, &named)
            && reads_as_sha(q)
        {
            query.grep = None;
            query.author = None;
            query.path = None;
            query.content = None;
        }
        let filtered = query.grep.is_some()
            || query.author.is_some()
            || query.path.is_some()
            || query.content.is_some();
        let found = if filtered {
            None
        } else {
            named
                .clone()
                .or_else(|| at.as_deref().and_then(|at| r.commit_sha(at).ok()))
        };
        query.also = found.clone();
        // What to push and pull and which commits have notes are read
        // while git lists the commits.
        let (listed, marks, unsynced) = std::thread::scope(|s| {
            let marks = s.spawn(|| app2.repos.ai_marks(r));
            let unsynced = s.spawn(|| r.unsynced(UNSYNCED_MAX));
            let started = Instant::now();
            let listed = r.log(&query);
            if matches!(listed, Ok((_, true))) && !filtered {
                app2.repos.after_log(r, started.elapsed());
            }
            (listed, marks.join(), unsynced.join())
        });
        let (mut commits, mut more) = listed?;
        let marks = marks.unwrap_or_default();
        let (mut push, mut pull) = unsynced.unwrap_or_else(|_| Ok(Default::default()))?;
        let mut skip = 0;
        if let Some(sha) = &found
            && !commits.iter().any(|c| c.sha == *sha)
            && let Some(at) = r.log_position(&query, sha)?
        {
            // The list reaches down to it or, far down, starts just above it.
            if at + AROUND >= LOG_MAX {
                skip = at.saturating_sub(AROUND);
            }
            query.limit = (at + AROUND).max(skip + query.limit);
            (commits, more) = r.log(&query)?;
        }
        // A word such as "added" can be a SHA's start too: that commit goes
        // on top of the messages that match.
        if filtered
            && let Some(sha) = named
            && !commits.iter().any(|c| c.sha == sha)
        {
            let one = LogQuery {
                limit: 1,
                refs: Some(vec![sha]),
                ..LogQuery::default()
            };
            if let Ok((found, _)) = r.log(&one) {
                commits.splice(0..0, found);
            }
        }
        for c in &mut commits {
            c.ai = marks.contains(&c.sha);
        }
        // Collapsed merges hide what their side brought in, and are drawn
        // with their first parent only; `parents` stays whole.
        let mut drawn: std::collections::HashMap<String, Vec<String>> = Default::default();
        if !filtered && let Some(which) = collapse.as_deref() {
            let pairs: Vec<(String, Vec<String>)> = commits
                .iter()
                .map(|c| (c.sha.clone(), c.parents.clone()))
                .collect();
            let named: Option<std::collections::HashSet<String>> = (which != "all").then(|| {
                which
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            });
            let (mut hidden, mut counts) = braid_git::lanes::collapse(&pairs, named.as_ref());
            if found.as_ref().is_some_and(|sha| hidden.contains(sha)) {
                (hidden, counts) = Default::default();
            }
            commits.retain(|c| !hidden.contains(&c.sha));
            for c in &mut commits {
                if let Some(n) = counts.get(&c.sha) {
                    c.collapsed = *n;
                    drawn.insert(c.sha.clone(), c.parents.iter().take(1).cloned().collect());
                }
            }
        }
        let (graph, width) = if filtered {
            (None, 0)
        } else {
            let (rows, width) = braid_git::lanes::layout(commits.iter().map(|c| {
                let parents = drawn.get(&c.sha).unwrap_or(&c.parents);
                (c.sha.as_str(), parents.as_slice())
            }));
            (Some(rows), width)
        };
        // Lanes need every row above; the answer doesn't.
        commits.drain(..skip.min(commits.len()));
        let (graph, width) = match graph {
            Some(mut rows) if skip > 0 => {
                rows.drain(..skip.min(rows.len()));
                let width = braid_git::lanes::width(&rows);
                (Some(rows), width)
            }
            graph => (graph, width),
        };
        let listed: HashSet<&str> = commits.iter().map(|c| c.sha.as_str()).collect();
        push.retain(|s| listed.contains(s.as_str()));
        pull.retain(|s| listed.contains(s.as_str()));
        Ok(json!({
            "commits": commits,
            "graph": graph,
            "width": width,
            "more": more,
            "skip": skip,
            "found": found,
            "push": push,
            "pull": pull,
        }))
    })
    .await
}

/// Who wrote what a commit adds. None when it adds no lines, and for a
/// merge nothing in its own note speaks for: the commits it brings in carry
/// theirs. A line without evidence is unknown, never human.
fn authorship(
    share: Option<braid_prov::CommitShare>,
    merge: bool,
    files: &[ChangedFile],
) -> Option<braid_prov::CommitShare> {
    match share {
        Some(mut share) => {
            if merge {
                share.lines.unknown = 0;
            }
            Some(share)
        }
        None if merge => None,
        None => {
            let unknown = files.iter().filter_map(|f| f.added).sum();
            (unknown > 0).then(|| braid_prov::CommitShare {
                lines: braid_prov::Counts {
                    unknown,
                    ..Default::default()
                },
                ..Default::default()
            })
        }
    }
}

#[derive(Deserialize, Default)]
pub struct CommitParams {
    wt: Option<String>,
    /// Which parent `files` compares with, from 1.
    parent: Option<usize>,
}

pub async fn commit(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo, sha)): UrlPath<(String, String, String)>,
    Query(p): Query<CommitParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let app2 = app.clone();
    let nth = p.parent.unwrap_or(1).max(1);
    read(&t, move |r| {
        let info = r.commit_info(&sha, true)?;
        let base = info.parents.get(nth - 1).map(String::as_str);
        if base.is_none() && nth > 1 {
            return Err(braid_git::Error::Invalid(format!(
                "{sha} has no parent {nth}."
            )));
        }
        let (files, share, sessions, children) = std::thread::scope(|s| {
            let children = s.spawn(|| r.children_of(&info.sha, info.commit_time, 20_000));
            let share = s.spawn(|| {
                let parent = info.parents.first().map(String::as_str);
                braid_prov::commit_share(r, &info.sha, parent)
                    .ok()
                    .flatten()
            });
            let sessions = s.spawn(|| crate::sessions::in_commit(&app2, r, &info.sha));
            (
                r.changed_files(&info.sha, base),
                share.join().ok().flatten(),
                sessions.join().unwrap_or_default(),
                children.join().unwrap_or_else(|_| Ok(Vec::new())),
            )
        });
        let (files, children) = (files?, children?);
        let authorship = authorship(share, info.parents.len() > 1, &files);
        Ok(json!({
            "sha": info.sha,
            "parents": info.parents,
            "children": children,
            "author": info.author,
            "email": info.email,
            "time": info.time,
            "committer": info.committer,
            "committer_email": info.committer_email,
            "commit_time": info.commit_time,
            "subject": info.subject,
            "body": info.body,
            "refs": info.refs,
            "files": files,
            "signature": info.signature,
            "authorship": authorship,
            "sessions": sessions,
        }))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct DiffParams {
    wt: Option<String>,
    from: Option<String>,
    path: Option<String>,
    /// Where a renamed file was before: without it, git sees only a new
    /// file at `path`.
    orig: Option<String>,
    sha: Option<String>,
    base: Option<String>,
    index: Option<u32>,
    parent: Option<usize>,
    ws: Option<String>,
    context: Option<u32>,
    full: Option<String>,
}

/// What `from` and its companions ask to compare.
pub fn spec_of(
    from: &str,
    sha: Option<String>,
    base: Option<String>,
    index: Option<u32>,
    parent: Option<usize>,
) -> Result<DiffSpec, String> {
    Ok(match from {
        "work" => DiffSpec::Work,
        "index" => DiffSpec::Index,
        "commit" => DiffSpec::Commit {
            sha: sha.ok_or("Name the commit.")?,
            parent: parent.unwrap_or(1),
        },
        "range" => match (base, sha) {
            (Some(base), Some(sha)) => DiffSpec::Range { base, sha },
            _ => return Err("Name both ends of the range.".into()),
        },
        "tree" => DiffSpec::Tree {
            base: base.ok_or("Name what to compare your files with.")?,
        },
        "stash" => DiffSpec::Stash {
            index: index.unwrap_or(0),
        },
        "stash-work" => DiffSpec::StashWork {
            index: index.unwrap_or(0),
        },
        other => return Err(format!("Braid can't diff from {other}.")),
    })
}

pub async fn diff(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<DiffParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let from = p.from.as_deref().unwrap_or("work");
    let (sha, base) = (some(p.sha.clone()), some(p.base.clone()));
    let spec = match spec_of(from, sha, base, p.index, p.parent) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let path = some(p.path.clone());
    let orig = some(p.orig.clone()).filter(|_| path.is_some());
    let opts = DiffOpts {
        paths: orig.into_iter().chain(path).collect(),
        whitespace: match p.ws.as_deref() {
            Some("all") => Whitespace::All,
            Some("change") => Whitespace::Change,
            Some("eol") => Whitespace::Eol,
            _ => Whitespace::None,
        },
        context: p.context.unwrap_or(3).min(1000),
        full: flag(&p.full),
    };
    read(&t, move |r| Ok(json!({ "files": r.diff(&spec, &opts)? }))).await
}

#[derive(Deserialize)]
pub struct CompareParams {
    wt: Option<String>,
    from: String,
    to: String,
}

/// Two revisions: their commits, and how many each has that the other
/// doesn't, which says how to read their diff.
pub async fn compare(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<CompareParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    read(&t, move |r| {
        let from = r.commit_sha(p.from.trim())?;
        let to = r.commit_sha(p.to.trim())?;
        let (only_to, only_from) = r.ahead_behind(&from, &to)?;
        Ok(json!({ "from": from, "to": to, "only_from": only_from, "only_to": only_to }))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct BlobParams {
    wt: Option<String>,
    rev: Option<String>,
    path: String,
}

/// A repo-relative path that can't climb out of the repo.
pub fn safe_rel(path: &str) -> bool {
    let p = Path::new(path);
    !path.is_empty()
        && !p.is_absolute()
        && p.components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

fn mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or_default();
    match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "avif" => "image/avif",
        // SVG is served as data, never as a document that could run script.
        _ => "application/octet-stream",
    }
}

pub async fn blob(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<BlobParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    if !safe_rel(&p.path) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That path isn't inside the repo.",
        );
    }
    let at = t.at.clone();
    let rev = p.rev.unwrap_or_else(|| "WORK".into());
    let path = p.path.clone();
    let got = tokio::task::spawn_blocking(move || -> braid_git::Result<Option<Vec<u8>>> {
        let r = Repo::open(&at)?;
        match rev.as_str() {
            "WORK" => {
                let full = at.join(&path);
                let real = std::fs::canonicalize(&full).ok();
                if !real.is_some_and(|f| f.starts_with(&at)) {
                    return Ok(None);
                }
                if std::fs::metadata(&full).map(|m| m.len()).unwrap_or(0) > BLOB_MAX {
                    return Err(braid_git::Error::Invalid(
                        "That file is too large to show.".into(),
                    ));
                }
                Ok(std::fs::read(&full).ok())
            }
            "INDEX" => r.show_file("", &path),
            sha => {
                let sha = r.commit_sha(sha)?;
                r.show_file(&sha, &path)
            }
        }
    })
    .await;
    match got {
        Ok(Ok(Some(bytes))) => {
            if bytes.len() as u64 > BLOB_MAX {
                return err(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "That file is too large to show.",
                );
            }
            let mut res = bytes.into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(mime(&p.path)),
            );
            res
        }
        Ok(Ok(None)) => err(StatusCode::NOT_FOUND, "No such file there."),
        Ok(Err(e)) => git_err(e, None),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    }
}

#[derive(Deserialize, Default)]
pub struct PathParams {
    wt: Option<String>,
    path: Option<String>,
    rev: Option<String>,
    limit: Option<usize>,
    /// `start,end`: the history of those lines only.
    lines: Option<String>,
}

#[derive(Serialize)]
struct BlameOut {
    line: u32,
    text: String,
    sha: Option<String>,
    author: Option<String>,
    time: Option<i64>,
    summary: Option<String>,
    kind: &'static str,
    grade: char,
    agent: Option<String>,
}

pub async fn blame(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<PathParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let Some(path) = some(p.path.clone()).filter(|p| safe_rel(p)) else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Name a file in the repo.");
    };
    let home = app.home.clone();
    let rev = some(p.rev.clone());
    read(&t, move |r| {
        let rev = rev.map(|v| r.commit_sha(&v)).transpose()?;
        let ledger = braid_prov::Ledger::open_in(&home).ok();
        let lines = braid_prov::blame(ledger.as_ref(), r, &path, rev.as_deref())
            .map_err(|e| braid_git::Error::Invalid(e.to_string()))?;
        let shas: Vec<String> = lines
            .iter()
            .filter_map(|l| l.commit.clone())
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let sums = r.summaries(&shas)?;
        let out: Vec<BlameOut> = lines
            .into_iter()
            .map(|l| {
                let s = l.commit.as_ref().and_then(|c| sums.get(c));
                BlameOut {
                    line: l.line,
                    text: l.text,
                    author: s.map(|s| s.0.clone()),
                    time: s.map(|s| s.1),
                    summary: s.map(|s| s.2.clone()),
                    sha: l.commit,
                    kind: l.kind.as_str(),
                    grade: l.grade.letter(),
                    agent: l.agent.map(|a| a.tool_name()),
                }
            })
            .collect();
        Ok(json!({ "path": path, "lines": out }))
    })
    .await
}

pub async fn history(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<PathParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let Some(path) = some(p.path.clone()) else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Name a file.");
    };
    let limit = p.limit.unwrap_or(200).clamp(1, LOG_MAX);
    let lines = match p.lines.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
        None => None,
        Some(l) => {
            let parsed = l.split_once(',').and_then(|(a, b)| {
                Some((a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?))
            });
            match parsed {
                Some(range) => Some(range),
                None => return err(StatusCode::UNPROCESSABLE_ENTITY, "Lines are `start,end`."),
            }
        }
    };
    // Where the lines were counted; `WORK` and `INDEX` for local changes.
    let rev = some(p.rev.clone()).unwrap_or_else(|| "HEAD".into());
    let app2 = app.clone();
    read(&t, move |r| {
        let mut commits = match lines {
            Some(range) => r.line_history(&path, range, &rev, limit)?,
            None => r.file_history(&path, limit)?,
        };
        let marks = app2.repos.ai_marks(r);
        for c in &mut commits {
            c.commit.ai = marks.contains(&c.commit.sha);
        }
        Ok(json!({ "commits": commits }))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct ReflogParams {
    wt: Option<String>,
    r#ref: Option<String>,
    limit: Option<usize>,
}

pub async fn reflog(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<ReflogParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let name = some(p.r#ref.clone()).unwrap_or_else(|| "HEAD".into());
    let limit = p.limit.unwrap_or(200).clamp(1, LOG_MAX);
    read(&t, move |r| {
        Ok(json!({ "entries": r.reflog_entries(&name, limit)? }))
    })
    .await
}

fn short(sha: &str) -> String {
    sha.chars().take(7).collect()
}

/// A side nothing says more about.
const INCOMING: &str = "incoming";

/// Names for the two sides of a conflict, from the operation in progress.
fn conflict_labels(r: &Repo) -> (String, String) {
    let head = r
        .head()
        .ok()
        .and_then(|h| h.branch)
        .unwrap_or_else(|| "HEAD".into());
    let op = r.op_state().ok().flatten();
    let branch_at = |sha: &str| -> Option<String> {
        r.branches()
            .ok()?
            .into_iter()
            .find(|b| b.sha == sha)
            .map(|b| b.name)
    };
    match op {
        Some(o) if o.kind == "rebase" => {
            let onto = o
                .onto
                .as_deref()
                .map(|s| branch_at(s).unwrap_or_else(|| short(s)))
                .unwrap_or_else(|| "the commits before".into());
            (onto, o.head_name.unwrap_or_else(|| "your commit".into()))
        }
        Some(o) if o.kind == "merge" => (
            head,
            o.label
                .or_else(|| o.onto.as_deref().map(short))
                .unwrap_or_else(|| INCOMING.into()),
        ),
        Some(o) => (
            head,
            o.onto
                .as_deref()
                .map(short)
                .unwrap_or_else(|| INCOMING.into()),
        ),
        None => (head, INCOMING.into()),
    }
}

pub async fn conflict(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<PathParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let Some(path) = some(p.path.clone()).filter(|p| safe_rel(p)) else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Name a file in the repo.");
    };
    read(&t, move |r| {
        let sides = r.conflict(&path)?;
        let (ours, mut theirs) = conflict_labels(r);
        // No operation is in progress after a stash that didn't fit: only
        // git's marker says what came in.
        let from_stash = |text: &String| text.contains("\n>>>>>>> Stashed changes");
        if theirs == INCOMING && sides.merged.as_ref().is_some_and(from_stash) {
            theirs = "the stash".into();
        }
        Ok(json!({
            "path": sides.path,
            "kind": sides.kind,
            "base": sides.base,
            "ours": sides.ours,
            "theirs": sides.theirs,
            "merged": sides.merged,
            "diff3": sides.diff3,
            "has_ours": sides.has_ours,
            "has_theirs": sides.has_theirs,
            "ours_label": ours,
            "theirs_label": theirs,
            "binary": sides.binary,
        }))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct PlanParams {
    wt: Option<String>,
    onto: Option<String>,
}

pub async fn rebase_plan(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<PlanParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let onto = some(p.onto.clone());
    let app2 = app.clone();
    read(&t, move |r| {
        let moves = r.rebase_moves(onto.as_deref())?;
        let (onto, mut commits): (String, Vec<LogCommit>) = r.rebase_plan(onto.as_deref())?;
        let marks = app2.repos.ai_marks(r);
        for c in &mut commits {
            c.ai = marks.contains(&c.sha);
        }
        Ok(json!({ "onto": onto, "commits": commits, "moves": moves }))
    })
    .await
}

/// The commit template and past messages, for the commit box.
pub async fn message(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => read(&t, |r| r.message_help()).await,
        Err(r) => r,
    }
}

#[derive(Deserialize)]
pub struct FilesParams {
    q: String,
    #[serde(default = "a_few")]
    limit: usize,
    wt: Option<String>,
}

fn a_few() -> usize {
    20
}

/// Files of the checkout by name, for the palette.
pub async fn files(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<FilesParams>,
) -> Response {
    match target(&app, &ws, &repo, p.wt).await {
        Ok(t) => {
            read(&t, move |r| {
                Ok(json!({ "files": r.find_files(&p.q, p.limit.min(200))? }))
            })
            .await
        }
        Err(r) => r,
    }
}

#[derive(Deserialize)]
pub struct IgnoreParams {
    pattern: String,
    wt: Option<String>,
}

pub async fn ignore_match(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<IgnoreParams>,
) -> Response {
    match target(&app, &ws, &repo, p.wt).await {
        Ok(t) => read(&t, move |r| r.ignore_match(&p.pattern)).await,
        Err(r) => r,
    }
}

pub async fn undo_list(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let entries = app.repos.undo.list(&t.at);
    read(&t, move |r| {
        let now = super::undo::Now::new(r);
        Ok(entries
            .into_iter()
            .map(|e| {
                let why = now.blocked(&e.action);
                super::undo::WireEntry {
                    available: why.is_none(),
                    why,
                    id: e.id,
                    title: e.title,
                    time: e.time,
                }
            })
            .collect::<Vec<_>>())
    })
    .await
}

#[derive(Deserialize)]
pub struct WsParam {
    ws: String,
}

pub async fn activity_list(State(app): State<Arc<AppState>>, Query(p): Query<WsParam>) -> Response {
    Json(app.repos.activities.list(&p.ws)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_repo() {
        assert!(safe_rel("src/a b.ts"));
        assert!(!safe_rel("../secret"));
        assert!(!safe_rel("src/../../x"));
        assert!(!safe_rel("/etc/passwd"));
        assert!(!safe_rel(""));
    }

    #[test]
    fn svg_is_never_served_as_a_document() {
        assert_eq!(mime("logo.svg"), "application/octet-stream");
        assert_eq!(mime("a.PNG"), "image/png");
    }
}
