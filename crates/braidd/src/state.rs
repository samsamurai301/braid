use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use braid_graph::{Delta, Graph, Node, NodeId, NodeKind, Workspace};
use braid_map::{Anchors, Rect, State};
use braid_prov::Counts;
use braid_stream::{DiffLog, WireDelta, WireNode};
use tokio::sync::{Notify, RwLock, broadcast};

use crate::layout;

/// Deltas kept for clients that reconnect.
const LOG_SIZE: usize = 256;
/// How long a one-time login code stays valid.
const CODE_TTL: Duration = Duration::from_secs(60);

pub struct AppState {
    pub token: String,
    pub home: PathBuf,
    pub port: u16,
    pub dev: bool,
    pub workspaces: RwLock<Vec<Arc<WsHandle>>>,
    pub shutdown: Notify,
    pub agents: crate::agents::Agents,
    pub prov: crate::prov::Prov,
    pub worktrees: crate::worktrees::Worktrees,
    /// The git client: activities, undo, and repo frames (ADR-013).
    pub repos: crate::repo::Repos,
    /// Who is changing the same code (ADR-014).
    pub overlaps: crate::overlaps::Overlaps,
    codes: Mutex<HashMap<String, Instant>>,
}

/// One served workspace.
pub struct WsHandle {
    pub id: String,
    pub inner: Mutex<WsInner>,
    pub tx: broadcast::Sender<Update>,
    pub(crate) watcher: Mutex<Option<notify::RecommendedWatcher>>,
    /// Where file changes go for the authorship overlay.
    pub auth_jobs: Mutex<Option<std::sync::mpsc::Sender<crate::prov::AuthJob>>>,
    /// Something may have changed a worktree: read the list again.
    pub worktrees_dirty: Notify,
    /// The linked worktrees' folders (canonical), to route watcher events.
    pub wt_paths: Mutex<HashSet<PathBuf>>,
    /// The ones outside every repo, which need watches of their own.
    pub wt_watched: Mutex<HashSet<PathBuf>>,
    /// Something changed that overlaps depend on, and which paths.
    pub overlaps_dirty: Notify,
    pub touches: Mutex<crate::overlaps::Touches>,
    /// Where the watcher reports repos whose git state changed.
    pub repo_events: broadcast::Sender<crate::repo::RepoEvent>,
    /// No longer served: its loops stop at their next turn.
    closed: AtomicBool,
}

#[derive(Clone, Debug)]
pub struct Update {
    pub from: u64,
    pub to: u64,
    pub delta: Arc<WireDelta>,
}

pub struct WsInner {
    pub ws: Workspace,
    pub log: DiffLog,
    layout: State<NodeId>,
    wire: HashMap<NodeId, WireNode>,
    map_path: PathBuf,
    saved_anchors: Anchors,
    /// Authorship per file, for files with any known line.
    auth: HashMap<NodeId, Counts>,
    /// (repo, repo-relative path) → node.
    paths: HashMap<(NodeId, String), NodeId>,
}

impl AppState {
    pub fn new(home: PathBuf, token: String, port: u16, dev: bool) -> Self {
        Self {
            agents: crate::agents::Agents::open(&home),
            prov: crate::prov::Prov::default(),
            worktrees: crate::worktrees::Worktrees::new(&home),
            repos: crate::repo::Repos::new(&home),
            overlaps: crate::overlaps::Overlaps::default(),
            token,
            home,
            port,
            dev,
            workspaces: RwLock::new(Vec::new()),
            shutdown: Notify::new(),
            codes: Mutex::new(HashMap::new()),
        }
    }

    /// Opens every workspace in the registry that isn't open yet, and
    /// starts watching it.
    pub async fn load_registry(self: &Arc<Self>) {
        let home = self.home.clone();
        let registry = match braid_ws::Registry::load(&home) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("can't read the workspace registry: {e}");
                return;
            }
        };
        for entry in registry.workspaces {
            if self.find(&entry.id).await.is_some() {
                continue;
            }
            let manifest = entry.root.join(braid_ws::MANIFEST_FILE);
            if !manifest.is_file() {
                tracing::warn!(root = %entry.root.display(), "workspace has no braid.toml; skipped");
                continue;
            }
            let started = Instant::now();
            let home = home.clone();
            let opened = tokio::task::spawn_blocking(move || WsInner::open(&manifest, &home)).await;
            match opened {
                Ok(Ok(inner)) => {
                    let files = inner
                        .ws
                        .graph()
                        .root()
                        .and_then(|r| inner.ws.graph().node(r))
                        .map_or(0, |n| n.files);
                    tracing::info!(
                        workspace = %inner.ws.name,
                        files,
                        ms = started.elapsed().as_millis() as u64,
                        "indexed"
                    );
                    let handle = Arc::new(WsHandle {
                        auth_jobs: Mutex::new(self.prov.sender()),
                        repo_events: self.repos.events.clone(),
                        ..WsHandle::idle(inner)
                    });
                    match crate::watch::start(handle.clone()) {
                        Ok(w) => *lock(&handle.watcher) = Some(w),
                        Err(e) => tracing::warn!(
                            "can't watch files: {e}; the map updates every 10 minutes"
                        ),
                    }
                    self.workspaces.write().await.push(handle.clone());
                    self.prov.scan_workspace(&handle);
                    crate::worktrees::start(self.clone(), handle.clone());
                    crate::overlaps::start(self.clone(), handle.clone());
                }
                Ok(Err(e)) => {
                    tracing::warn!(root = %entry.root.display(), "can't open workspace: {e}")
                }
                Err(e) => tracing::warn!("indexing panicked: {e}"),
            }
        }
    }

    pub async fn find(&self, id: &str) -> Option<Arc<WsHandle>> {
        self.workspaces
            .read()
            .await
            .iter()
            .find(|w| w.id == id)
            .cloned()
    }

    pub async fn refresh_all(&self) {
        let handles = self.workspaces.read().await.clone();
        for h in handles {
            let _ = tokio::task::spawn_blocking(move || h.update(|ws| ws.refresh_all())).await;
        }
    }

    /// A one-time code that `/v1/session` trades for the token, so the token
    /// never appears in a URL or a process list.
    pub fn new_code(&self) -> std::io::Result<String> {
        let code = crate::token::random_hex(16)?;
        let mut codes = lock(&self.codes);
        codes.retain(|_, at| at.elapsed() < CODE_TTL);
        codes.insert(code.clone(), Instant::now());
        Ok(code)
    }

    pub fn redeem_code(&self, code: &str) -> bool {
        let mut codes = lock(&self.codes);
        codes.retain(|_, at| at.elapsed() < CODE_TTL);
        let found = codes.keys().find(|k| crate::token::same(k, code)).cloned();
        found.is_some_and(|k| codes.remove(&k).is_some())
    }
}

impl WsHandle {
    /// A workspace nothing watches or feeds yet.
    pub(crate) fn idle(inner: WsInner) -> WsHandle {
        WsHandle {
            id: inner.ws.id.clone(),
            tx: broadcast::channel(64).0,
            inner: Mutex::new(inner),
            watcher: Mutex::new(None),
            auth_jobs: Mutex::new(None),
            worktrees_dirty: Notify::new(),
            wt_paths: Mutex::new(HashSet::new()),
            wt_watched: Mutex::new(HashSet::new()),
            overlaps_dirty: Notify::new(),
            touches: Mutex::default(),
            repo_events: broadcast::channel(1).0,
            closed: AtomicBool::new(false),
        }
    }

    pub fn lock(&self) -> MutexGuard<'_, WsInner> {
        lock(&self.inner)
    }

    /// Stops serving it: the watcher goes (and with it the loop that reads
    /// its events), and the worktree loop ends when it next wakes.
    pub fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        lock(&self.watcher).take();
        self.worktrees_dirty.notify_one();
        self.overlaps_dirty.notify_one();
    }

    /// Files that changed, for the overlap checks.
    pub fn touched(&self, paths: impl IntoIterator<Item = PathBuf>) {
        let mut touches = lock(&self.touches);
        for p in paths {
            touches.add(p);
        }
        drop(touches);
        self.overlaps_dirty.notify_one();
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Runs a change on the workspace, then lays out and broadcasts what
    /// moved. Blocking: call from `spawn_blocking`.
    pub fn update(&self, change: impl FnOnce(&mut Workspace) -> braid_graph::Result<Delta>) {
        let mut inner = self.lock();
        match change(&mut inner.ws) {
            Ok(delta) if delta.is_empty() => {}
            Ok(_) => self.settle(&mut inner),
            Err(e) => tracing::warn!(workspace = %inner.ws.name, "update failed: {e}"),
        }
    }

    /// Sets (or, with None, clears) the authorship of files, then lays out
    /// and broadcasts what changed.
    pub fn set_auth(&self, updates: Vec<(NodeId, Option<Counts>)>) {
        let mut inner = self.lock();
        let mut changed = false;
        for (id, counts) in updates {
            let before = inner.auth.get(&id).copied();
            match counts {
                Some(c) if c.ai + c.mixed + c.human > 0 => {
                    inner.auth.insert(id, c);
                }
                _ => {
                    inner.auth.remove(&id);
                }
            }
            changed |= inner.auth.get(&id).copied() != before;
        }
        if changed {
            self.settle(&mut inner);
        }
    }

    pub fn tidy(&self) -> u64 {
        let mut inner = self.lock();
        inner.layout.tidy();
        self.settle(&mut inner);
        inner.log.version()
    }

    fn settle(&self, inner: &mut WsInner) {
        if let Some((version, delta)) = inner.settle() {
            // No receivers is fine.
            let _ = self.tx.send(Update {
                from: version - 1,
                to: version,
                delta,
            });
        }
    }
}

impl WsInner {
    pub fn open(manifest: &Path, home: &Path) -> braid_graph::Result<WsInner> {
        let ws = Workspace::open(manifest, home)?;
        let map_path = ws.root.join(".braid").join("map.json");
        let anchors = layout::load_anchors(&map_path);
        let mut inner = WsInner {
            ws,
            log: DiffLog::new(LOG_SIZE),
            layout: State::new(anchors.clone()),
            wire: HashMap::new(),
            map_path,
            saved_anchors: anchors,
            auth: HashMap::new(),
            paths: HashMap::new(),
        };
        inner.settle();
        Ok(inner)
    }

    pub fn graph(&self) -> &Graph {
        self.ws.graph()
    }

    pub fn wire(&self, id: NodeId) -> Option<&WireNode> {
        self.wire.get(&id)
    }

    /// The node for a repo-relative path, or the deepest folder above it
    /// that is on the map, or the repo itself.
    pub fn node_at(&self, repo: NodeId, path: &str) -> NodeId {
        let mut p = path.trim_matches('/');
        loop {
            if p.is_empty() {
                return repo;
            }
            if let Some(id) = self.paths.get(&(repo, p.to_string())) {
                return *id;
            }
            p = match p.rfind('/') {
                Some(i) => &p[..i],
                None => "",
            };
        }
    }

    /// The exact file node for a repo-relative path.
    pub fn file_at(&self, repo: NodeId, path: &str) -> Option<NodeId> {
        self.paths
            .get(&(repo, path.to_string()))
            .copied()
            .filter(|id| {
                self.graph()
                    .node(*id)
                    .is_some_and(|n| n.kind == NodeKind::File)
            })
    }

    /// Files with known authorship.
    pub fn auth_files(&self) -> impl Iterator<Item = &NodeId> {
        self.auth.keys()
    }

    /// What a client with `open` containers should hold right now.
    pub fn snapshot(&self, open: &HashSet<String>) -> Vec<WireNode> {
        let mut nodes: Vec<WireNode> = self
            .wire
            .values()
            .filter(|n| visible(n, open))
            .cloned()
            .collect();
        sort_parents_first(&mut nodes);
        nodes
    }

    /// The children of the given containers.
    pub fn children_of(&self, ids: &[String]) -> Vec<WireNode> {
        let mut out = Vec::new();
        for id in ids {
            let Ok(nid) = id.parse::<NodeId>() else {
                continue;
            };
            for kid in self.graph().children(nid) {
                if let Some(w) = self.wire.get(kid) {
                    out.push(w.clone());
                }
            }
        }
        out
    }

    /// Lays out the current graph and records what changed for clients.
    fn settle(&mut self) -> Option<(u64, Arc<WireDelta>)> {
        let rects = layout::compute(self.ws.graph(), &mut self.layout);
        layout::round_anchors(&mut self.layout.anchors);
        if self.layout.anchors != self.saved_anchors {
            match layout::save_anchors(&self.map_path, &self.layout.anchors) {
                Ok(()) => self.saved_anchors = self.layout.anchors.clone(),
                Err(e) => tracing::warn!("can't save {}: {e}", self.map_path.display()),
            }
        }
        let graph = self.ws.graph();
        self.auth.retain(|id, _| graph.node(*id).is_some());
        let mut sums: HashMap<NodeId, Counts> = HashMap::new();
        for (file, c) in &self.auth {
            for id in graph.lineage(*file) {
                sums.entry(id).or_default().add(c);
            }
        }
        self.paths.clear();
        for n in graph.nodes() {
            if let Some(repo) = n.repo
                && n.kind != NodeKind::Repo
            {
                self.paths.insert((repo, n.path.clone()), n.id);
            }
        }
        let mut next = HashMap::with_capacity(graph.len());
        let mut delta = WireDelta::default();
        for node in graph.nodes() {
            let w = wire_node(graph, node, rects.get(&node.id), sums.get(&node.id));
            if self.wire.get(&node.id) != Some(&w) {
                delta.upserts.push(w.clone());
            }
            next.insert(node.id, w);
        }
        for id in self.wire.keys() {
            if !next.contains_key(id) {
                delta.removes.push(id.to_string());
            }
        }
        self.wire = next;
        if delta.is_empty() {
            return None;
        }
        sort_parents_first(&mut delta.upserts);
        delta.removes.sort();
        Some(self.log.push(delta))
    }
}

/// Top tiers always; anything else when its parent (or itself) is open.
pub fn visible(n: &WireNode, open: &HashSet<String>) -> bool {
    n.is_top_tier() || open.contains(&n.id) || n.parent.as_ref().is_some_and(|p| open.contains(p))
}

fn wire_node(graph: &Graph, n: &Node, rect: Option<&Rect>, auth: Option<&Counts>) -> WireNode {
    let r = rect.copied().unwrap_or_default();
    let a = auth.copied().unwrap_or_default();
    WireNode {
        id: n.id.to_string(),
        kind: format!("{:?}", n.kind).to_lowercase(),
        parent: n.parent.map(|p| p.to_string()),
        name: n.name.clone(),
        path: n.path.clone(),
        lines: n.lines,
        files: n.files,
        changes: n.changes,
        binary: n.binary,
        kids: u32::try_from(graph.children(n.id).len()).unwrap_or(u32::MAX),
        rect: [r.x as f32, r.y as f32, r.w as f32, r.h as f32],
        ai: a.ai,
        mixed: a.mixed,
        human: a.human,
    }
}

fn sort_parents_first(nodes: &mut [WireNode]) {
    let rank = |k: &str| match k {
        "workspace" => 0,
        "group" => 1,
        "repo" => 2,
        _ => 3,
    };
    nodes.sort_by(|a, b| {
        rank(&a.kind)
            .cmp(&rank(&b.kind))
            .then_with(|| {
                a.path
                    .matches('/')
                    .count()
                    .cmp(&b.path.matches('/').count())
            })
            .then_with(|| a.id.cmp(&b.id))
    });
}

/// Locks a mutex, recovering the data if a panicking thread poisoned it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
