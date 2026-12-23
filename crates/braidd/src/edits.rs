//! What agents wrote in the last day, by file: the Agents lens (ADR-014),
//! and which sessions are in the same files. Kept in memory, and rebuilt
//! from the event log when braidd starts.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use braid_agents::Agent;
use braid_graph::NodeId;
use braid_stream::{WireHeat, WireTouch};
use tokio::sync::broadcast;

use crate::state::{WsHandle, lock};

/// How far back the lens looks.
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Sessions named per node; the rest are counted.
const NAMED: usize = 4;

/// One call of a session that wrote a file.
#[derive(Clone, Debug)]
pub struct Edit {
    pub at: i64,
    /// Braid's session ID.
    pub session: String,
    pub agent: Agent,
    pub ws: String,
    pub repo: NodeId,
    /// The checkout it was made in, canonical.
    pub checkout: PathBuf,
    /// Relative to the checkout.
    pub path: String,
    pub added: u64,
    pub removed: u64,
}

/// Nodes of a workspace whose heat changed.
#[derive(Clone, Debug)]
pub struct Changed {
    pub ws: String,
    pub nodes: Arc<Vec<WireHeat>>,
}

pub struct Edits {
    list: Mutex<Vec<Edit>>,
    /// Workspace → what clients were last told.
    told: Mutex<HashMap<String, HashMap<String, WireHeat>>>,
    pub changed: broadcast::Sender<Changed>,
}

impl Default for Edits {
    fn default() -> Edits {
        Edits {
            list: Mutex::default(),
            told: Mutex::default(),
            changed: broadcast::channel(64).0,
        }
    }
}

impl Edits {
    pub fn add(&self, edits: impl IntoIterator<Item = Edit>) {
        lock(&self.list).extend(edits);
    }

    pub fn prune(&self, now: i64) {
        lock(&self.list).retain(|e| now - e.at < DAY_MS);
    }

    pub fn workspaces(&self) -> Vec<String> {
        let mut out: Vec<String> = lock(&self.list).iter().map(|e| e.ws.clone()).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Sessions that wrote any of `paths` in a checkout, most recent first.
    pub fn writers(&self, checkout: &Path, wrote: impl Fn(&str) -> bool) -> Vec<String> {
        let mut last: HashMap<String, i64> = HashMap::new();
        for e in lock(&self.list).iter() {
            if e.checkout == checkout && wrote(&e.path) {
                let at = last.entry(e.session.clone()).or_default();
                *at = e.at.max(*at);
            }
        }
        let mut out: Vec<(i64, String)> = last.into_iter().map(|(s, at)| (at, s)).collect();
        out.sort_unstable_by(|a, b| b.cmp(a));
        out.into_iter().map(|(_, s)| s).collect()
    }

    /// (repo, checkout, path) → the sessions that wrote it since `since`,
    /// each with its last time.
    pub fn by_file(
        &self,
        ws: &str,
        since: i64,
    ) -> HashMap<(NodeId, PathBuf, String), HashMap<String, i64>> {
        let mut out: HashMap<(NodeId, PathBuf, String), HashMap<String, i64>> = HashMap::new();
        for e in lock(&self.list).iter() {
            if e.ws == ws && e.at >= since {
                let at = out
                    .entry((e.repo, e.checkout.clone(), e.path.clone()))
                    .or_default()
                    .entry(e.session.clone())
                    .or_default();
                *at = e.at.max(*at);
            }
        }
        out
    }

    /// Every node with an edit in it in the last day.
    pub fn heat(&self, handle: &WsHandle, now: i64) -> HashMap<String, WireHeat> {
        #[derive(Default)]
        struct Node {
            at: i64,
            added: u64,
            removed: u64,
            by: HashMap<String, (i64, Agent)>,
        }
        type Files = HashMap<(NodeId, String), Vec<(i64, String, Agent, u64, u64)>>;
        let mut files: Files = HashMap::new();
        for e in lock(&self.list).iter() {
            if e.ws == handle.id && now - e.at < DAY_MS {
                files.entry((e.repo, e.path.clone())).or_default().push((
                    e.at,
                    e.session.clone(),
                    e.agent,
                    e.added,
                    e.removed,
                ));
            }
        }
        let mut nodes: HashMap<String, Node> = HashMap::new();
        let inner = handle.lock();
        for ((repo, path), edits) in files {
            // A file not on the map (new in a worktree) counts for its folder.
            let lineage = inner.graph().lineage(inner.node_at(repo, &path));
            for id in lineage {
                let n = nodes.entry(id.to_string()).or_default();
                for (at, session, agent, added, removed) in &edits {
                    n.at = n.at.max(*at);
                    n.added += added;
                    n.removed += removed;
                    let last = n.by.entry(session.clone()).or_insert((0, *agent));
                    last.0 = last.0.max(*at);
                }
            }
        }
        drop(inner);
        nodes
            .into_iter()
            .map(|(id, n)| {
                let mut by: Vec<_> = n.by.into_iter().collect();
                by.sort_unstable_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
                let heat = WireHeat {
                    id: id.clone(),
                    at: n.at,
                    added: n.added,
                    removed: n.removed,
                    sessions: u32::try_from(by.len()).unwrap_or(u32::MAX),
                    by: by
                        .into_iter()
                        .take(NAMED)
                        .map(|(session, (at, agent))| WireTouch {
                            session,
                            name: agent.name().into(),
                            at,
                        })
                        .collect(),
                };
                (id, heat)
            })
            .collect()
    }

    /// Tells clients which nodes changed since they were last told.
    pub fn tell(&self, handle: &WsHandle, now: i64) {
        let heat = self.heat(handle, now);
        let mut told = lock(&self.told);
        let before = told.entry(handle.id.clone()).or_default();
        let nodes: Vec<WireHeat> = heat
            .values()
            .filter(|h| before.get(&h.id) != Some(h))
            .cloned()
            .collect();
        *before = heat;
        drop(told);
        if !nodes.is_empty() {
            let _ = self.changed.send(Changed {
                ws: handle.id.clone(),
                nodes: Arc::new(nodes),
            });
        }
    }
}
