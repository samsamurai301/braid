//! Watches every repo and `braid.toml`, batches events and refreshes what
//! they touched.

use std::collections::BTreeSet;
use std::path::{Component, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify::{RecursiveMode, Watcher};

use crate::state::WsHandle;

/// Wait for this much quiet before acting on a batch...
const QUIET: Duration = Duration::from_millis(120);
/// ...but never longer than this after the first event.
const MAX_WAIT: Duration = Duration::from_millis(400);

pub fn start(handle: Arc<WsHandle>) -> notify::Result<notify::RecommendedWatcher> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<PathBuf>();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        if let Ok(event) = res {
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

fn apply(handle: &WsHandle, manifest: &std::path::Path, batch: Vec<PathBuf>) {
    if batch
        .iter()
        .any(|p| p == manifest || p.ends_with(braid_ws::MANIFEST_FILE))
    {
        handle.update(|ws| ws.refresh_all());
        return;
    }
    let repos: BTreeSet<_> = {
        let inner = handle.lock();
        batch
            .iter()
            .filter(|p| relevant(p))
            .filter_map(|p| inner.ws.repo_containing(p).map(|(id, _)| id))
            .collect()
    };
    for repo in repos {
        handle.update(|ws| ws.refresh_repo(repo));
    }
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
    fn keeps_source_files_and_ref_moves_only() {
        assert!(relevant(Path::new("/w/web/src/a.ts")));
        assert!(relevant(Path::new("/w/web/.git/HEAD")));
        assert!(relevant(Path::new("/w/web/.git/refs/heads/main")));
        assert!(!relevant(Path::new("/w/web/.git/refs/heads/main.lock")));
        assert!(!relevant(Path::new("/w/web/.git/objects/ab/cdef")));
        assert!(!relevant(Path::new("/w/web/.git/index")));
        assert!(!relevant(Path::new("/w/web/node_modules/x/index.js")));
    }
}
