//! Scans one repo into nodes, keeping IDs across renames and moves
//! (ADR-004).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

use braid_git::Repo;

use crate::graph::Graph;
use crate::model::{Node, NodeId, NodeKind};
use crate::sig::Sig;
use crate::{CHANGES_WINDOW, Result};

/// Files bigger than this aren't read; their line count is estimated.
const MAX_READ: u64 = 16 * 1024 * 1024;
/// Files bigger than this get no move signature.
const MAX_SIG: u64 = 2 * 1024 * 1024;
/// A delete and a create this close together can be a move.
pub(crate) const MOVE_WINDOW: Duration = Duration::from_secs(5);
const MOVE_SIMILARITY: f64 = 0.6;
/// Upper bound on signature comparisons per scan.
const MAX_MOVE_PAIRS: usize = 250_000;
/// Upper bound on old files read from git to compare against.
const MAX_OLD_READS: usize = 200;

/// A file that disappeared recently and may still reappear elsewhere.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecentDelete {
    pub id: NodeId,
    pub repo: NodeId,
    pub sig: Sig,
    pub at: Instant,
}

/// What the previous scan left behind.
pub(crate) struct PrevState<'a> {
    pub graph: &'a Graph,
    pub stats: &'a HashMap<NodeId, (u64, i64)>,
    pub sigs: &'a HashMap<NodeId, Sig>,
    pub head: Option<&'a str>,
    pub recent: &'a [RecentDelete],
}

pub(crate) struct RepoScan {
    /// Packages, folders and files; not the repo node itself.
    pub nodes: Vec<Node>,
    /// The root `package.json` name, if any.
    pub package: Option<String>,
    pub deps: HashMap<NodeId, Vec<String>>,
    pub stats: HashMap<NodeId, (u64, i64)>,
    pub sigs: HashMap<NodeId, Sig>,
    pub head: braid_git::Head,
    pub deleted: Vec<RecentDelete>,
    pub claimed_recent: HashSet<NodeId>,
    pub read: usize,
    pub reused: usize,
}

struct Scanned {
    path: String,
    tracked: bool,
    lines: u64,
    binary: bool,
    size: u64,
    mtime: i64,
    sig: Option<Sig>,
}

pub(crate) fn scan_repo(
    repo_id: NodeId,
    git: &Repo,
    prev: &PrevState<'_>,
    now: Instant,
) -> Result<RepoScan> {
    let head = git.head()?;
    let files = git.list_files()?;
    let changes = git.changes_since(CHANGES_WINDOW)?;
    let root = git.root();

    let mut prev_files: HashMap<&str, NodeId> = HashMap::new();
    let mut prev_dirs: HashMap<&str, NodeId> = HashMap::new();
    for n in prev.graph.nodes() {
        if n.repo != Some(repo_id) {
            continue;
        }
        match n.kind {
            NodeKind::File => {
                prev_files.insert(n.path.as_str(), n.id);
            }
            NodeKind::Folder | NodeKind::Package => {
                prev_dirs.insert(n.path.as_str(), n.id);
            }
            _ => {}
        }
    }

    // Read what changed; reuse what didn't.
    let (mut read, mut reused) = (0, 0);
    let mut scanned = Vec::with_capacity(files.len());
    for entry in files {
        let abs = root.join(&entry.path);
        let Ok(meta) = std::fs::symlink_metadata(&abs) else {
            continue; // tracked but deleted from the working tree
        };
        if !meta.is_file() {
            continue; // symlinks, submodules
        }
        let size = meta.len();
        let mtime = mtime_ns(&meta);
        let unchanged = prev_files
            .get(entry.path.as_str())
            .filter(|id| prev.stats.get(id) == Some(&(size, mtime)))
            .and_then(|id| prev.graph.node(*id));
        if let Some(old) = unchanged {
            reused += 1;
            scanned.push(Scanned {
                sig: prev.sigs.get(&old.id).copied(),
                lines: old.lines,
                binary: old.binary,
                path: entry.path,
                tracked: entry.tracked,
                size,
                mtime,
            });
            continue;
        }
        read += 1;
        let (lines, binary, sig) = read_file(&abs, size);
        scanned.push(Scanned {
            path: entry.path,
            tracked: entry.tracked,
            lines,
            binary,
            size,
            mtime,
            sig,
        });
    }

    // File IDs: git renames, then same path, then content similarity.
    let mut ids: Vec<Option<NodeId>> = vec![None; scanned.len()];
    let mut used: HashSet<NodeId> = HashSet::new();
    let index_of: HashMap<&str, usize> = scanned
        .iter()
        .enumerate()
        .map(|(i, s)| (s.path.as_str(), i))
        .collect();

    if let (Some(old), Some(new)) = (prev.head, head.sha.as_deref())
        && old != new
        // The old HEAD may be gone after a rebase and gc; fall through.
        && let Ok(renames) = git.renames(old, new)
    {
        for r in renames {
            if let (Some(&id), Some(&i)) =
                (prev_files.get(r.from.as_str()), index_of.get(r.to.as_str()))
                && ids[i].is_none()
                && used.insert(id)
            {
                ids[i] = Some(id);
            }
        }
    }
    for (i, s) in scanned.iter().enumerate() {
        if ids[i].is_none()
            && let Some(&id) = prev_files.get(s.path.as_str())
            && used.insert(id)
        {
            ids[i] = Some(id);
        }
    }

    let deleted: Vec<(NodeId, &str)> = prev_files
        .iter()
        .filter(|(_, id)| !used.contains(id))
        .map(|(p, id)| (*id, *p))
        .collect();
    let created: Vec<usize> = (0..scanned.len())
        .filter(|&i| ids[i].is_none() && scanned[i].sig.is_some())
        .collect();
    let mut old_sigs: HashMap<NodeId, Sig> = HashMap::new();
    let mut claimed_recent = HashSet::new();
    if !created.is_empty() {
        let mut olds: Vec<(NodeId, Sig, bool)> = Vec::new();
        let mut reads = 0;
        for (id, path) in &deleted {
            let sig = match prev.sigs.get(id) {
                Some(s) => Some(*s),
                None if reads < MAX_OLD_READS => {
                    reads += 1;
                    prev.head
                        .and_then(|h| git.show_file(h, path).ok().flatten())
                        .and_then(|c| Sig::of(&c))
                }
                None => None,
            };
            if let Some(sig) = sig {
                old_sigs.insert(*id, sig);
                olds.push((*id, sig, false));
            }
        }
        for r in prev.recent {
            if r.repo == repo_id
                && now.saturating_duration_since(r.at) <= MOVE_WINDOW
                && !used.contains(&r.id)
            {
                olds.push((r.id, r.sig, true));
            }
        }
        if olds.len().saturating_mul(created.len()) <= MAX_MOVE_PAIRS {
            let mut pairs = Vec::new();
            for (oi, (_, old_sig, _)) in olds.iter().enumerate() {
                for &ci in &created {
                    if let Some(new_sig) = &scanned[ci].sig {
                        let s = old_sig.similarity(new_sig);
                        if s >= MOVE_SIMILARITY {
                            pairs.push((s, oi, ci));
                        }
                    }
                }
            }
            pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, oi, ci) in pairs {
                let (id, _, recent) = olds[oi];
                if ids[ci].is_none() && !used.contains(&id) {
                    used.insert(id);
                    ids[ci] = Some(id);
                    if recent {
                        claimed_recent.insert(id);
                    }
                }
            }
        }
    }
    let ids: Vec<NodeId> = ids
        .into_iter()
        .map(|id| id.unwrap_or_else(NodeId::random))
        .collect();

    let mut recent_out = Vec::new();
    for (id, _) in &deleted {
        if used.contains(id) {
            continue;
        }
        if let Some(sig) = prev.sigs.get(id).or_else(|| old_sigs.get(id)) {
            recent_out.push(RecentDelete {
                id: *id,
                repo: repo_id,
                sig: *sig,
                at: now,
            });
        }
    }

    // Folders, deepest first, so a renamed folder keeps its ID when most of
    // what it holds used to sit in one folder that is now gone.
    let mut dir_files: HashMap<String, Vec<usize>> = HashMap::new();
    let mut dir_kids: HashMap<String, Vec<String>> = HashMap::new();
    let mut dirs: HashSet<String> = HashSet::new();
    for (i, s) in scanned.iter().enumerate() {
        let parent = parent_dir(&s.path);
        dir_files.entry(parent.to_string()).or_default().push(i);
        let mut d = parent;
        while !d.is_empty() && dirs.insert(d.to_string()) {
            let up = parent_dir(d);
            dir_kids
                .entry(up.to_string())
                .or_default()
                .push(d.to_string());
            d = up;
        }
    }
    let mut dir_list: Vec<String> = dirs.iter().cloned().collect();
    dir_list.sort_by(|a, b| depth(b).cmp(&depth(a)).then_with(|| a.cmp(b)));

    let mut dir_ids: HashMap<String, NodeId> = HashMap::new();
    let mut used_dirs: HashSet<NodeId> = HashSet::new();
    for d in &dir_list {
        if let Some(&id) = prev_dirs.get(d.as_str()) {
            dir_ids.insert(d.clone(), id);
            used_dirs.insert(id);
        }
    }
    for d in &dir_list {
        if dir_ids.contains_key(d) {
            continue;
        }
        let mut votes: HashMap<NodeId, usize> = HashMap::new();
        let mut total = 0;
        for &i in dir_files.get(d).map(Vec::as_slice).unwrap_or(&[]) {
            total += 1;
            if let Some(old_parent) = prev.graph.node(ids[i]).and_then(|n| n.parent) {
                *votes.entry(old_parent).or_default() += 1;
            }
        }
        for kid in dir_kids.get(d).map(Vec::as_slice).unwrap_or(&[]) {
            total += 1;
            if let Some(old_parent) = dir_ids
                .get(kid)
                .and_then(|id| prev.graph.node(*id))
                .and_then(|n| n.parent)
            {
                *votes.entry(old_parent).or_default() += 1;
            }
        }
        let winner = votes
            .into_iter()
            .filter(|(old, n)| {
                n * 2 > total
                    && !used_dirs.contains(old)
                    && prev.graph.node(*old).is_some_and(|o| {
                        o.repo == Some(repo_id)
                            && matches!(o.kind, NodeKind::Folder | NodeKind::Package)
                            && !dirs.contains(&o.path)
                    })
            })
            .max_by_key(|(_, n)| *n)
            .map(|(old, _)| old);
        let id = winner.unwrap_or_else(NodeId::random);
        used_dirs.insert(id);
        dir_ids.insert(d.clone(), id);
    }

    // Packages: folders (or the root) holding a package.json.
    let mut packages: HashMap<String, (Option<String>, Vec<String>)> = HashMap::new();
    for s in &scanned {
        if s.path == "package.json" || s.path.ends_with("/package.json") {
            let dir = parent_dir(&s.path).to_string();
            packages.insert(dir, read_package(&root.join(&s.path)));
        }
    }

    let mut out = RepoScan {
        nodes: Vec::with_capacity(scanned.len() + dir_list.len()),
        package: None,
        deps: HashMap::new(),
        stats: HashMap::new(),
        sigs: HashMap::new(),
        head,
        deleted: recent_out,
        claimed_recent,
        read,
        reused,
    };
    if let Some((name, deps)) = packages.remove("") {
        out.package = name;
        out.deps.insert(repo_id, deps);
    }
    let parent_of = |path: &str| -> NodeId {
        let p = parent_dir(path);
        if p.is_empty() {
            repo_id
        } else {
            dir_ids.get(p).copied().unwrap_or(repo_id)
        }
    };
    for d in &dir_list {
        let id = dir_ids[d];
        let pkg = packages.remove(d.as_str());
        let kind = if pkg.is_some() {
            NodeKind::Package
        } else {
            NodeKind::Folder
        };
        let (package, deps) = pkg.unwrap_or_default();
        if !deps.is_empty() {
            out.deps.insert(id, deps);
        }
        out.nodes.push(Node {
            id,
            kind,
            parent: Some(parent_of(d)),
            repo: Some(repo_id),
            name: base_name(d).to_string(),
            path: d.clone(),
            lines: 0,
            files: 0,
            changes: 0,
            binary: false,
            package,
        });
    }
    for (s, id) in scanned.into_iter().zip(ids) {
        let changed = match changes.get(&s.path) {
            Some(c) => c.lines(),
            None if !s.tracked => s.lines,
            None => 0,
        };
        out.stats.insert(id, (s.size, s.mtime));
        if let Some(sig) = s.sig {
            out.sigs.insert(id, sig);
        }
        out.nodes.push(Node {
            id,
            kind: NodeKind::File,
            parent: Some(parent_of(&s.path)),
            repo: Some(repo_id),
            name: base_name(&s.path).to_string(),
            path: s.path,
            lines: s.lines,
            files: 1,
            changes: changed,
            binary: s.binary,
            package: None,
        });
    }
    Ok(out)
}

fn read_file(path: &Path, size: u64) -> (u64, bool, Option<Sig>) {
    if size > MAX_READ {
        return (size / 40, false, None);
    }
    let Ok(bytes) = std::fs::read(path) else {
        return (0, false, None);
    };
    let head = &bytes[..bytes.len().min(8000)];
    if head.contains(&0) {
        return (0, true, None);
    }
    let sig = if size <= MAX_SIG {
        Sig::of(&bytes)
    } else {
        None
    };
    (count_lines(&bytes), false, sig)
}

pub(crate) fn count_lines(bytes: &[u8]) -> u64 {
    let newlines = bytes.iter().filter(|b| **b == b'\n').count() as u64;
    match bytes.last() {
        None => 0,
        Some(b'\n') => newlines,
        Some(_) => newlines + 1,
    }
}

fn read_package(path: &Path) -> (Option<String>, Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return (None, Vec::new());
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return (None, Vec::new());
    };
    let name = json
        .get("name")
        .and_then(|n| n.as_str())
        .map(str::to_string);
    let mut deps: Vec<String> = [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ]
    .iter()
    .filter_map(|k| json.get(*k).and_then(|v| v.as_object()))
    .flat_map(|o| o.keys().cloned())
    .collect();
    deps.sort();
    deps.dedup();
    (name, deps)
}

fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_nanos()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn parent_dir(path: &str) -> &str {
    path.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

fn base_name(path: &str) -> &str {
    path.rsplit_once('/').map(|(_, n)| n).unwrap_or(path)
}

fn depth(path: &str) -> usize {
    path.matches('/').count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_lines_with_and_without_a_final_newline() {
        assert_eq!(count_lines(b""), 0);
        assert_eq!(count_lines(b"a"), 1);
        assert_eq!(count_lines(b"a\n"), 1);
        assert_eq!(count_lines(b"a\nb"), 2);
        assert_eq!(count_lines(b"\n\n"), 2);
    }

    #[test]
    fn path_helpers() {
        assert_eq!(parent_dir("a/b/c.ts"), "a/b");
        assert_eq!(parent_dir("c.ts"), "");
        assert_eq!(base_name("a/b/c.ts"), "c.ts");
        assert_eq!(depth("a/b/c"), 2);
    }
}
