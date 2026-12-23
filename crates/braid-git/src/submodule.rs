//! What a submodule's move means: the commits between the one it pointed
//! at and the one it points at now, read from the submodule's own repo.

use serde::Serialize;

use crate::diff::DiffFile;
use crate::{Repo, Result};

/// Commits listed each way.
const MAX_COMMITS: usize = 100;
/// The mode git gives a submodule in a tree.
pub(crate) const MODE: &str = "160000";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SubmoduleCommit {
    pub sha: String,
    pub subject: String,
    pub author: String,
    pub time: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SubmoduleMove {
    /// The commits it pointed at and points at; None where it isn't there.
    pub old: Option<String>,
    pub new: Option<String>,
    /// Commits the move brings in, and those it leaves behind, newest
    /// first.
    pub added: Vec<SubmoduleCommit>,
    pub removed: Vec<SubmoduleCommit>,
    /// A list was cut.
    pub more: bool,
    /// This clone hasn't both commits, so the lists can't be made.
    pub missing: bool,
    /// The submodule has changes of its own that aren't committed.
    pub dirty: bool,
}

impl Repo {
    /// The move `f` shows, when it's a submodule.
    pub(crate) fn submodule_move(&self, f: &DiffFile) -> Result<Option<SubmoduleMove>> {
        let is = |m: &Option<String>| m.as_deref() == Some(MODE);
        if !is(&f.old_mode) && !is(&f.new_mode) {
            return Ok(None);
        }
        let mut out = SubmoduleMove::default();
        for l in f.hunks.iter().flat_map(|h| &h.lines) {
            let Some(sha) = l.t.strip_prefix("Subproject commit ") else {
                continue;
            };
            match l.k {
                '-' => out.old = Some(sha.trim_end_matches("-dirty").to_string()),
                '+' => {
                    out.dirty = sha.ends_with("-dirty");
                    out.new = Some(sha.trim_end_matches("-dirty").to_string());
                }
                _ => {}
            }
        }
        let (Some(old), Some(new)) = (&out.old, &out.new) else {
            return Ok(Some(out));
        };
        if old == new {
            return Ok(Some(out));
        }
        let dir = self.root().join(&f.path);
        // Without a checkout git would answer for the repo around it.
        let sub = dir.join(".git").exists().then(|| Repo::open(&dir).ok());
        let between = |sub: &Repo, from: &str, to: &str| -> Result<Option<Vec<SubmoduleCommit>>> {
            let count = format!("--max-count={}", MAX_COMMITS + 1);
            let range = format!("{from}..{to}");
            let args = [
                "-c",
                "log.showSignature=false",
                "log",
                "-z",
                "--format=%H%x1f%an%x1f%at%x1f%s",
                &count,
                &range,
                "--",
            ];
            Ok(sub.run_ok(&args)?.map(|o| parse(&o)))
        };
        if let Some(sub) = sub.flatten()
            && let (Some(added), Some(removed)) =
                (between(&sub, old, new)?, between(&sub, new, old)?)
        {
            out.more = added.len() > MAX_COMMITS || removed.len() > MAX_COMMITS;
            (out.added, out.removed) = (added, removed);
            out.added.truncate(MAX_COMMITS);
            out.removed.truncate(MAX_COMMITS);
        } else {
            out.missing = true;
        }
        Ok(Some(out))
    }
}

fn parse(out: &[u8]) -> Vec<SubmoduleCommit> {
    String::from_utf8_lossy(out)
        .split('\0')
        .filter_map(|r| {
            let mut p = r.splitn(4, '\u{1f}');
            Some(SubmoduleCommit {
                sha: p.next().filter(|s| !s.is_empty())?.to_string(),
                author: p.next()?.to_string(),
                time: p.next()?.parse().ok()?,
                subject: p.next()?.to_string(),
            })
        })
        .collect()
}
