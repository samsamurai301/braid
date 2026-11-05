use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use braid_git::{Commit, Head, Repo};
use braid_ws::Manifest;

use crate::graph::Graph;
use crate::index::{self, MOVE_WINDOW, PrevState, RecentDelete};
use crate::model::{Delta, Node, NodeId, NodeKind};
use crate::sig::Sig;
use crate::store::Store;
use crate::{Error, Result};

/// One indexed workspace: its graph, kept in step with git and the disk.
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    manifest_path: PathBuf,
    graph: Graph,
    store: Store,
    repos: Vec<RepoState>,
    stats: HashMap<NodeId, (u64, i64)>,
    sigs: HashMap<NodeId, Sig>,
    recent: Vec<RecentDelete>,
    last_scan: ScanStats,
}

struct RepoState {
    id: NodeId,
    name: String,
    path: String,
    abs: PathBuf,
    git: Option<Repo>,
    head: Head,
    error: Option<String>,
}

/// A repo as the status view shows it.
#[derive(Clone, Debug)]
pub struct RepoInfo {
    pub id: NodeId,
    pub name: String,
    pub path: String,
    pub root: PathBuf,
    pub branch: Option<String>,
    pub sha: Option<String>,
    /// Why the repo couldn't be read, if it couldn't.
    pub error: Option<String>,
}

/// How much the last scan read from disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub read: usize,
    pub reused: usize,
}

impl Workspace {
    /// Loads `graph.db` for the workspace in `manifest_path` and brings it
    /// up to date. Files whose size and mtime are unchanged aren't read.
    pub fn open(manifest_path: &Path, home: &Path) -> Result<Workspace> {
        let manifest = Manifest::load(manifest_path)?;
        let root = manifest_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let db = home
            .join("workspaces")
            .join(&manifest.workspace.id)
            .join("graph.db");
        let store = Store::open(&db)?;
        let stored = store.load()?;
        let mut ws = Workspace {
            id: manifest.workspace.id.clone(),
            name: manifest.workspace.name.clone(),
            root,
            manifest_path: manifest_path.to_path_buf(),
            graph: Graph::build(stored.nodes, HashMap::new()),
            store,
            repos: Vec::new(),
            stats: stored.stats,
            sigs: HashMap::new(),
            recent: Vec::new(),
            last_scan: ScanStats::default(),
        };
        ws.rebuild(&manifest, &stored.heads)?;
        Ok(ws)
    }

    pub fn graph(&self) -> &Graph {
        &self.graph
    }

    pub fn last_scan(&self) -> ScanStats {
        self.last_scan
    }

    pub fn manifest_path(&self) -> &Path {
        &self.manifest_path
    }

    pub fn repos(&self) -> Vec<RepoInfo> {
        self.repos
            .iter()
            .map(|r| RepoInfo {
                id: r.id,
                name: r.name.clone(),
                path: r.path.clone(),
                root: r.abs.clone(),
                branch: r.head.branch.clone(),
                sha: r.head.sha.clone(),
                error: r.error.clone(),
            })
            .collect()
    }

    /// The repo holding an absolute path, and the path inside it.
    pub fn repo_containing(&self, path: &Path) -> Option<(NodeId, String)> {
        self.repos
            .iter()
            .filter(|r| r.git.is_some())
            .filter_map(|r| {
                let root = r.git.as_ref().map(Repo::root).unwrap_or(&r.abs);
                path.strip_prefix(root).ok().map(|rel| (r, rel))
            })
            .max_by_key(|(r, _)| r.abs.as_os_str().len())
            .map(|(r, rel)| {
                let rel = rel
                    .components()
                    .filter_map(|c| c.as_os_str().to_str())
                    .collect::<Vec<_>>()
                    .join("/");
                (r.id, rel)
            })
    }

    /// Re-reads `braid.toml` and every repo.
    pub fn refresh_all(&mut self) -> Result<Delta> {
        let manifest = Manifest::load(&self.manifest_path)?;
        self.name = manifest.workspace.name.clone();
        let heads: HashMap<NodeId, String> = self
            .repos
            .iter()
            .filter_map(|r| r.head.sha.clone().map(|s| (r.id, s)))
            .collect();
        self.rebuild(&manifest, &heads)
    }

    /// Re-scans one repo after something in it changed.
    pub fn refresh_repo(&mut self, repo: NodeId) -> Result<Delta> {
        let Some(pos) = self.repos.iter().position(|r| r.id == repo) else {
            return Ok(Delta::default());
        };
        let now = Instant::now();
        self.prune_recent(now);
        let Some(git) = self.repos[pos].git.clone() else {
            return Ok(Delta::default());
        };
        let prev_head = self.repos[pos].head.sha.clone();
        let scan = index::scan_repo(
            repo,
            &git,
            &PrevState {
                graph: &self.graph,
                stats: &self.stats,
                sigs: &self.sigs,
                head: prev_head.as_deref(),
                recent: &self.recent,
            },
            now,
        )?;
        self.last_scan = ScanStats {
            read: scan.read,
            reused: scan.reused,
        };

        let (old_nodes, old_deps) = self.graph.clone().into_nodes();
        let mut nodes: Vec<Node> = Vec::with_capacity(old_nodes.len());
        for (_, mut n) in old_nodes {
            if n.repo == Some(repo) && n.kind != NodeKind::Repo {
                continue;
            }
            if n.id == repo {
                n.package = scan.package.clone();
            }
            nodes.push(n);
        }
        let mut deps: HashMap<NodeId, Vec<String>> = old_deps
            .into_iter()
            .filter(|(id, _)| {
                *id != repo && self.graph.node(*id).is_none_or(|n| n.repo != Some(repo))
            })
            .collect();
        deps.extend(scan.deps);
        nodes.extend(scan.nodes);
        self.repos[pos].head = scan.head.clone();
        self.recent.retain(|r| !scan.claimed_recent.contains(&r.id));
        self.recent.extend(scan.deleted);
        self.stats.extend(scan.stats);
        self.sigs.extend(scan.sigs);
        self.commit(Graph::build(nodes, deps), &[(repo, scan.head.sha)])
    }

    /// The newest commits touching a node.
    pub fn log(&self, id: NodeId, limit: usize) -> Result<Vec<Commit>> {
        let Some(node) = self.graph.node(id) else {
            return Ok(Vec::new());
        };
        let Some(repo) = node
            .repo
            .and_then(|r| self.repos.iter().find(|s| s.id == r))
        else {
            return Ok(Vec::new());
        };
        let Some(git) = &repo.git else {
            return Ok(Vec::new());
        };
        let path = if node.kind == NodeKind::Repo {
            "."
        } else {
            node.path.as_str()
        };
        Ok(git.log_path(path, limit)?)
    }

    fn rebuild(&mut self, manifest: &Manifest, heads: &HashMap<NodeId, String>) -> Result<Delta> {
        let now = Instant::now();
        self.prune_recent(now);
        let prev = &self.graph;
        let ws_id = prev.root().unwrap_or_else(NodeId::random);
        let mut group_ids: HashMap<&str, NodeId> = HashMap::new();
        let mut repo_ids: HashMap<&str, NodeId> = HashMap::new();
        for n in prev.nodes() {
            match n.kind {
                NodeKind::Group => {
                    group_ids.insert(n.name.as_str(), n.id);
                }
                NodeKind::Repo => {
                    repo_ids.insert(n.path.as_str(), n.id);
                }
                _ => {}
            }
        }

        let mut nodes = vec![container(
            ws_id,
            NodeKind::Workspace,
            None,
            None,
            &manifest.workspace.name,
            "",
        )];
        let mut deps = HashMap::new();
        let mut repos = Vec::new();
        let mut stats = HashMap::new();
        let mut sigs = HashMap::new();
        let mut deleted = Vec::new();
        let mut claimed = std::collections::HashSet::new();
        let mut scan_stats = ScanStats::default();
        let mut head_updates = Vec::new();

        for group in &manifest.groups {
            let gid = group_ids
                .get(group.name.as_str())
                .copied()
                .unwrap_or_else(NodeId::random);
            nodes.push(container(
                gid,
                NodeKind::Group,
                Some(ws_id),
                None,
                &group.name,
                "",
            ));
            for entry in &group.repos {
                let rid = repo_ids
                    .get(entry.path.as_str())
                    .copied()
                    .unwrap_or_else(NodeId::random);
                let abs = if entry.path == "." {
                    self.root.clone()
                } else {
                    self.root.join(&entry.path)
                };
                let mut repo_node = container(
                    rid,
                    NodeKind::Repo,
                    Some(gid),
                    Some(rid),
                    &entry.name,
                    &entry.path,
                );
                let mut state = RepoState {
                    id: rid,
                    name: entry.name.clone(),
                    path: entry.path.clone(),
                    abs: abs.clone(),
                    git: None,
                    head: Head::default(),
                    error: None,
                };
                let scanned = Repo::open(&abs).map_err(Error::from).and_then(|git| {
                    let scan = index::scan_repo(
                        rid,
                        &git,
                        &PrevState {
                            graph: prev,
                            stats: &self.stats,
                            sigs: &self.sigs,
                            head: heads.get(&rid).map(String::as_str),
                            recent: &self.recent,
                        },
                        now,
                    )?;
                    Ok((git, scan))
                });
                match scanned {
                    Ok((git, scan)) => {
                        scan_stats.read += scan.read;
                        scan_stats.reused += scan.reused;
                        repo_node.package = scan.package;
                        nodes.extend(scan.nodes);
                        deps.extend(scan.deps);
                        stats.extend(scan.stats);
                        sigs.extend(scan.sigs);
                        deleted.extend(scan.deleted);
                        claimed.extend(scan.claimed_recent);
                        head_updates.push((rid, scan.head.sha.clone()));
                        state.git = Some(git);
                        state.head = scan.head;
                    }
                    Err(e) => {
                        state.error = Some(e.to_string());
                        head_updates.push((rid, None));
                    }
                }
                nodes.push(repo_node);
                repos.push(state);
            }
        }

        self.repos = repos;
        self.last_scan = scan_stats;
        self.stats = stats;
        self.sigs = sigs;
        self.recent.retain(|r| !claimed.contains(&r.id));
        self.recent.extend(deleted);
        self.commit(Graph::build(nodes, deps), &head_updates)
    }

    /// Swaps in the new graph and writes the difference to the store.
    fn commit(&mut self, graph: Graph, heads: &[(NodeId, Option<String>)]) -> Result<Delta> {
        let delta = Graph::diff(&self.graph, &graph);
        for id in &delta.removes {
            self.stats.remove(id);
            self.sigs.remove(id);
        }
        self.store.apply(&delta, &self.stats, heads)?;
        self.graph = graph;
        Ok(delta)
    }

    fn prune_recent(&mut self, now: Instant) {
        self.recent
            .retain(|r| now.saturating_duration_since(r.at) <= MOVE_WINDOW);
    }
}

fn container(
    id: NodeId,
    kind: NodeKind,
    parent: Option<NodeId>,
    repo: Option<NodeId>,
    name: &str,
    path: &str,
) -> Node {
    Node {
        id,
        kind,
        parent,
        repo,
        name: name.to_string(),
        path: path.to_string(),
        lines: 0,
        files: 0,
        changes: 0,
        binary: false,
        package: None,
    }
}
