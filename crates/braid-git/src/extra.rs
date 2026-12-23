//! The rest of G6: statistics, line history, stale branches, conflict
//! prediction with `git merge-tree`, stash rename and external tools.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;

use crate::history::unquote_c;
use crate::log::{FileCommit, parse_record};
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
    /// first (`git log -L`), with its path at each. The numbers count in
    /// the file as it is at `at`: a revision, `WORK` for the working tree or
    /// `INDEX` for what's staged. Lines of those two that no commit has yet
    /// have no history; changed ones have that of the lines they replace.
    pub fn line_history(
        &self,
        path: &str,
        (start, end): (u32, u32),
        at: &str,
        limit: usize,
    ) -> Result<Vec<FileCommit>> {
        if start == 0 || end < start {
            return Err(Error::Invalid(
                "Choose lines from the first to the last.".into(),
            ));
        }
        if path.is_empty() || path.starts_with('-') {
            return Err(Error::Invalid(format!("{path} isn't a file in the repo.")));
        }
        let (sha, path, start, end) = match at {
            "WORK" | "INDEX" => match self.committed_lines(path, (start, end), at == "INDEX")? {
                Some((was, a, b)) => (self.commit_sha("HEAD")?, was, a, b),
                None => return Ok(Vec::new()),
            },
            rev => (self.commit_sha(rev)?, path.to_string(), start, end),
        };
        let range = format!("-L{start},{end}:{path}");
        let max = format!("--max-count={limit}");
        let out = self.run(&[
            "-c",
            "core.quotePath=false",
            "log",
            "--patch",
            "--no-color",
            "--no-ext-diff",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--decorate=full",
            "--no-notes",
            "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D",
            &max,
            &range,
            &sha,
        ])?;
        let text = format!("\n{}", String::from_utf8_lossy(&out));
        Ok(text
            .split("\n\u{1e}")
            .filter_map(|rec| {
                let (head, patch) = rec.split_once('\n').unwrap_or((rec, ""));
                let commit = parse_record(head)?;
                let named = patch
                    .lines()
                    .take_while(|l| !l.starts_with("@@"))
                    .find_map(|l| l.strip_prefix("+++ "))
                    .map(|p| unquote_c(p.trim_end_matches('\t')));
                Some(FileCommit {
                    commit,
                    path: named
                        .as_deref()
                        .and_then(|p| p.strip_prefix("b/"))
                        .unwrap_or(&path)
                        .to_string(),
                })
            })
            .collect())
    }

    /// Where lines of an uncommitted version of `path` are at HEAD: its path
    /// there, the first and the last. None when no commit has them.
    fn committed_lines(
        &self,
        path: &str,
        (start, end): (u32, u32),
        staged: bool,
    ) -> Result<Option<(String, u32, u32)>> {
        let was = self
            .status()?
            .files
            .into_iter()
            .find(|f| f.path == path)
            .and_then(|f| f.orig)
            .unwrap_or_else(|| path.to_string());
        if self.head()?.sha.is_none() || !self.exists_at("HEAD", &was)? {
            return Ok(None);
        }
        let old = format!("HEAD:{was}");
        let index = format!(":{path}");
        let mut args = vec![
            "--literal-pathspecs",
            "diff",
            "--unified=0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            &old,
        ];
        if staged {
            args.push(&index);
        } else {
            args.extend(["--", path]);
        }
        let out = self.run(&args)?;
        let text = String::from_utf8_lossy(&out);
        let hunks: Vec<[u32; 4]> = text.lines().filter_map(hunk_numbers).collect();
        Ok(old_range(&hunks, start, end).map(|(a, b)| (was, a, b)))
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

    /// Gives a stash entry a new message; it becomes the newest entry. The
    /// renamed copy is stored before the old entry is dropped, so the stash
    /// is in the list whatever fails.
    pub fn stash_rename(&self, index: u32, message: &str, live: Live<'_>) -> Result<Outcome> {
        let message = message.trim();
        if message.is_empty() || message.contains('\n') {
            return Err(Error::Invalid("Give the stash a one-line name.".into()));
        }
        let old = self.commit_sha(&format!("stash@{{{index}}}"))?;
        // A copy with the new message, since git records nothing when the
        // newest entry is stored again as it is.
        let mut copy = self.recommit(&old, &format!("{message}\n"))?;
        if copy == old {
            copy = self.recommit(&old, &format!("{message}\n\n"))?;
        }
        self.stash_store(&copy, message, live)?;
        let was = format!("stash@{{{}}}", index + 1);
        if self.commit_sha(&was)? != old {
            return Err(Error::Invalid(
                "The stashes changed meanwhile, so the old name is still in the list too.".into(),
            ));
        }
        let out = self.exec_checked(&["stash", "drop", "-q", &was], live)?;
        Ok(Outcome {
            ok: true,
            output: out.text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    /// A commit like `sha` (files, parents, people and dates) with another
    /// message.
    fn recommit(&self, sha: &str, message: &str) -> Result<String> {
        let out = self.run(&[
            "show",
            "-s",
            "--no-show-signature",
            "--date=raw",
            "--format=%T%n%P%n%an%n%ae%n%ad%n%cn%n%ce%n%cd",
            sha,
        ])?;
        let text = String::from_utf8_lossy(&out);
        let f: Vec<&str> = text.lines().collect();
        let [tree, parents, an, ae, ad, cn, ce, cd, ..] = f[..] else {
            return Err(Error::Unexpected(text.into_owned()));
        };
        let mut args = vec!["commit-tree", tree, "-F", "-"];
        for p in parents.split(' ').filter(|p| !p.is_empty()) {
            args.extend(["-p", p]);
        }
        let env = [
            ("GIT_AUTHOR_NAME", an),
            ("GIT_AUTHOR_EMAIL", ae),
            ("GIT_AUTHOR_DATE", ad),
            ("GIT_COMMITTER_NAME", cn),
            ("GIT_COMMITTER_EMAIL", ce),
            ("GIT_COMMITTER_DATE", cd),
        ];
        let opts = Exec {
            input: Some(message.as_bytes()),
            env: &env,
            ..Exec::default()
        };
        Ok(self.exec(&args, opts)?.check(self, &args)?.out())
    }

    /// Refuses, with what to set, when git has no tool of this `kind`
    /// ("diff" or "merge").
    pub fn external_tool_set(&self, kind: &str) -> Result<()> {
        let key = format!("{kind}.tool");
        if self.config(&key)?.is_none() && self.config(&format!("{kind}.guitool"))?.is_none() {
            return Err(Error::Invalid(format!(
                "No {kind} tool is set. Set {key} in your git config (for example `git config --global {key} opendiff`), then try again."
            )));
        }
        Ok(())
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
        self.external_tool_set(kind)?;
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

/// `@@ -a,b +c,d @@` as [a, b, c, d]; a count left out is 1.
fn hunk_numbers(line: &str) -> Option<[u32; 4]> {
    let mut parts = line.strip_prefix("@@ -")?.split(' ');
    let pair = |p: &str| -> Option<(u32, u32)> {
        match p.split_once(',') {
            Some((a, n)) => Some((a.parse().ok()?, n.parse().ok()?)),
            None => Some((p.parse().ok()?, 1)),
        }
    };
    let (a, b) = pair(parts.next()?)?;
    let (c, d) = pair(parts.next()?.strip_prefix('+')?)?;
    Some([a, b, c, d])
}

/// The old lines that new lines `start` to `end` were, given a diff's hunks
/// without context. A changed line counts as every line its hunk replaced.
fn old_range(hunks: &[[u32; 4]], start: u32, end: u32) -> Option<(u32, u32)> {
    let mut range: Option<(u32, u32)> = None;
    let mut take = |a: u32, b: u32| {
        range = Some(range.map_or((a, b), |(x, y)| (x.min(a), y.max(b))));
    };
    // The first line after the last hunk seen, on both sides.
    let (mut new, mut old) = (1u32, 1u32);
    for [a, removed, c, added] in hunks.iter().copied() {
        // With nothing on a side, git names the line before it.
        let was = if removed == 0 { a + 1 } else { a };
        let from = if added == 0 { c + 1 } else { c };
        if start < from && end >= new {
            let (x, y) = (start.max(new), end.min(from - 1));
            if x <= y {
                take(old + (x - new), old + (y - new));
            }
        }
        if added > 0 && removed > 0 && start < from + added && end >= from {
            take(was, was + removed - 1);
        }
        (new, old) = (from + added, was + removed);
    }
    if end >= new {
        take(old + (start.max(new) - new), old + (end - new));
    }
    range
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_go_back_through_a_diff() {
        // Two lines put on top, old line 3 changed into two, old line 5 gone.
        let hunks: Vec<[u32; 4]> = ["@@ -0,0 +1,2 @@", "@@ -3 +5,2 @@ fn", "@@ -5 +7,0 @@"]
            .iter()
            .filter_map(|h| hunk_numbers(h))
            .collect();
        assert_eq!(hunks, [[0, 0, 1, 2], [3, 1, 5, 2], [5, 1, 7, 0]]);
        assert_eq!(old_range(&hunks, 1, 2), None, "new lines");
        assert_eq!(old_range(&hunks, 3, 3), Some((1, 1)));
        assert_eq!(old_range(&hunks, 2, 4), Some((1, 2)));
        assert_eq!(old_range(&hunks, 6, 6), Some((3, 3)), "a changed line");
        assert_eq!(old_range(&hunks, 7, 7), Some((4, 4)));
        assert_eq!(old_range(&hunks, 7, 8), Some((4, 6)), "across the gap");
        assert_eq!(old_range(&hunks, 8, 9), Some((6, 7)));
        assert_eq!(old_range(&[], 2, 3), Some((2, 3)), "nothing changed");
    }
}
