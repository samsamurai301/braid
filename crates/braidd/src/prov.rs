//! The authorship overlay: per file, how many lines agents wrote, agents
//! wrote and people changed, and people wrote (on evidence). It feeds the
//! AI share lens through the map's wire nodes.
//!
//! A background thread blames the files that matter (those named in any
//! sealed note reachable from HEAD, and those with pending ledger lines)
//! when a workspace opens, then again whenever an agent edits one, a commit
//! is sealed, or the watcher sees one change.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use braid_git::Repo;
use braid_graph::NodeId;
use braid_prov::{Blamer, Counts, Ledger, counts};

use crate::state::{AppState, WsHandle, lock};

/// Work for the overlay thread.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AuthJob {
    /// One file, if it has any known authorship or pending lines.
    File {
        ws: String,
        repo: NodeId,
        root: PathBuf,
        path: String,
    },
    /// Every file a note reachable from HEAD names, plus pending files.
    Repo {
        ws: String,
        repo: NodeId,
        root: PathBuf,
    },
}

#[derive(Default)]
pub struct Prov {
    tx: Mutex<Option<Sender<AuthJob>>>,
    rx: Mutex<Option<Receiver<AuthJob>>>,
}

impl Prov {
    fn channel(&self) -> Sender<AuthJob> {
        let mut tx = lock(&self.tx);
        if let Some(t) = tx.as_ref() {
            return t.clone();
        }
        let (t, r) = mpsc::channel();
        *tx = Some(t.clone());
        *lock(&self.rx) = Some(r);
        t
    }

    pub fn sender(&self) -> Option<Sender<AuthJob>> {
        Some(self.channel())
    }

    pub fn queue(&self, job: AuthJob) {
        let _ = self.channel().send(job);
    }

    /// Queues a full scan of every repo in a workspace.
    pub fn scan_workspace(&self, h: &WsHandle) {
        let repos = h.lock().ws.repos();
        for r in repos.into_iter().filter(|r| r.error.is_none()) {
            self.queue(AuthJob::Repo {
                ws: h.id.clone(),
                repo: r.id,
                root: r.root,
            });
        }
    }

    /// Starts the overlay thread once.
    pub fn start(&self, app: Arc<AppState>) {
        let _ = self.channel();
        let Some(rx) = lock(&self.rx).take() else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("braid-authorship".into())
            .spawn(move || worker(app, rx));
        if let Err(e) = spawned {
            tracing::warn!("can't start the authorship thread: {e}");
        }
    }
}

fn worker(app: Arc<AppState>, rx: Receiver<AuthJob>) {
    let ledger = match Ledger::open_in(&app.home) {
        Ok(l) => Some(l),
        Err(e) => {
            tracing::warn!("authorship overlay without the ledger: {e}");
            None
        }
    };
    // Per repo root: the paths any reachable note names.
    let mut noted: HashMap<PathBuf, HashSet<String>> = HashMap::new();
    while let Ok(first) = rx.recv() {
        // Gather a burst, so one save or one rebase is one pass.
        let mut jobs: BTreeSet<AuthJob> = BTreeSet::new();
        jobs.insert(first);
        while let Ok(j) = rx.recv_timeout(Duration::from_millis(60)) {
            jobs.insert(j);
            if jobs.len() > 10_000 {
                break;
            }
        }
        let started = Instant::now();
        // Per (workspace, repo): whether to rescan it, and the files asked for.
        let mut repos: BTreeMap<(String, NodeId, PathBuf), (bool, BTreeSet<String>)> =
            BTreeMap::new();
        for job in jobs {
            match job {
                AuthJob::File {
                    ws,
                    repo,
                    root,
                    path,
                } => {
                    repos.entry((ws, repo, root)).or_default().1.insert(path);
                }
                AuthJob::Repo { ws, repo, root } => {
                    repos.entry((ws, repo, root)).or_default().0 = true;
                }
            }
        }
        let handles = app.workspaces.blocking_read().clone();
        let mut by_ws: HashMap<String, Vec<(NodeId, Option<Counts>)>> = HashMap::new();
        let mut scanned = 0usize;
        for ((ws, repo, root), (scan, mut paths)) in repos {
            let Some(h) = handles.iter().find(|h| h.id == ws) else {
                continue;
            };
            let Ok(git) = Repo::open(&root) else { continue };
            // A scan, a first look at this repo or a big burst reads every
            // note once; a save or two reads only the notes it needs.
            let eager = scan || !noted.contains_key(&root) || paths.len() > 8;
            let blamer = if eager {
                match Blamer::eager(git) {
                    Ok(b) => b,
                    Err(e) => {
                        tracing::warn!("can't read the notes of {}: {e}", root.display());
                        continue;
                    }
                }
            } else {
                Blamer::lazy(git)
            };
            if eager {
                noted.insert(root.clone(), blamer.noted_paths().unwrap_or_default());
            }
            if scan {
                scanned += 1;
                paths.extend(noted.get(&root).into_iter().flatten().cloned());
                if let Some(l) = &ledger
                    && let Ok(p) = l.pending_files(&root)
                {
                    paths.extend(p);
                }
            }
            let named = noted.get(&root);
            let mut todo: Vec<(NodeId, String)> = Vec::new();
            {
                let inner = h.lock();
                let known: HashSet<NodeId> = inner.auth_files().copied().collect();
                for path in paths {
                    let Some(node) = inner.file_at(repo, &path) else {
                        continue;
                    };
                    let pending = || {
                        ledger
                            .as_ref()
                            .and_then(|l| l.pending(&root, Some(&path)).ok())
                            .is_some_and(|p| !p.is_empty())
                    };
                    if known.contains(&node)
                        || named.is_some_and(|n| n.contains(&path))
                        || pending()
                    {
                        todo.push((node, path));
                    }
                }
            }
            let counted = blame_all(&app.home, &blamer, todo);
            by_ws.entry(ws).or_default().extend(counted);
        }
        let blamed: usize = by_ws.values().map(Vec::len).sum();
        let ms = started.elapsed().as_millis() as u64;
        if scanned == 0 {
            tracing::debug!(files = blamed, ms, "authorship");
        } else {
            tracing::info!(repos = scanned, files = blamed, ms, "authorship");
        }
        for (ws, updates) in by_ws {
            if let Some(h) = handles.iter().find(|h| h.id == ws) {
                h.set_auth(updates);
            }
        }
    }
}

/// Blames `files` on a few threads (each `git blame` is its own process),
/// each with its own ledger connection.
fn blame_all(
    home: &Path,
    blamer: &Blamer,
    files: Vec<(NodeId, String)>,
) -> Vec<(NodeId, Option<Counts>)> {
    if files.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 4)
        .min(files.len());
    if threads <= 1 {
        let ledger = Ledger::open_in(home).ok();
        return files
            .into_iter()
            .map(|(node, path)| (node, count(blamer, ledger.as_ref(), &path)))
            .collect();
    }
    let next = AtomicUsize::new(0);
    let files = &files;
    let next = &next;
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(move || {
                    let ledger = Ledger::open_in(home).ok();
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some((node, path)) = files.get(i) else {
                            break;
                        };
                        out.push((*node, count(blamer, ledger.as_ref(), path)));
                    }
                    out
                })
            })
            .collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect()
    })
}

fn count(blamer: &Blamer, ledger: Option<&Ledger>, path: &str) -> Option<Counts> {
    blamer.blame(ledger, path).ok().map(|lines| counts(&lines))
}
