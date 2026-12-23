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

/// A submodule that has to be pushed first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NotPushed {
    pub path: String,
    /// Commits of its own that are on no remote of it.
    pub commits: u32,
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

    /// The submodules whose commits `branches` would bring to `remote`
    /// without those being on the submodule's own remote, as far as this
    /// clone knows: who pulls them can't check them out. A submodule that
    /// isn't checked out here says nothing.
    pub fn submodules_not_pushed(
        &self,
        remote: &str,
        branches: &[String],
    ) -> Result<Vec<NotPushed>> {
        self.check_remote(remote)?;
        let mut tips = Vec::new();
        for b in branches {
            tips.push(self.commit_sha(&format!("refs/heads/{b}"))?);
        }
        let subs = self.submodules()?;
        if subs.is_empty() || tips.is_empty() {
            return Ok(Vec::new());
        }
        let there = format!("--remotes={remote}");
        let mut args = vec![
            "-c",
            "log.showSignature=false",
            "log",
            "--format=",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-m",
            "-z",
        ];
        args.extend(tips.iter().map(String::as_str));
        args.extend(["--not", &there, "--"]);
        args.extend(subs.iter().map(|s| s.path.as_str()));
        let raw = self.run(&args)?;
        let raw = String::from_utf8_lossy(&raw);
        // `:<mode> <mode> <sha> <sha> <status>`, then the path.
        let mut fields = raw.split('\0').map(|f| f.trim_start_matches('\n'));
        let mut points: Vec<(&str, Vec<&str>)> = Vec::new();
        while let Some(f) = fields.next() {
            let Some(f) = f.strip_prefix(':') else {
                continue;
            };
            let f: Vec<&str> = f.split(' ').collect();
            let Some(path) = fields.next() else {
                break;
            };
            let [_, MODE, _, sha, _] = f[..] else {
                continue;
            };
            match points.iter_mut().find(|(p, _)| *p == path) {
                Some((_, all)) => all.push(sha),
                None => points.push((path, vec![sha])),
            }
        }
        let mut out = Vec::new();
        for (path, shas) in points {
            let dir = self.root().join(path);
            // Without a checkout git would answer for the repo around it.
            if !dir.join(".git").exists() {
                continue;
            }
            let sub = Repo::open(&dir)?;
            let mut count = vec!["rev-list", "--count"];
            count.extend(shas.iter().filter(|s| sub.commit_sha(s).is_ok()));
            if count.len() == 2 {
                continue;
            }
            count.extend(["--not", "--remotes"]);
            let n = String::from_utf8_lossy(&sub.run(&count)?).trim().parse();
            if let Ok(commits @ 1..) = n {
                out.push(NotPushed {
                    path: path.to_string(),
                    commits,
                });
            }
        }
        Ok(out)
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
