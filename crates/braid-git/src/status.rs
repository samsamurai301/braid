//! The working tree's state: changed, staged, untracked and conflicted
//! paths (`git status --porcelain=v2`), the branch and its upstream, and
//! the operation in progress (merge, rebase, cherry-pick, revert, bisect).

use std::time::SystemTime;

use serde::Serialize;

use crate::{Error, Repo, Result};

/// One path with changes, as porcelain v2 reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileStatus {
    pub path: String,
    /// The source of a rename or copy.
    pub orig: Option<String>,
    /// The staged side: `.` unchanged, `M A D R C T U`, `?` untracked.
    pub index: char,
    /// The working-tree side, with the same codes.
    pub work: char,
    /// For unmerged paths: `UU`, `AA`, `DD`, `AU`, `UA`, `DU` or `UD`.
    pub conflict: Option<String>,
    pub submodule: bool,
}

impl FileStatus {
    pub fn staged(&self) -> bool {
        self.conflict.is_none() && self.index != '.' && self.index != '?'
    }

    pub fn unstaged(&self) -> bool {
        self.conflict.is_none() && self.work != '.' && self.work != '?'
    }

    pub fn untracked(&self) -> bool {
        self.index == '?'
    }
}

/// What `git status --branch` says about HEAD and its upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StatusReport {
    /// None when HEAD is detached.
    pub branch: Option<String>,
    /// None on an unborn branch.
    pub sha: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    /// The upstream is configured but its branch is gone.
    pub gone: bool,
    pub files: Vec<FileStatus>,
}

/// An operation git is in the middle of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpState {
    /// `merge`, `rebase`, `cherry-pick`, `revert` or `bisect`.
    pub kind: String,
    pub step: Option<u32>,
    /// The steps of a rebase; how many commits a bisect is left with when
    /// it can't tell them apart.
    pub total: Option<u32>,
    /// The branch being rebased.
    pub head_name: Option<String>,
    /// Rebase: the commit it replays onto, None from the first commit;
    /// merge, cherry-pick, revert: the incoming commit; bisect: the commit
    /// it was looking for, once found.
    pub onto: Option<String>,
    /// The name of what comes in, or what a rebase replays onto, when a
    /// branch is there or git recorded one.
    pub label: Option<String>,
    /// The prepared commit message; bisect: what it found, by its subject.
    pub message: Option<String>,
    /// Bisect: `good` or `bad`, when it still needs that mark and what's
    /// checked out has the other one, so another commit has to get it.
    pub waits_for: Option<String>,
}

/// Where the operation in progress began, from the files git keeps for it,
/// so it's right whoever started it and however many times it has stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpStart {
    /// `merge`, `rebase`, `cherry-pick` or `revert`.
    pub kind: String,
    /// The branch it moves; None when HEAD was detached.
    pub branch: Option<String>,
    /// Where that branch was.
    pub sha: String,
    /// What it merges or replays onto, by name when a branch is there.
    pub incoming: Option<String>,
    /// The other branches a rebase moves when it ends, and where they were.
    pub refs: Vec<(String, String)>,
}

impl Repo {
    /// Every changed path, untracked files listed one by one, plus the
    /// branch and upstream.
    pub fn status(&self) -> Result<StatusReport> {
        let out = self.run(&[
            "-c",
            "core.quotePath=false",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ])?;
        parse_status_v2(&out)
    }

    /// When git's index was last written, and its size: another pair means
    /// another index.
    pub fn index_stamp(&self) -> Option<(SystemTime, u64)> {
        let m = std::fs::metadata(self.git_dir().ok()?.join("index")).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// Lets git note which files are unchanged after all, as `git status`
    /// in a terminal does. Right after a clone or a checkout git reads every
    /// file again to be sure, and [`Repo::status`] never writes down what it
    /// found, because that takes the lock other commands need.
    pub fn refresh_index(&self) -> Result<()> {
        let args = ["status", "--porcelain", "--untracked-files=no"];
        let out = self
            .command(&args)
            .env("GIT_OPTIONAL_LOCKS", "1")
            .output()
            .map_err(Error::Spawn)?;
        if out.status.success() {
            return Ok(());
        }
        Err(Error::Failed {
            repo: self.root().to_path_buf(),
            args: args.join(" "),
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }

    /// The operation in progress, read from the git directory.
    pub fn op_state(&self) -> Result<Option<OpState>> {
        let dir = self.git_dir()?;
        let read = |name: &str| -> Option<String> {
            std::fs::read_to_string(dir.join(name))
                .ok()
                .map(|s| s.trim().to_string())
        };
        let message = read("MERGE_MSG").filter(|m| !m.is_empty());
        for (sub, interactive) in [("rebase-merge", true), ("rebase-apply", false)] {
            let base = dir.join(sub);
            if !base.is_dir() || (!interactive && base.join("applying").exists()) {
                continue;
            }
            let get = |f: &str| {
                std::fs::read_to_string(base.join(f))
                    .ok()
                    .map(|s| s.trim().to_string())
            };
            let (step, total) = if interactive {
                (get("msgnum"), get("end"))
            } else {
                (get("next"), get("last"))
            };
            let head_name = get("head-name").map(|h| short_ref(&h));
            // From the first commit: git replays onto an empty commit of
            // its own, which says nothing to anyone.
            let onto = get("onto").filter(|o| get("squash-onto").as_ref() != Some(o));
            let label = match &onto {
                Some(onto) => self.branch_at(onto)?,
                None => None,
            };
            return Ok(Some(OpState {
                kind: "rebase".into(),
                step: step.and_then(|s| s.parse().ok()),
                total: total.and_then(|s| s.parse().ok()),
                head_name,
                onto,
                label,
                message,
                waits_for: None,
            }));
        }
        let incoming = |kind: &str, head: &str| -> Option<OpState> {
            let sha = read(head)?;
            Some(OpState {
                kind: kind.into(),
                step: None,
                total: None,
                head_name: None,
                onto: Some(sha.lines().next().unwrap_or_default().to_string()),
                label: None,
                message: message.clone(),
                waits_for: None,
            })
        };
        if let Some(mut op) = incoming("merge", "MERGE_HEAD") {
            // The branch that points at what's coming in, whatever the
            // message says; else the name in git's own message.
            op.label = match op.onto.as_deref() {
                Some(sha) => self.branch_at(sha)?,
                None => None,
            }
            .or_else(|| merge_label(op.message.as_deref()));
            return Ok(Some(op));
        }
        if let Some(op) = incoming("cherry-pick", "CHERRY_PICK_HEAD") {
            return Ok(Some(op));
        }
        if let Some(op) = incoming("revert", "REVERT_HEAD") {
            return Ok(Some(op));
        }
        // Several commits, with the one it stopped at committed by hand:
        // only the list of what's left says more are to come.
        let kind = match read("sequencer/todo").as_deref().and_then(first_word) {
            Some("pick" | "p") => Some("cherry-pick"),
            Some("revert") => Some("revert"),
            _ => None,
        };
        if let Some(kind) = kind {
            return Ok(Some(OpState {
                kind: kind.into(),
                step: None,
                total: None,
                head_name: None,
                onto: None,
                label: None,
                message: None,
                waits_for: None,
            }));
        }
        if let Ok(log) = std::fs::read(dir.join("BISECT_LOG")) {
            let (found, total) = bisect_end(&String::from_utf8_lossy(&log));
            let (onto, message) = found.unzip();
            let waits_for = match (&onto, total) {
                (None, None) => self.bisect_waits_for()?,
                _ => None,
            };
            return Ok(Some(OpState {
                kind: "bisect".into(),
                step: None,
                total,
                head_name: read("BISECT_START"),
                onto,
                label: None,
                message,
                waits_for,
            }));
        }
        Ok(None)
    }
}

impl Repo {
    fn bisect_waits_for(&self) -> Result<Option<String>> {
        let marks = self.bisect_marks()?;
        let has = |kind: &str| marks.iter().any(|(_, m)| m.kind == kind);
        let waits = match (has("bisect-good"), has("bisect-bad")) {
            (true, false) => "bad",
            (false, true) => "good",
            _ => return Ok(None),
        };
        let head = self.commit_sha("HEAD")?;
        let marked = marks.iter().any(|(sha, _)| *sha == head);
        Ok(marked.then(|| waits.to_string()))
    }
}

/// What a bisect's log ends with: the commit it found, with its subject, or
/// how many it's left with when the rest were skipped. A mark after that
/// starts it again.
fn bisect_end(log: &str) -> (Option<(String, String)>, Option<u32>) {
    let mut left = 0;
    for line in log.lines().rev().take_while(|l| l.starts_with("# ")) {
        // `# first bad commit: [<sha>] <subject>`, with the person's words.
        let Some((what, commit)) = line.split_once(" commit: [") else {
            continue;
        };
        if what.starts_with("# possible first ") {
            left += 1;
        } else if what.starts_with("# first ")
            && let Some((sha, subject)) = commit.split_once("] ")
        {
            return (Some((sha.to_string(), subject.to_string())), None);
        }
    }
    (None, (left > 0).then_some(left))
}

impl Repo {
    /// Where the merge, rebase, cherry-pick or revert in progress began.
    pub fn op_start(&self) -> Result<Option<OpStart>> {
        let Some(op) = self.op_state()? else {
            return Ok(None);
        };
        let dir = self.git_dir()?;
        let read = |name: &str| -> Option<String> {
            std::fs::read_to_string(dir.join(name))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let start = match op.kind.as_str() {
            "rebase" => {
                let at = |f: &str| {
                    read(&format!("rebase-merge/{f}"))
                        .or_else(|| read(&format!("rebase-apply/{f}")))
                };
                let Some(sha) = at("orig-head") else {
                    return Ok(None);
                };
                OpStart {
                    kind: op.kind,
                    branch: at("head-name")
                        .and_then(|h| h.strip_prefix("refs/heads/").map(str::to_string)),
                    sha,
                    incoming: op.onto,
                    refs: at("update-refs").map_or_else(Vec::new, |t| moved_refs(&t)),
                }
            }
            "merge" | "cherry-pick" | "revert" => {
                let head = self.head()?;
                let many = (op.kind != "merge")
                    .then(|| read("sequencer/head"))
                    .flatten();
                let Some(sha) = many.or(head.sha) else {
                    return Ok(None);
                };
                OpStart {
                    kind: op.kind,
                    branch: head.branch,
                    sha,
                    incoming: op.label.or(op.onto),
                    refs: Vec::new(),
                }
            }
            _ => return Ok(None),
        };
        Ok(Some(start))
    }

    /// Local branches HEAD contains that no worktree has checked out: the
    /// ones a rebase may move along, as (full ref, SHA).
    pub fn branches_in_head(&self) -> Result<Vec<(String, String)>> {
        if self.head()?.sha.is_none() {
            return Ok(Vec::new());
        }
        let out = self.run(&[
            "for-each-ref",
            "--merged=HEAD",
            "--format=%(refname)%00%(objectname)%00%(worktreepath)",
            "refs/heads",
        ])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\0');
                let (name, sha, worktree) = (f.next()?, f.next()?, f.next()?);
                worktree
                    .is_empty()
                    .then(|| (name.to_string(), sha.to_string()))
            })
            .collect())
    }

    /// A local branch, else a remote branch, whose tip is `sha`.
    pub fn branch_at(&self, sha: &str) -> Result<Option<String>> {
        if sha.len() < 7 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let at = format!("--points-at={sha}");
        let out = self.run(&[
            "for-each-ref",
            &at,
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
        ])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .find(|l| !l.is_empty() && !l.ends_with("/HEAD"))
            .map(str::to_string))
    }
}

fn first_word(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))?
        .split(' ')
        .next()
}

/// `rebase-merge/update-refs`: a ref, its SHA before and its SHA after, a
/// line each.
fn moved_refs(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    lines
        .chunks_exact(3)
        .filter(|c| c[0].starts_with("refs/heads/") && c[1].bytes().any(|b| b != b'0'))
        .map(|c| (c[0].to_string(), c[1].to_string()))
        .collect()
}

fn short_ref(r: &str) -> String {
    r.strip_prefix("refs/heads/").unwrap_or(r).to_string()
}

/// The branch named in a merge message: "Merge branch 'feat/x' into main".
fn merge_label(message: Option<&str>) -> Option<String> {
    let first = message?.lines().next()?;
    let rest = first
        .strip_prefix("Merge branch '")
        .or_else(|| first.strip_prefix("Merge remote-tracking branch '"))
        .or_else(|| first.strip_prefix("Merge tag '"))?;
    Some(rest.split('\'').next()?.to_string())
}

/// Parses `git status --porcelain=v2 -z --branch`.
pub fn parse_status_v2(bytes: &[u8]) -> Result<StatusReport> {
    let mut report = StatusReport::default();
    let mut fields = bytes
        .split(|b| *b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned());
    while let Some(rec) = fields.next() {
        if rec.is_empty() {
            continue;
        }
        let bad = || Error::Unexpected(format!("status: {rec}"));
        if let Some(h) = rec.strip_prefix("# ") {
            let (key, value) = h.split_once(' ').unwrap_or((h, ""));
            match key {
                "branch.oid" => report.sha = Some(value.to_string()).filter(|v| v != "(initial)"),
                "branch.head" => {
                    report.branch = Some(value.to_string()).filter(|v| v != "(detached)")
                }
                "branch.upstream" => {
                    report.upstream = Some(value.to_string());
                    report.gone = true;
                }
                "branch.ab" => {
                    report.gone = false;
                    for part in value.split_whitespace() {
                        if let Some(a) = part.strip_prefix('+') {
                            report.ahead = a.parse().unwrap_or(0);
                        } else if let Some(b) = part.strip_prefix('-') {
                            report.behind = b.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let kind = rec.as_bytes()[0];
        match kind {
            b'1' | b'2' => {
                // 1 XY sub mH mI mW hH hI path
                // 2 XY sub mH mI mW hH hI Xscore path \0 orig
                let n = if kind == b'1' { 9 } else { 10 };
                let parts: Vec<&str> = rec.splitn(n, ' ').collect();
                if parts.len() != n {
                    return Err(bad());
                }
                let xy = parts[1].as_bytes();
                let orig = if kind == b'2' { fields.next() } else { None };
                report.files.push(FileStatus {
                    path: parts[n - 1].to_string(),
                    orig,
                    index: xy[0] as char,
                    work: xy[1] as char,
                    conflict: None,
                    submodule: parts[2].starts_with('S'),
                });
            }
            b'u' => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 path
                let parts: Vec<&str> = rec.splitn(11, ' ').collect();
                if parts.len() != 11 {
                    return Err(bad());
                }
                report.files.push(FileStatus {
                    path: parts[10].to_string(),
                    orig: None,
                    index: 'U',
                    work: 'U',
                    conflict: Some(parts[1].to_string()),
                    submodule: parts[2].starts_with('S'),
                });
            }
            b'?' => report.files.push(FileStatus {
                path: rec[2..].to_string(),
                orig: None,
                index: '?',
                work: '?',
                conflict: None,
                submodule: false,
            }),
            // Ignored files, and anything a newer git adds.
            _ => {}
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_branch_renames_conflicts_and_untracked_files() {
        let raw = b"# branch.oid d5b337d6056dddf5cb84f37830b548987fac62bb\0# branch.head main\0\
# branch.upstream origin/main\0# branch.ab +2 -1\0\
2 R. N... 100644 100644 100644 587b 587b R100 c.bin\0b.bin\0\
1 .M N... 100644 100644 100644 de98 de98 sp ace.txt\0\
u UU N... 100644 100644 100644 100644 a b c both.txt\0\
? new\"q.txt\0";
        let r = parse_status_v2(raw).unwrap();
        assert_eq!(r.branch.as_deref(), Some("main"));
        assert_eq!(r.upstream.as_deref(), Some("origin/main"));
        assert_eq!((r.ahead, r.behind, r.gone), (2, 1, false));
        assert_eq!(r.files.len(), 4);
        assert_eq!(r.files[0].path, "c.bin");
        assert_eq!(r.files[0].orig.as_deref(), Some("b.bin"));
        assert!(r.files[0].staged());
        assert_eq!(r.files[1].path, "sp ace.txt");
        assert!(r.files[1].unstaged() && !r.files[1].staged());
        assert_eq!(r.files[2].conflict.as_deref(), Some("UU"));
        assert!(r.files[3].untracked());
        assert_eq!(r.files[3].path, "new\"q.txt");
    }

    #[test]
    fn an_upstream_without_counts_is_gone() {
        let raw = b"# branch.oid (initial)\0# branch.head (detached)\0# branch.upstream origin/x\0";
        let r = parse_status_v2(raw).unwrap();
        assert!(r.gone && r.sha.is_none() && r.branch.is_none());
    }

    #[test]
    fn merge_labels_name_the_branch() {
        assert_eq!(
            merge_label(Some("Merge branch 'feat/cart' into main\n")).as_deref(),
            Some("feat/cart")
        );
        assert_eq!(merge_label(Some("Something else")), None);
    }
}
