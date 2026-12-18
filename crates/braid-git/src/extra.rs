//! The rest of G6: statistics, line history, stale branches, conflict
//! prediction with `git merge-tree`, stash rename and external tools.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::log::{LogCommit, parse_log_records};
use crate::ops::Outcome;
use crate::run::{Exec, Live};
use crate::{Error, Repo, Result, split_z};

const US: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AuthorCount {
    pub name: String,
    pub email: String,
    pub commits: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MonthCount {
    /// `YYYY-MM`.
    pub month: String,
    pub commits: u64,
    pub ai: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stats {
    pub commits: u64,
    pub ai_commits: u64,
    pub first: Option<i64>,
    pub last: Option<i64>,
    pub authors: Vec<AuthorCount>,
    /// Monday first, in the author's own time zone.
    pub weekdays: Vec<u64>,
    pub hours: Vec<u64>,
    pub months: Vec<MonthCount>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stale {
    pub into: String,
    /// Merged into `into`: safe to delete.
    pub merged: Vec<String>,
    /// Their upstream is gone, merged or not.
    pub gone: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prediction {
    /// This git can predict (`merge-tree --write-tree`, git 2.38 or later).
    pub supported: bool,
    pub clean: bool,
    pub conflicts: Vec<String>,
}

impl Repo {
    /// Commits on HEAD's history (no merges), in the last `days` or all;
    /// `is_ai` says which have agent-written lines.
    pub fn stats(&self, days: Option<u32>, is_ai: impl Fn(&str) -> bool) -> Result<Stats> {
        let mut s = Stats {
            commits: 0,
            ai_commits: 0,
            first: None,
            last: None,
            authors: Vec::new(),
            weekdays: vec![0; 7],
            hours: vec![0; 24],
            months: Vec::new(),
        };
        if self.head()?.sha.is_none() {
            return Ok(s);
        }
        let since = days.map(|d| format!("--since={d}.days.ago"));
        let mut args = vec![
            "log",
            "--no-merges",
            "-z",
            "--date=format:%u %H %Y-%m",
            "--format=%H%x1f%an%x1f%ae%x1f%at%x1f%ad",
        ];
        if let Some(since) = &since {
            args.push(since);
        }
        args.extend(["HEAD", "--"]);
        let out = self.run(&args)?;
        let mut authors: HashMap<String, AuthorCount> = HashMap::new();
        let mut months: BTreeMap<String, (u64, u64)> = BTreeMap::new();
        for rec in split_z(&out) {
            let f: Vec<&str> = rec.trim_start_matches('\n').split(US).collect();
            let [sha, name, email, at, date] = f[..] else {
                continue;
            };
            let at: i64 = at.parse().unwrap_or(0);
            let ai = is_ai(sha);
            s.commits += 1;
            s.ai_commits += u64::from(ai);
            s.first = Some(s.first.map_or(at, |f| f.min(at)));
            s.last = Some(s.last.map_or(at, |l| l.max(at)));
            let entry = authors
                .entry(email.to_lowercase())
                .or_insert_with(|| AuthorCount {
                    name: name.to_string(),
                    email: email.to_string(),
                    commits: 0,
                });
            entry.commits += 1;
            let mut d = date.split(' ');
            if let (Some(wd), Some(h), Some(m)) = (d.next(), d.next(), d.next()) {
                if let Ok(wd) = wd.parse::<usize>()
                    && (1..=7).contains(&wd)
                {
                    s.weekdays[wd - 1] += 1;
                }
                if let Ok(h) = h.parse::<usize>()
                    && h < 24
                {
                    s.hours[h] += 1;
                }
                let slot = months.entry(m.to_string()).or_default();
                slot.0 += 1;
                slot.1 += u64::from(ai);
            }
        }
        let mut authors: Vec<AuthorCount> = authors.into_values().collect();
        authors.sort_by(|a, b| b.commits.cmp(&a.commits).then(a.name.cmp(&b.name)));
        s.authors = authors;
        s.months = months
            .into_iter()
            .map(|(month, (commits, ai))| MonthCount { month, commits, ai })
            .collect();
        Ok(s)
    }

    /// The commits that changed lines `start` to `end` of `path`, newest
    /// first (`git log -L`).
    pub fn line_history(
        &self,
        path: &str,
        start: u32,
        end: u32,
        limit: usize,
    ) -> Result<Vec<LogCommit>> {
        if start == 0 || end < start {
            return Err(Error::Invalid(
                "Choose lines from the first to the last.".into(),
            ));
        }
        if path.is_empty() || path.starts_with('-') {
            return Err(Error::Invalid(format!("{path} isn't a file in the repo.")));
        }
        let range = format!("-L{start},{end}:{path}");
        let max = format!("--max-count={limit}");
        let out = self.run(&[
            "log",
            "-z",
            "--no-patch",
            "--decorate=full",
            "--no-notes",
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D",
            &max,
            &range,
        ])?;
        Ok(parse_log_records(&out))
    }

    /// Branches merged into `into` (not `into` itself or the current one),
    /// and branches whose upstream is gone.
    pub fn stale_branches(&self, into: &str) -> Result<Stale> {
        let into_sha = self.commit_sha(into)?;
        let branches = self.branches()?;
        let mut merged = Vec::new();
        let mut gone = Vec::new();
        for b in &branches {
            if b.name == into || b.current {
                continue;
            }
            if b.gone {
                gone.push(b.name.clone());
            }
            if b.worktree.is_none() && self.is_ancestor(&b.sha, &into_sha)? {
                merged.push(b.name.clone());
            }
        }
        Ok(Stale {
            into: into.to_string(),
            merged,
            gone,
        })
    }

    /// Whether merging `rev`, or cherry-picking or reverting it, would
    /// conflict, worked out with `git merge-tree` without touching the
    /// working tree, the index or any ref.
    pub fn predict(&self, op: &str, rev: &str) -> Result<Prediction> {
        let head = self.commit_sha("HEAD")?;
        let sha = self.commit_sha(rev)?;
        let mut args: Vec<String> = vec![
            "merge-tree".into(),
            "--write-tree".into(),
            "--name-only".into(),
            "--no-messages".into(),
            "-z".into(),
        ];
        match op {
            "merge" => args.extend([head, sha]),
            "cherry-pick" | "revert" => {
                let Some(parent) = self.resolve(&format!("{sha}^1"))? else {
                    return Ok(Prediction {
                        supported: true,
                        clean: true,
                        conflicts: Vec::new(),
                    });
                };
                let (base, theirs) = if op == "cherry-pick" {
                    (parent, sha)
                } else {
                    (sha, parent)
                };
                args.push(format!("--merge-base={base}"));
                args.extend([head, theirs]);
            }
            _ => return Err(Error::Invalid(format!("Braid can't predict a {op}."))),
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.exec(&argv, Exec::default())?;
        match out.code {
            0 | 1 => {
                let mut fields = split_z(&out.stdout).into_iter();
                let _tree = fields.next();
                let mut conflicts: Vec<String> = fields.collect();
                conflicts.dedup();
                Ok(Prediction {
                    supported: true,
                    clean: out.code == 0,
                    conflicts,
                })
            }
            // An older git without --write-tree or --merge-base.
            _ => Ok(Prediction {
                supported: false,
                clean: false,
                conflicts: Vec::new(),
            }),
        }
    }

    /// Gives a stash entry a new message. It becomes the newest entry.
    pub fn stash_rename(&self, index: u32, message: &str, live: Live<'_>) -> Result<Outcome> {
        let message = message.trim();
        if message.is_empty() || message.contains('\n') {
            return Err(Error::Invalid("Give the stash a one-line name.".into()));
        }
        let entry = format!("stash@{{{index}}}");
        let sha = self.commit_sha(&entry)?;
        self.exec_checked(&["stash", "drop", "-q", &entry], live)?;
        self.stash_store(&sha, message, live)
    }

    /// Opens a file in the diff tool or merge tool git config names. Fails
    /// plainly when none is set.
    pub fn external_tool(
        &self,
        kind: &str,
        path: &str,
        from: &str,
        sha: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let key = if kind == "merge" {
            "merge.tool"
        } else {
            "diff.tool"
        };
        let gui = if kind == "merge" {
            "merge.guitool"
        } else {
            "diff.guitool"
        };
        if self.config(key)?.is_none() && self.config(gui)?.is_none() {
            return Err(Error::Invalid(format!(
                "No {kind} tool is set. Set {key} in your git config (for example `git config --global {key} opendiff`), then try again."
            )));
        }
        let mut args: Vec<String> = Vec::new();
        if kind == "merge" {
            args.extend(["mergetool".into(), "-y".into(), "--no-prompt".into()]);
        } else {
            args.extend(["difftool".into(), "-y".into(), "--no-prompt".into()]);
            match (from, sha) {
                ("index", _) => args.push("--cached".into()),
                ("commit", Some(s)) => {
                    let s = self.commit_sha(s)?;
                    let parent = self
                        .resolve(&format!("{s}^1"))?
                        .unwrap_or_else(|| crate::history::EMPTY_TREE.to_string());
                    args.extend([parent, s]);
                }
                _ => {}
            }
        }
        args.extend(["--".into(), path.to_string()]);
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.exec(
            &argv,
            Exec {
                live,
                ..Exec::default()
            },
        )?;
        if out.cancelled {
            return Err(Error::Cancelled);
        }
        Ok(Outcome {
            ok: out.code == 0,
            output: out.text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }
}
