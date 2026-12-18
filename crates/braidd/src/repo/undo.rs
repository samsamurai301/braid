//! Undo for the git client: before a write that moves refs or discards
//! changes, Braid notes what it will move; afterwards it records the old
//! and new values. Undo puts them back only if nothing has moved since,
//! so it never overwrites work done in the meantime.
//!
//! Entries are kept per checkout under `~/.braid/undo/`, newest first.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use braid_git::Repo;
use braid_git::run::Live;
use serde::{Deserialize, Serialize};

use crate::state::lock;

/// Entries kept per checkout.
const KEEP: usize = 30;

/// What a write will move, decided before it runs.
#[derive(Debug, Clone)]
pub enum Plan {
    None,
    /// The checked-out branch (or detached HEAD) moves. `soft` puts the
    /// changes back in the index (undoing a commit); otherwise the branch
    /// moves back keeping local changes. `snapshot` saves uncommitted
    /// changes first (a hard reset would lose them).
    Head {
        soft: bool,
        snapshot: bool,
    },
    /// These full refs move, are made or are deleted.
    Refs(Vec<String>),
    /// A branch is renamed.
    Rename {
        from: String,
        to: String,
    },
    /// HEAD switches to another branch or commit; `made` names a branch
    /// the switch creates.
    Checkout {
        made: Option<String>,
    },
    /// Files lose their unstaged changes; their content is saved first.
    Files(Vec<String>),
    /// Stash entries are dropped.
    Stashes(Vec<u32>),
}

/// What [`Plan`] found before the write.
#[derive(Debug, Clone, Default)]
pub struct Before {
    branch: Option<String>,
    sha: Option<String>,
    refs: Vec<(String, Option<String>)>,
    snapshot: Option<String>,
    blobs: Vec<(String, String)>,
    /// Paths the write may create, which didn't exist before it.
    absent: Vec<String>,
    stashes: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Head {
        branch: Option<String>,
        from: String,
        to: String,
        soft: bool,
        snapshot: Option<String>,
    },
    Refs {
        /// (full ref, before, after)
        refs: Vec<(String, Option<String>, Option<String>)>,
    },
    Rename {
        from: String,
        to: String,
    },
    Checkout {
        from_branch: Option<String>,
        from_sha: String,
        to_branch: Option<String>,
        to_sha: String,
        made: Option<String>,
    },
    Files {
        /// (path, blob saved before or None when the write created it,
        /// hash of the content after or None when the write deleted it)
        files: Vec<(String, Option<String>, Option<String>)>,
    },
    Stashes {
        /// (stash commit, message)
        entries: Vec<(String, String)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    /// Unix milliseconds.
    pub time: i64,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize)]
pub struct WireEntry {
    pub id: String,
    pub title: String,
    pub time: i64,
    /// Nothing has moved since, so it can be undone.
    pub available: bool,
}

pub fn before(repo: &Repo, plan: &Plan) -> Before {
    let head = repo.head().unwrap_or_default();
    let mut b = Before {
        branch: head.branch,
        sha: head.sha,
        ..Before::default()
    };
    match plan {
        Plan::Head { snapshot: true, .. } => {
            b.snapshot = repo.stash_create().ok().flatten();
            if let Some(s) = &b.snapshot {
                // Keep it from garbage collection until it's undone.
                let name = format!("refs/braid/undo/{}", &s[..s.len().min(12)]);
                let _ = repo.update_ref(&name, Some(s), None, "braid undo snapshot");
            }
        }
        Plan::Refs(refs) => {
            b.refs = refs
                .iter()
                .map(|r| (r.clone(), repo.ref_object(r).ok().flatten()))
                .collect();
        }
        Plan::Files(paths) => {
            b.blobs = repo.save_blobs(paths).unwrap_or_default();
            b.absent = paths
                .iter()
                .filter(|p| !repo.root().join(p).exists())
                .cloned()
                .collect();
        }
        Plan::Stashes(indexes) => {
            let list = repo.stash_list().unwrap_or_default();
            b.stashes = indexes
                .iter()
                .filter_map(|i| list.iter().find(|s| s.index == *i))
                .map(|s| (s.sha.clone(), s.message.clone()))
                .collect();
        }
        _ => {}
    }
    b
}

/// What the write moved, as an undo action, or None when nothing moved.
pub fn after(repo: &Repo, plan: &Plan, b: Before) -> Option<Action> {
    let head = repo.head().ok()?;
    match plan {
        Plan::None => None,
        Plan::Head { soft, .. } => {
            let (from, to) = (b.sha?, head.sha?);
            (from != to || b.snapshot.is_some()).then_some(Action::Head {
                branch: head.branch,
                from,
                to,
                soft: *soft,
                snapshot: b.snapshot,
            })
        }
        Plan::Refs(_) => {
            let refs: Vec<(String, Option<String>, Option<String>)> = b
                .refs
                .into_iter()
                .map(|(r, old)| {
                    let new = repo.ref_object(&r).ok().flatten();
                    (r, old, new)
                })
                .filter(|(_, old, new)| old != new)
                .collect();
            (!refs.is_empty()).then_some(Action::Refs { refs })
        }
        Plan::Rename { from, to } => Some(Action::Rename {
            from: from.clone(),
            to: to.clone(),
        }),
        Plan::Checkout { made } => {
            let (from_sha, to_sha) = (b.sha?, head.sha?);
            (from_sha != to_sha || b.branch != head.branch).then_some(Action::Checkout {
                from_branch: b.branch,
                from_sha,
                to_branch: head.branch,
                to_sha,
                made: made.clone(),
            })
        }
        Plan::Files(paths) => {
            let mut files = Vec::new();
            for (path, blob) in b.blobs {
                let now = content_hash(repo, &path);
                files.push((path, Some(blob), now));
            }
            // Files the write created: undo removes them again.
            for path in b.absent {
                if let Some(now) = content_hash(repo, &path) {
                    files.push((path, None, Some(now)));
                }
            }
            let _ = paths;
            (!files.is_empty()).then_some(Action::Files { files })
        }
        Plan::Stashes(_) => {
            (!b.stashes.is_empty()).then_some(Action::Stashes { entries: b.stashes })
        }
    }
}

fn content_hash(repo: &Repo, path: &str) -> Option<String> {
    let full = repo.root().join(path);
    if !full.is_file() {
        return None;
    }
    let bytes = std::fs::read(&full).ok()?;
    Some(braid_git::diff::fnv(&String::from_utf8_lossy(&bytes)))
}

/// Whether the action can still be undone: everything it moved is where
/// it left it.
pub fn available(repo: &Repo, action: &Action) -> bool {
    let head = repo.head().unwrap_or_default();
    match action {
        Action::Head { branch, to, .. } => {
            head.branch == *branch && head.sha.as_deref() == Some(to)
        }
        Action::Refs { refs } => refs
            .iter()
            .all(|(r, _, new)| repo.ref_object(r).ok().flatten() == *new),
        Action::Rename { from, to } => {
            repo.local_branch_exists(to).unwrap_or(false)
                && !repo.local_branch_exists(from).unwrap_or(true)
        }
        Action::Checkout {
            to_branch, to_sha, ..
        } => head.branch == *to_branch && head.sha.as_deref() == Some(to_sha),
        Action::Files { files } => files
            .iter()
            .all(|(p, _, after)| content_hash(repo, p) == *after),
        Action::Stashes { .. } => true,
    }
}

/// Puts things back. Refuses when something has moved since.
pub fn undo(repo: &Repo, action: &Action, live: Live<'_>) -> Result<(), String> {
    if !available(repo, action) {
        return Err(
            "Something has changed since, so Braid won't undo this: it would overwrite newer work."
                .into(),
        );
    }
    let fail = |e: braid_git::Error| e.to_string();
    match action {
        Action::Head {
            from,
            soft,
            snapshot,
            ..
        } => {
            if *soft {
                repo.reset(from, braid_git::ops::ResetMode::Soft, live)
                    .map_err(fail)?;
            } else {
                repo.reset_keep(from, live).map_err(fail)?;
            }
            if let Some(s) = snapshot {
                repo.stash_apply_sha(s, live).map_err(fail)?;
                let name = format!("refs/braid/undo/{}", &s[..s.len().min(12)]);
                let _ = repo.update_ref(&name, None, None, "braid undo used");
            }
        }
        Action::Refs { refs } => {
            for (r, old, new) in refs {
                repo.update_ref(r, old.as_deref(), new.as_deref(), "braid undo")
                    .map_err(fail)?;
            }
        }
        Action::Rename { from, to } => {
            repo.branch_rename(to, from, live).map_err(fail)?;
        }
        Action::Checkout {
            from_branch,
            from_sha,
            made,
            ..
        } => {
            match from_branch {
                Some(b) => repo.checkout(b, None, false, live),
                None => repo.checkout(from_sha, None, false, live),
            }
            .map_err(fail)?;
            if let Some(m) = made {
                let _ = repo.branch_delete(std::slice::from_ref(m), false, live);
            }
        }
        Action::Files { files } => {
            for (path, blob, _) in files {
                let full = repo.root().join(path);
                let Some(blob) = blob else {
                    std::fs::remove_file(&full)
                        .map_err(|e| format!("Braid can't remove {path}: {e}"))?;
                    continue;
                };
                let bytes = repo
                    .blob_bytes(blob)
                    .ok()
                    .flatten()
                    .ok_or_else(|| format!("Braid can't find the saved copy of {path}."))?;
                if let Some(dir) = full.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&full, bytes)
                    .map_err(|e| format!("Braid can't write {path}: {e}"))?;
            }
        }
        Action::Stashes { entries } => {
            for (sha, message) in entries.iter().rev() {
                repo.stash_store(sha, message, live).map_err(fail)?;
            }
        }
    }
    Ok(())
}

/// The undo log, per checkout.
pub struct Log {
    dir: PathBuf,
    entries: Mutex<HashMap<PathBuf, Vec<Entry>>>,
}

impl Log {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("undo"),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn file(&self, at: &Path) -> PathBuf {
        let key = braid_git::diff::fnv(&at.display().to_string());
        self.dir.join(format!("{key}.json"))
    }

    fn load(&self, at: &Path) -> Vec<Entry> {
        let mut map = lock(&self.entries);
        map.entry(at.to_path_buf())
            .or_insert_with(|| {
                std::fs::read_to_string(self.file(at))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default()
            })
            .clone()
    }

    fn save(&self, at: &Path, list: Vec<Entry>) {
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(text) = serde_json::to_string(&list) {
            let _ = std::fs::write(self.file(at), text);
        }
        lock(&self.entries).insert(at.to_path_buf(), list);
    }

    pub fn push(&self, at: &Path, title: &str, action: Action) -> String {
        let id = ulid::Ulid::new().to_string();
        let mut list = self.load(at);
        list.insert(
            0,
            Entry {
                id: id.clone(),
                title: title.to_string(),
                time: crate::agents::now_ms(),
                action,
            },
        );
        list.truncate(KEEP);
        self.save(at, list);
        id
    }

    pub fn list(&self, at: &Path) -> Vec<Entry> {
        self.load(at)
    }

    pub fn get(&self, at: &Path, id: &str) -> Option<Entry> {
        self.load(at).into_iter().find(|e| e.id == id)
    }

    pub fn remove(&self, at: &Path, id: &str) {
        let mut list = self.load(at);
        list.retain(|e| e.id != id);
        self.save(at, list);
    }
}
