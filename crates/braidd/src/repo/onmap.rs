//! A diff as the map shows it: how many lines it changes in each region.
//! The layout isn't touched; the UI colours the regions it has with these
//! counts instead of the last 24 hours'.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use braid_git::diff::DiffSpec;
use braid_git::{NumstatEntry, Repo};
use braid_graph::NodeId;
use serde::{Deserialize, Serialize};

use super::reads::spec_of;
use super::{err, read, target};
use crate::state::{AppState, WsInner};

/// Files named that aren't on the map now.
const GONE: usize = 50;

#[derive(Deserialize)]
pub struct MapParams {
    wt: Option<String>,
    from: Option<String>,
    sha: Option<String>,
    base: Option<String>,
    index: Option<u32>,
    parent: Option<usize>,
}

#[derive(Debug, Default, Serialize)]
struct OnMap {
    /// `[node, lines changed, files changed]` for every file on the map that
    /// changes and everything that holds it, up to the workspace.
    nodes: Vec<(String, u64, u64)>,
    lines: u64,
    files: usize,
    /// Changed files that aren't on the map now, counted in the nearest
    /// folder that is.
    gone: Vec<String>,
    gone_count: usize,
    /// For a branch: the branch it is measured from.
    against: Option<String>,
}

pub async fn get(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<MapParams>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let (Some(h), Ok(node)) = (app.find(&ws).await, repo.parse::<NodeId>()) else {
        return err(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let some = |s: Option<String>| s.filter(|s| !s.is_empty());
    let (sha, base) = (some(p.sha), some(p.base));
    let from = p.from.unwrap_or_else(|| "commit".into());
    let branch = (from == "branch").then(|| sha.clone().unwrap_or_default());
    let spec = match branch {
        Some(_) => Ok(DiffSpec::Work),
        None => spec_of(&from, sha, base, p.index, p.parent),
    };
    let spec = match spec {
        Ok(s) => s,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    read(&t, move |r| {
        let (spec, against) = match &branch {
            Some(b) => {
                let (spec, against) = since_fork(r, b)?;
                (spec, Some(against))
            }
            None => (spec, None),
        };
        let files = r.changed_lines(&spec)?;
        let missing = {
            let inner = h.lock();
            files.iter().any(|f| found(&inner, node, f, None).is_none())
        };
        // Renamed since: the map has the file under a later name.
        let later = match &spec {
            DiffSpec::Commit { sha, .. } | DiffSpec::Range { sha, .. } if missing => r
                .renames(sha, "HEAD")?
                .into_iter()
                .map(|x| (x.from, x.to))
                .collect(),
            _ => HashMap::new(),
        };
        Ok(OnMap {
            against,
            ..place(&h.lock(), node, &files, &later)
        })
    })
    .await
}

/// What a branch changed since it left the one the repo integrates into,
/// here or on origin, whichever it left last.
fn since_fork(r: &Repo, branch: &str) -> braid_git::Result<(DiffSpec, String)> {
    let no = |m: String| Err(braid_git::Error::Invalid(m));
    let sha = r.commit_sha(branch)?;
    let name = ["refs/heads/", "refs/remotes/"]
        .iter()
        .find_map(|p| branch.strip_prefix(p))
        .unwrap_or(branch);
    let Some(main) = r.default_branch()? else {
        return no("This repo has no main branch to measure from.".into());
    };
    let here = format!("refs/heads/{main}");
    let there = format!("refs/remotes/origin/{main}");
    if name == main || name.strip_prefix("origin/") == Some(main.as_str()) {
        return no(format!(
            "{main} is what other branches are measured from. Pick one of its commits instead."
        ));
    }
    match r.forked_at(&sha, &[&here, &there])? {
        Some(base) => Ok((DiffSpec::Range { base, sha }, main)),
        None => no(format!("{name} and {main} have no commit in common.")),
    }
}

/// The file's node, by its name after the change, before it, or later.
fn found(
    inner: &WsInner,
    repo: NodeId,
    f: &NumstatEntry,
    later: Option<&HashMap<String, String>>,
) -> Option<NodeId> {
    inner
        .file_at(repo, &f.path)
        .or_else(|| inner.file_at(repo, f.orig.as_deref()?))
        .or_else(|| inner.file_at(repo, later?.get(&f.path)?))
}

fn place(
    inner: &WsInner,
    repo: NodeId,
    files: &[NumstatEntry],
    later: &HashMap<String, String>,
) -> OnMap {
    let mut sums: HashMap<NodeId, (u64, u64)> = HashMap::new();
    let mut out = OnMap {
        files: files.len(),
        ..OnMap::default()
    };
    for f in files {
        let lines = f.change.lines();
        out.lines += lines;
        let id = found(inner, repo, f, Some(later)).unwrap_or_else(|| {
            out.gone_count += 1;
            if out.gone.len() < GONE {
                out.gone.push(f.path.clone());
            }
            inner.node_at(repo, &f.path)
        });
        for n in inner.graph().lineage(id) {
            let sum = sums.entry(n).or_default();
            sum.0 += lines;
            sum.1 += 1;
        }
    }
    out.nodes = sums
        .into_iter()
        .map(|(id, (lines, files))| (id.to_string(), lines, files))
        .collect();
    out.nodes.sort_unstable();
    out
}
