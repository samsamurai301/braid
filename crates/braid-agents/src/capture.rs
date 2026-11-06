//! From a hook event's edits to ledger entries: which worktree each file is
//! in, its path there, and (when the payload had no "before") what the file
//! held at HEAD.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use braid_git::Repo;
use braid_prov::{AgentId, Capture, Ledger, SessionInfo};

use crate::{EditBase, HookEvent};

/// A worktree, found from a path inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    /// Top level, canonical.
    pub root: PathBuf,
    /// The git directory every worktree of the repo shares, canonical.
    pub common_dir: PathBuf,
}

/// Remembers which folders belong to which worktree, so each event doesn't
/// cost a git call.
#[derive(Default)]
pub struct Resolver {
    cache: HashMap<PathBuf, Option<Worktree>>,
}

impl Resolver {
    /// The worktree holding `path` (a file or folder, existing or not).
    pub fn worktree(&mut self, path: &Path) -> Option<Worktree> {
        let mut dir = path.to_path_buf();
        while !dir.is_dir() {
            dir = dir.parent()?.to_path_buf();
        }
        if let Some(hit) = self.cache.get(&dir) {
            return hit.clone();
        }
        let found = Repo::open(&dir).ok().and_then(|r| {
            let root = r.root().canonicalize().unwrap_or_else(|_| r.root().into());
            let common_dir = r.common_dir().ok()?;
            Some(Worktree { root, common_dir })
        });
        if self.cache.len() > 4096 {
            self.cache.clear();
        }
        self.cache.insert(dir, found.clone());
        found
    }

    /// `path` relative to its worktree, with `/`.
    pub fn locate(&mut self, path: &Path) -> Option<(Worktree, String)> {
        let wt = self.worktree(path)?;
        let full = canonical_file(path);
        let rel = full.strip_prefix(&wt.root).ok()?;
        let rel = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str())
            .collect::<Vec<_>>()
            .join("/");
        (!rel.is_empty()).then_some((wt, rel))
    }
}

/// The path with its folder canonicalised (the file itself may be gone).
pub fn canonical_file(path: &Path) -> PathBuf {
    if let Ok(p) = path.canonicalize() {
        return p;
    }
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => canonical_file(dir).join(name),
        _ => path.to_path_buf(),
    }
}

/// What was written where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub worktree: Worktree,
    pub path: String,
    pub lines: usize,
}

/// Records an event's edits in the ledger.
pub fn record(
    ledger: &Ledger,
    resolver: &mut Resolver,
    e: &HookEvent,
    model: Option<&str>,
    braid_session: Option<&str>,
) -> braid_prov::Result<Vec<Recorded>> {
    let session = SessionInfo {
        key: braid_prov::session_key(e.agent.tool(), &e.session_id),
        agent: AgentId::new(
            e.agent.tool(),
            &e.session_id,
            model.or(e.model.as_deref()).unwrap_or("unknown"),
        ),
        braid_session: braid_session.map(str::to_string),
    };
    let mut out = Vec::new();
    for edit in &e.edits {
        let Some((wt, rel)) = resolver.locate(&edit.path) else {
            continue;
        };
        let (inserted, removed) = match edit.base {
            EditBase::Exact => (edit.inserted.clone(), edit.removed.clone()),
            EditBase::AgainstHead => {
                let before = Repo::open(&wt.root)
                    .ok()
                    .and_then(|r| r.show_file("HEAD", &rel).ok().flatten())
                    .map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_default();
                braid_prov::inserted_lines(&before, &edit.inserted.join("\n"))
            }
        };
        if inserted.is_empty() && removed.is_empty() {
            continue;
        }
        let lines = ledger.record(&Capture {
            session: session.clone(),
            worktree: wt.root.clone(),
            path: rel.clone(),
            inserted,
            removed,
        })?;
        out.push(Recorded {
            worktree: wt,
            path: rel,
            lines,
        });
    }
    Ok(out)
}
