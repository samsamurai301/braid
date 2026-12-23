//! Watches every repo and `braid.toml`, batches events and refreshes what
//! they touched.

use std::collections::BTreeSet;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify::event::{AccessKind, AccessMode, EventKind};
use notify::{RecursiveMode, Watcher};

use crate::state::WsHandle;

/// Wait for this much quiet before acting on a batch...
const QUIET: Duration = Duration::from_millis(120);
/// ...but never longer than this after the first event.
const MAX_WAIT: Duration = Duration::from_millis(400);

pub fn start(handle: Arc<WsHandle>) -> notify::Result<notify::RecommendedWatcher> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res
            && is_change(&event.kind)
        {
            for p in event.paths {
                let _ = tx.send(p);
            }
        }
    })?;

    let (roots, manifest) = {
        let inner = handle.lock();
        let roots: Vec<PathBuf> = inner
            .ws
            .repos()
            .into_iter()
            .filter(|r| r.error.is_none())
            .map(|r| r.root)
            .collect();
        (roots, inner.ws.manifest_path().to_path_buf())
    };
    for root in &roots {
        if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
            tracing::warn!(root = %root.display(), "can't watch: {e}");
        }
    }
    if let Some(dir) = manifest.parent() {
        let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
    }
    let manifest = manifest.canonicalize().unwrap_or(manifest);

    tokio::spawn(async move {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            let started = tokio::time::Instant::now();
            loop {
                let left = MAX_WAIT.saturating_sub(started.elapsed());
                if left.is_zero() {
                    break;
                }
                match tokio::time::timeout(QUIET.min(left), rx.recv()).await {
                    Ok(Some(p)) => batch.push(p),
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
            let h = handle.clone();
            let manifest = manifest.clone();
            let _ = tokio::task::spawn_blocking(move || apply(&h, &manifest, batch)).await;
        }
    });
    Ok(watcher)
}

/// Whether a file changed, or was only looked at. Linux tells of every
/// file opened: each read by git would count as a change, which has the
/// map and the git client read again, and so on without end.
fn is_change(kind: &EventKind) -> bool {
    match kind {
        EventKind::Access(how) => *how == AccessKind::Close(AccessMode::Write),
        _ => true,
    }
}

fn apply(handle: &WsHandle, manifest: &std::path::Path, batch: Vec<PathBuf>) {
    if hints_worktrees(handle, &batch) {
        handle.worktrees_dirty.notify_one();
    }
    let files: Vec<PathBuf> = batch
        .iter()
        .filter(|p| relevant(p) || worktree_record(p))
        .cloned()
        .collect();
    if !files.is_empty() {
        handle.touched(files);
    }
    // The git client: any change to a repo's files, index, HEAD, refs or
    // operation state means its status may differ.
    let git_touched: BTreeSet<braid_graph::NodeId> = {
        let inner = handle.lock();
        batch
            .iter()
            .filter(|p| git_state(p))
            .filter_map(|p| inner.ws.repo_containing(p))
            .map(|(id, _)| id)
            .collect()
    };
    for repo in git_touched {
        let _ = handle.repo_events.send(crate::repo::RepoEvent::Changed {
            ws: handle.id.clone(),
            repo: repo.to_string(),
        });
    }
    if batch
        .iter()
        .any(|p| p == manifest || p.ends_with(braid_ws::MANIFEST_FILE))
    {
        handle.update(|ws| ws.refresh_all());
        return;
    }
    let (repos, touched): (BTreeSet<_>, Vec<_>) = {
        let inner = handle.lock();
        let hits: Vec<(braid_graph::NodeId, String)> = batch
            .iter()
            .filter(|p| relevant(p))
            .filter_map(|p| inner.ws.repo_containing(p))
            .collect();
        (hits.iter().map(|(id, _)| *id).collect(), hits)
    };
    for repo in &repos {
        handle.update(|ws| ws.refresh_repo(*repo));
    }
    // Authorship: saved files may have changed it; a new note certainly has.
    let jobs = crate::state::lock(&handle.auth_jobs).clone();
    if let Some(jobs) = jobs {
        let roots: std::collections::HashMap<_, _> = handle
            .lock()
            .ws
            .repos()
            .into_iter()
            .map(|r| (r.id, r.root.canonicalize().unwrap_or(r.root)))
            .collect();
        for (repo, rel) in touched {
            let Some(root) = roots.get(&repo).cloned() else {
                continue;
            };
            let job = if rel.starts_with(".git/refs/notes/") || rel == ".git/HEAD" {
                crate::prov::AuthJob::Repo {
                    ws: handle.id.clone(),
                    repo,
                    root,
                }
            } else if rel.starts_with(".git/") {
                continue;
            } else {
                crate::prov::AuthJob::File {
                    ws: handle.id.clone(),
                    repo,
                    root,
                    path: rel,
                }
            };
            let _ = jobs.send(job);
        }
    }
}

/// Whether the batch may have changed a worktree: a save inside one, or
/// git's own record of worktrees and branches.
fn hints_worktrees(handle: &WsHandle, batch: &[PathBuf]) -> bool {
    let worktrees = crate::state::lock(&handle.wt_paths);
    batch
        .iter()
        .any(|p| worktree_record(p) || (relevant(p) && worktrees.iter().any(|w| p.starts_with(w))))
}

/// A ref move, or a change under `.git/worktrees/` other than an index, a
/// lock or a reflog: a worktree added, removed, switched, locked or parked.
fn worktree_record(path: &std::path::Path) -> bool {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    let Some(i) = parts.iter().position(|p| *p == ".git") else {
        return false;
    };
    let rest = &parts[i + 1..];
    if rest.last().is_some_and(|l| l.ends_with(".lock")) {
        return false;
    }
    match rest.first() {
        Some(&"worktrees") => !rest.get(2).is_some_and(|f| *f == "index" || *f == "logs"),
        Some(&"HEAD") | Some(&"refs") | Some(&"packed-refs") => true,
        _ => false,
    }
}

/// Whether a change can alter what `git status`, the branch list or the
/// operation banner show: working-tree files (not dependency folders), and
/// in `.git` the index, HEAD, refs and the state of a merge, rebase,
/// cherry-pick, revert or bisect. Objects, logs and locks don't.
fn git_state(path: &std::path::Path) -> bool {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts.contains(&"node_modules") || parts.last().is_some_and(|l| l.ends_with(".lock")) {
        return false;
    }
    let Some(i) = parts.iter().position(|p| *p == ".git") else {
        return true;
    };
    let mut rest = &parts[i + 1..];
    if rest.first() == Some(&"worktrees") && rest.len() > 2 {
        rest = &rest[2..];
    }
    matches!(
        rest.first(),
        Some(
            &"index"
                | &"HEAD"
                | &"refs"
                | &"packed-refs"
                | &"MERGE_HEAD"
                | &"CHERRY_PICK_HEAD"
                | &"REVERT_HEAD"
                | &"rebase-merge"
                | &"rebase-apply"
                | &"BISECT_LOG"
        )
    )
}

/// Skips dependency folders and git internals, except the refs that move
/// when someone commits or switches branch.
fn relevant(path: &std::path::Path) -> bool {
    let parts: Vec<&str> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    if parts.contains(&"node_modules") {
        return false;
    }
    match parts.iter().position(|p| *p == ".git") {
        None => true,
        Some(i) => {
            let rest = &parts[i + 1..];
            matches!(
                rest.first(),
                Some(&"HEAD") | Some(&"refs") | Some(&"packed-refs")
            ) && !rest.last().is_some_and(|l| l.ends_with(".lock"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn opening_a_file_is_no_change() {
        for looked in [
            AccessKind::Any,
            AccessKind::Read,
            AccessKind::Open(AccessMode::Any),
            AccessKind::Close(AccessMode::Read),
        ] {
            assert!(!is_change(&EventKind::Access(looked)), "{looked:?}");
        }
        assert!(is_change(&EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        assert!(is_change(&EventKind::Any));
        assert!(is_change(&EventKind::Modify(
            notify::event::ModifyKind::Any
        )));
    }

    #[test]
    fn git_state_follows_the_index_and_operations_not_objects() {
        assert!(git_state(Path::new("/w/web/src/a.ts")));
        assert!(git_state(Path::new("/w/web/.git/index")));
        assert!(git_state(Path::new("/w/web/.git/MERGE_HEAD")));
        assert!(git_state(Path::new("/w/web/.git/rebase-merge/msgnum")));
        assert!(git_state(Path::new("/w/web/.git/worktrees/cart/index")));
        assert!(!git_state(Path::new("/w/web/.git/index.lock")));
        assert!(!git_state(Path::new("/w/web/.git/objects/ab/cd")));
        assert!(!git_state(Path::new("/w/web/.git/logs/HEAD")));
        assert!(!git_state(Path::new("/w/web/node_modules/x/y.js")));
    }

    #[test]
    fn keeps_source_files_and_ref_moves_only() {
        assert!(relevant(Path::new("/w/web/src/a.ts")));
        assert!(relevant(Path::new("/w/web/.git/HEAD")));
        assert!(relevant(Path::new("/w/web/.git/refs/heads/main")));
        assert!(!relevant(Path::new("/w/web/.git/refs/heads/main.lock")));
        assert!(!relevant(Path::new("/w/web/.git/objects/ab/cdef")));
        assert!(!relevant(Path::new("/w/web/.git/index")));
        assert!(!relevant(Path::new("/w/web/node_modules/x/index.js")));
    }

    #[test]
    fn worktree_records_are_adds_parks_switches_and_ref_moves() {
        assert!(worktree_record(Path::new("/w/web/.git/worktrees/cart")));
        assert!(worktree_record(Path::new(
            "/w/web/.git/worktrees/cart/braid-worktree.toml"
        )));
        assert!(worktree_record(Path::new(
            "/w/web/.git/worktrees/cart/HEAD"
        )));
        assert!(worktree_record(Path::new(
            "/w/web/.git/refs/heads/braid/cart"
        )));
        assert!(!worktree_record(Path::new(
            "/w/web/.git/worktrees/cart/index"
        )));
        assert!(!worktree_record(Path::new(
            "/w/web/.git/worktrees/cart/logs/HEAD"
        )));
        assert!(!worktree_record(Path::new(
            "/w/web/.git/worktrees/cart/HEAD.lock"
        )));
        assert!(!worktree_record(Path::new("/w/web/.git/objects/ab/cd")));
        assert!(!worktree_record(Path::new("/w/web/src/a.ts")));
    }
}
