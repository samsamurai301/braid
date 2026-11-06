//! The authorship overlay: per file, how many lines agents wrote, agents
//! wrote and people changed, and people wrote (on evidence). It feeds the
//! AI share lens through the map's wire nodes.
//!
//! A background thread blames the files that matter (those named in any
//! sealed note reachable from HEAD, and those with pending ledger lines)
//! when a workspace opens, then again whenever an agent edits one, a commit
//! is sealed, or the watcher sees one change.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use braid_git::Repo;
use braid_graph::NodeId;
use braid_prov::{AI_REF, AuthorshipLog, BRAID_REF, BraidNote, Ledger, blame, counts};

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
    let mut noted: HashMap<PathBuf, BTreeSet<String>> = HashMap::new();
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
        let mut files: BTreeSet<(String, NodeId, PathBuf, String)> = BTreeSet::new();
        let mut scanned: HashSet<(String, NodeId)> = HashSet::new();
        for job in jobs {
            match job {
                AuthJob::File {
                    ws,
                    repo,
                    root,
                    path,
                } => {
                    files.insert((ws, repo, root, path));
                }
                AuthJob::Repo { ws, repo, root } => {
                    if !scanned.insert((ws.clone(), repo)) {
                        continue;
                    }
                    let named = noted_paths(&root);
                    let mut all = named.clone();
                    if let Some(l) = &ledger
                        && let Ok(p) = l.pending_files(&root)
                    {
                        all.extend(p);
                    }
                    noted.insert(root.clone(), named);
                    for path in all {
                        files.insert((ws.clone(), repo, root.clone(), path));
                    }
                }
            }
        }
        let mut by_ws: HashMap<String, Vec<(NodeId, Option<braid_prov::Counts>)>> = HashMap::new();
        let handles = app.workspaces.blocking_read().clone();
        for (ws, repo, root, path) in files {
            let Some(h) = handles.iter().find(|h| h.id == ws) else {
                continue;
            };
            let (node, known) = {
                let inner = h.lock();
                let node = inner.file_at(repo, &path);
                let known = node.is_some_and(|n| inner.auth_files().any(|f| *f == n));
                (node, known)
            };
            let Some(node) = node else { continue };
            let pending = ledger
                .as_ref()
                .and_then(|l| l.pending(&root, Some(&path)).ok())
                .is_some_and(|p| !p.is_empty());
            let named = noted
                .entry(root.clone())
                .or_insert_with(|| noted_paths(&root))
                .contains(&path);
            if !(known || pending || named) {
                continue;
            }
            let c = Repo::open(&root)
                .ok()
                .and_then(|r| blame(ledger.as_ref(), &r, &path, None).ok())
                .map(|lines| counts(&lines));
            by_ws.entry(ws).or_default().push((node, c));
        }
        for (ws, updates) in by_ws {
            if let Some(h) = handles.iter().find(|h| h.id == ws) {
                h.set_auth(updates);
            }
        }
    }
}

/// Files named by notes on commits reachable from HEAD.
fn noted_paths(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(repo) = Repo::open(root) else {
        return out;
    };
    let mut notes = repo.all_notes(AI_REF).unwrap_or_default();
    let braid = repo.all_notes(BRAID_REF).unwrap_or_default();
    if notes.is_empty() && braid.is_empty() {
        return out;
    }
    let history: HashSet<String> = repo
        .rev_list(&["HEAD"], &[], 2_000_000)
        .unwrap_or_default()
        .into_iter()
        .collect();
    notes.retain(|(c, _)| history.contains(c));
    for (_, text) in notes {
        if let Ok(log) = AuthorshipLog::parse(&text) {
            out.extend(log.files.into_iter().map(|(p, _)| p));
        }
    }
    for (c, text) in braid {
        if history.contains(&c)
            && let Ok(note) = BraidNote::parse(&text)
        {
            out.extend(note.mixed.into_keys());
        }
    }
    out
}
