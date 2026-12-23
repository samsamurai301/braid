//! The commit list: commits with parents and ref labels, filtered and
//! ordered as the history view asks, plus file history and the reflog.

use std::collections::HashSet;

use serde::Serialize;

use crate::refs::Stash;
use crate::{Error, Repo, Result, split_z};

const US: char = '\u{1f}';

/// A ref drawn on a commit row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RefLabel {
    /// `head`, `branch`, `remote`, `tag` or `stash`; `bisect-good`,
    /// `bisect-bad` or `bisect-skip` for a mark, named by its word.
    pub kind: String,
    pub name: String,
    /// The branch HEAD points at.
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LogCommit {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub subject: String,
    pub refs: Vec<RefLabel>,
    /// Has a note in `refs/notes/ai`; filled in by the caller.
    pub ai: bool,
    /// Commits hidden behind this merge because it's collapsed.
    pub collapsed: u32,
}

/// Which commits to list.
#[derive(Debug, Clone, Default)]
pub struct LogQuery {
    pub limit: usize,
    /// Date order instead of topological order.
    pub date_order: bool,
    /// `None`: every branch, remote and tag (and HEAD). `Some(empty)`:
    /// HEAD only. `Some(refs)`: those refs.
    pub refs: Option<Vec<String>>,
    /// Refs left out of "every ref", with their labels: full names
    /// (`refs/heads/old`), or a whole remote (`refs/remotes/origin/*`).
    /// What HEAD reaches is always listed.
    pub hide: Vec<String>,
    /// List the stashes too: each as one commit on the commit it was made
    /// on, labelled `stash@{n}`.
    pub stashes: bool,
    /// One more commit to start from, so that it's listed whatever the
    /// refs are.
    pub also: Option<String>,
    pub first_parent: bool,
    /// Include commits only the reflogs reach ("lost commits").
    pub reflog: bool,
    /// Message text, case-insensitive.
    pub grep: Option<String>,
    pub author: Option<String>,
    /// Only commits touching this path.
    pub path: Option<String>,
    /// Only commits whose diff changes the number of occurrences of this
    /// text (`-S`).
    pub content: Option<String>,
}

/// One reflog entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReflogEntry {
    /// `HEAD@{3}`.
    pub selector: String,
    pub sha: String,
    pub old: Option<String>,
    /// `commit`, `checkout`, `rebase (finish)`, …
    pub action: String,
    pub message: String,
    pub time: i64,
}

/// A commit in a file's history, with the file's path at that commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileCommit {
    #[serde(flatten)]
    pub commit: LogCommit,
    pub path: String,
}

fn inner_commits(stashes: &[(Stash, Vec<String>)]) -> HashSet<&str> {
    stashes
        .iter()
        .flat_map(|(_, parents)| parents.iter().skip(1).map(String::as_str))
        .collect()
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D";

impl Repo {
    /// Commits as the query asks, newest first. Asks for one more than
    /// `limit` so the caller knows whether there are more.
    pub fn log(&self, q: &LogQuery) -> Result<(Vec<LogCommit>, bool)> {
        let born = self.head()?.sha.is_some();
        if !born && q.refs.as_ref().is_none_or(|r| r.is_empty()) {
            // An unborn branch has nothing to list unless other refs do.
            let any = self.run(&["for-each-ref", "--count=1", "refs/heads", "refs/remotes"])?;
            if any.is_empty() {
                return Ok((Vec::new(), false));
            }
        }
        if let Some(bad) = q.hide.iter().find(|h| !can_hide(h)) {
            return Err(Error::Invalid(format!("{bad} is not a full ref name.")));
        }
        let stashes = if q.stashes {
            self.stash_parents()?
        } else {
            Vec::new()
        };
        // Git keeps a stash's index and untracked files as commits of their
        // own: they are listed with it, then left out.
        let inner = inner_commits(&stashes);
        let limit = q.limit.max(1);
        let mut args: Vec<String> = vec![
            "-c".into(),
            "log.showSignature=false".into(),
            "log".into(),
            "-z".into(),
            "--decorate=full".into(),
            "--no-notes".into(),
            FORMAT.into(),
            format!("--max-count={}", limit + 1 + inner.len()),
        ];
        args.extend(self.walk_args(q, &stashes, born)?);
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.run(&argv)?;
        let mut commits = parse_log_records(&out);
        commits.retain(|c| !inner.contains(c.sha.as_str()));
        for (s, _) in &stashes {
            if let Some(c) = commits.iter_mut().find(|c| c.sha == s.sha) {
                c.parents.truncate(1);
                c.refs.retain(|l| l.kind != "stash");
                c.refs.push(RefLabel {
                    kind: "stash".into(),
                    name: format!("stash@{{{}}}", s.index),
                    current: false,
                });
            }
        }
        for (sha, mark) in self.bisect_marks()? {
            if let Some(c) = commits.iter_mut().find(|c| c.sha == sha) {
                c.refs.push(mark);
            }
        }
        let more = commits.len() > limit;
        commits.truncate(limit);
        if q.refs.is_none() && !q.hide.is_empty() {
            for c in &mut commits {
                c.refs.retain(|l| l.current || !hidden(l, &q.hide));
            }
        }
        Ok((commits, more))
    }

    /// The commits a bisect has marked. Git keeps them as refs, but doesn't
    /// decorate a log with those.
    pub(crate) fn bisect_marks(&self) -> Result<Vec<(String, RefLabel)>> {
        if !self.git_dir()?.join("BISECT_LOG").exists() {
            return Ok(Vec::new());
        }
        let format = "--format=%(objectname) %(refname)";
        let out = self.run(&["for-each-ref", format, "refs/bisect/"])?;
        // `bad`, `good-<sha>`, `skip-<sha>`, or the person's own words.
        let mark = |line: &str| {
            let (sha, name) = line.split_once(" refs/bisect/")?;
            let (kind, name) = match name.strip_suffix(sha).and_then(|n| n.strip_suffix('-')) {
                Some("skip") => ("bisect-skip", "skipped"),
                Some(word) => ("bisect-good", word),
                None => ("bisect-bad", name),
            };
            let label = RefLabel {
                kind: kind.into(),
                name: name.into(),
                current: false,
            };
            Some((sha.to_string(), label))
        };
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(mark)
            .collect())
    }

    /// Where `sha` is in the list the query makes without a limit, from 0.
    pub fn log_position(&self, q: &LogQuery, sha: &str) -> Result<Option<usize>> {
        let stashes = if q.stashes {
            self.stash_parents()?
        } else {
            Vec::new()
        };
        let mut args = vec!["rev-list".to_string()];
        let born = self.head()?.sha.is_some();
        args.extend(self.walk_args(q, &stashes, born)?);
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.run(&argv)?;
        let inner = inner_commits(&stashes);
        Ok(out
            .split(|b| *b == b'\n')
            .filter(|l| !l.is_empty() && !std::str::from_utf8(l).is_ok_and(|l| inner.contains(l)))
            .position(|l| l == sha.as_bytes()))
    }

    /// The order, filters and tips of a query, as `log` and `rev-list` take
    /// them. `born`: whether HEAD has a commit.
    fn walk_args(
        &self,
        q: &LogQuery,
        stashes: &[(Stash, Vec<String>)],
        born: bool,
    ) -> Result<Vec<String>> {
        let mut args: Vec<String> = Vec::new();
        args.push(
            if q.date_order {
                "--date-order"
            } else {
                "--topo-order"
            }
            .into(),
        );
        if q.first_parent {
            args.push("--first-parent".into());
        }
        let grep = q.grep.as_deref().filter(|g| !g.is_empty());
        let author = q.author.as_deref().filter(|a| !a.is_empty());
        if grep.is_some() || author.is_some() {
            // Literal, case-insensitive matching for both patterns.
            args.extend(["-i".into(), "-F".into()]);
        }
        if let Some(g) = grep {
            args.push(format!("--grep={g}"));
        }
        if let Some(a) = author {
            args.push(format!("--author={a}"));
        }
        if let Some(c) = q.content.as_deref().filter(|c| !c.is_empty()) {
            args.push(format!("-S{c}"));
        }
        if q.reflog {
            args.push("--reflog".into());
        }
        match &q.refs {
            None => {
                for kind in ["refs/heads/", "refs/remotes/", "refs/tags/"] {
                    let hidden = q.hide.iter().filter(|h| h.starts_with(kind));
                    args.extend(hidden.map(|h| format!("--exclude={h}")));
                    if kind == "refs/remotes/" && !q.hide.is_empty() {
                        // Another name for a branch that may be hidden.
                        args.push("--exclude=refs/remotes/*/HEAD".into());
                    }
                    args.push(format!("--glob={kind}*"));
                }
                if born {
                    args.push("HEAD".into());
                }
            }
            Some(refs) if refs.is_empty() => {
                if born {
                    args.push("HEAD".into());
                }
            }
            Some(refs) => {
                // A ref picked earlier may be gone by now.
                args.push("--ignore-missing".into());
                args.push("--end-of-options".into());
                for r in refs {
                    if r.starts_with('-') {
                        return Err(Error::Invalid(format!("{r} is not a ref")));
                    }
                    args.push(r.clone());
                }
            }
        }
        args.extend(stashes.iter().map(|(s, _)| s.sha.clone()));
        args.extend(q.also.clone());
        args.push("--".into());
        if let Some(p) = q.path.as_deref().filter(|p| !p.is_empty()) {
            args.push(p.to_string());
        }
        Ok(args)
    }

    /// Writes git's own cache of who is whose parent (`git commit-graph`),
    /// without which it reads every commit of the repo to order the list.
    /// `git gc` keeps it up to date from then on. False when the repo's
    /// settings turn it off.
    pub fn write_commit_graph(&self) -> Result<bool> {
        for key in ["core.commitGraph", "gc.writeCommitGraph"] {
            let set = self.run_ok(&["config", "--type=bool", "--get", key])?;
            if set.is_some_and(|v| v.starts_with(b"false")) {
                return Ok(false);
            }
        }
        self.run(&["commit-graph", "write", "--reachable", "--no-progress"])?;
        Ok(true)
    }

    /// The commits HEAD has and its upstream doesn't (to push), and the
    /// ones only the upstream has (to pull), newest first, at most `limit`
    /// in all. Both are empty without an upstream.
    pub fn unsynced(&self, limit: usize) -> Result<(Vec<String>, Vec<String>)> {
        let max = format!("--max-count={limit}");
        let mut push = Vec::new();
        let mut pull = Vec::new();
        let out = self
            .run_ok(&["rev-list", "--left-right", &max, "HEAD...@{upstream}", "--"])?
            .unwrap_or_default();
        for line in String::from_utf8_lossy(&out).lines() {
            match line.split_at_checked(1) {
                Some(("<", sha)) => push.push(sha.to_string()),
                Some((">", sha)) => pull.push(sha.to_string()),
                _ => {}
            }
        }
        Ok((push, pull))
    }

    /// The commits that touched `path`, following renames, with its path
    /// at each one.
    pub fn file_history(&self, path: &str, limit: usize) -> Result<Vec<FileCommit>> {
        if self.head()?.sha.is_none() {
            return Ok(Vec::new());
        }
        let max = format!("--max-count={limit}");
        let fmt = "--format=%x1e%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D";
        let out = self.run(&[
            "-c",
            "core.quotePath=false",
            "log",
            "--follow",
            "--decorate=full",
            "--no-notes",
            "-z",
            "--name-only",
            fmt,
            &max,
            "--",
            path,
        ])?;
        // Each record: \x1e<fields>\0\0<path>\0 (the name list follows a
        // blank line), so split on the record mark.
        let text = String::from_utf8_lossy(&out);
        let mut res = Vec::new();
        for rec in text.split('\u{1e}').filter(|r| !r.is_empty()) {
            let mut parts = rec.split('\0').filter(|p| !p.trim().is_empty());
            let Some(head) = parts.next() else { continue };
            let Some(commit) = parse_record(head) else {
                continue;
            };
            let at = parts
                .next()
                .map(|p| p.trim_start_matches('\n').to_string())
                .unwrap_or_else(|| path.to_string());
            res.push(FileCommit { commit, path: at });
        }
        Ok(res)
    }

    /// Reflog entries of `name` (HEAD or a branch), newest first.
    pub fn reflog_entries(&self, name: &str, limit: usize) -> Result<Vec<ReflogEntry>> {
        if name.starts_with('-') {
            return Err(Error::Invalid(format!("{name} is not a ref")));
        }
        let n = format!("-n{limit}");
        let Some(out) = self.run_ok(&[
            "reflog",
            "show",
            &n,
            "-z",
            "--format=%gd%x1f%H%x1f%gs%x1f%ct",
            "--end-of-options",
            name,
            "--",
        ])?
        else {
            return Ok(Vec::new());
        };
        let mut entries: Vec<ReflogEntry> = split_z(&out)
            .into_iter()
            .filter_map(|r| {
                let f: Vec<&str> = r.trim_start_matches('\n').split(US).collect();
                let [selector, sha, subject, time] = f[..] else {
                    return None;
                };
                let (action, message) = subject.split_once(": ").unwrap_or((subject, ""));
                Some(ReflogEntry {
                    selector: selector.into(),
                    sha: sha.into(),
                    old: None,
                    action: action.into(),
                    message: message.into(),
                    time: time.parse().unwrap_or(0),
                })
            })
            .collect();
        // The value before each entry is the next (older) entry's value.
        for i in 0..entries.len() {
            entries[i].old = entries.get(i + 1).map(|e| e.sha.clone());
        }
        Ok(entries)
    }
}

/// Whether `name` is a full ref name, or one of its folders ending in
/// `/*`, and so safe as a pattern: refs can't hold glob characters.
fn can_hide(name: &str) -> bool {
    let plain = name.strip_suffix("/*").unwrap_or(name);
    name.starts_with("refs/")
        && !plain.contains(|c: char| c.is_whitespace() || c.is_control() || "*?[\\".contains(c))
}

fn hidden(label: &RefLabel, hide: &[String]) -> bool {
    let full = match label.kind.as_str() {
        "branch" => format!("refs/heads/{}", label.name),
        "remote" => format!("refs/remotes/{}", label.name),
        "tag" => format!("refs/tags/{}", label.name),
        _ => return false,
    };
    hide.iter().any(|h| match h.strip_suffix('*') {
        Some(folder) => full.starts_with(folder),
        None => *h == full,
    })
}

/// Parses `log -z` output in [`FORMAT`].
pub fn parse_log_records(bytes: &[u8]) -> Vec<LogCommit> {
    split_z(bytes)
        .into_iter()
        .filter_map(|r| parse_record(r.trim_start_matches('\n')))
        .collect()
}

pub(crate) fn parse_record(rec: &str) -> Option<LogCommit> {
    let f: Vec<&str> = rec.split(US).collect();
    let [sha, parents, author, email, time, subject, decorations] = f[..] else {
        return None;
    };
    Some(LogCommit {
        sha: sha.into(),
        parents: parents.split_whitespace().map(str::to_string).collect(),
        author: author.into(),
        email: email.into(),
        time: time.parse().unwrap_or(0),
        subject: subject.into(),
        refs: parse_decorations(decorations),
        ai: false,
        collapsed: 0,
    })
}

/// `HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1`.
pub fn parse_decorations(d: &str) -> Vec<RefLabel> {
    let mut out = Vec::new();
    let mut current_branch: Option<String> = None;
    for part in d.split(", ").filter(|p| !p.is_empty()) {
        let (part, is_head) = match part.strip_prefix("HEAD -> ") {
            Some(rest) => (rest, true),
            None => (part, false),
        };
        if part == "HEAD" {
            out.push(RefLabel {
                kind: "head".into(),
                name: "HEAD".into(),
                current: true,
            });
            continue;
        }
        let part = part.strip_prefix("tag: ").unwrap_or(part);
        let (kind, name) = if let Some(n) = part.strip_prefix("refs/heads/") {
            ("branch", n)
        } else if let Some(n) = part.strip_prefix("refs/remotes/") {
            if n.ends_with("/HEAD") {
                continue;
            }
            ("remote", n)
        } else if let Some(n) = part.strip_prefix("refs/tags/") {
            ("tag", n)
        } else if part == "refs/stash" {
            ("stash", "stash")
        } else {
            continue;
        };
        if is_head {
            current_branch = Some(name.to_string());
        }
        out.push(RefLabel {
            kind: kind.into(),
            name: name.into(),
            current: is_head,
        });
    }
    if current_branch.is_some() {
        // The current branch first, then the rest as git ordered them.
        out.sort_by_key(|r| !r.current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decorations_become_labels() {
        let d = parse_decorations(
            "HEAD -> refs/heads/main, tag: refs/tags/v2, refs/remotes/origin/main, refs/remotes/origin/HEAD, refs/heads/feat",
        );
        let names: Vec<(&str, &str, bool)> = d
            .iter()
            .map(|r| (r.kind.as_str(), r.name.as_str(), r.current))
            .collect();
        assert_eq!(
            names,
            vec![
                ("branch", "main", true),
                ("tag", "v2", false),
                ("remote", "origin/main", false),
                ("branch", "feat", false),
            ]
        );
        let detached = parse_decorations("HEAD, refs/heads/x");
        assert_eq!(detached[0].kind, "head");
    }

    #[test]
    fn records_parse_with_parents() {
        let raw = "a\u{1f}b c\u{1f}Ann\u{1f}a@x\u{1f}100\u{1f}Merge it\u{1f}\0\nb\u{1f}\u{1f}Ann\u{1f}a@x\u{1f}90\u{1f}Root\u{1f}tag: refs/tags/v1\0";
        let c = parse_log_records(raw.as_bytes());
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].parents, vec!["b", "c"]);
        assert!(c[1].parents.is_empty());
        assert_eq!(c[1].refs[0].name, "v1");
    }
}
