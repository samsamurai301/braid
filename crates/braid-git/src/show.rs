//! One commit in full (details, changed files, children, signature),
//! patches, and the ref primitives Braid's undo uses.

use std::collections::HashMap;

use serde::Serialize;

use crate::history::EMPTY_TREE;
use crate::log::{RefLabel, parse_decorations};
use crate::run::{Live, note};
use crate::{Error, Repo, Result, split_z};

const US: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangedFile {
    pub path: String,
    pub orig: Option<String>,
    pub status: char,
    /// None for binary files.
    pub added: Option<u64>,
    pub removed: Option<u64>,
    pub binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Signature {
    /// `good`, `bad`, `unknown`, `expired`, `revoked`, `error` or `none`.
    pub status: String,
    pub signer: Option<String>,
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CommitInfo {
    pub sha: String,
    pub parents: Vec<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub committer: String,
    pub committer_email: String,
    pub commit_time: i64,
    pub subject: String,
    pub body: String,
    pub refs: Vec<RefLabel>,
    pub signature: Signature,
}

impl Repo {
    /// A commit's details. `verify` checks its signature, which runs gpg
    /// or ssh-keygen and can be slow.
    pub fn commit_info(&self, rev: &str, verify: bool) -> Result<CommitInfo> {
        let sha = self.commit_sha(rev)?;
        let sig = if verify {
            "%G?%x1f%GS%x1f%GK"
        } else {
            "N%x1f%x1f"
        };
        let fmt = format!(
            "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%D%x1f{sig}%x1f%B"
        );
        let out = self.run(&[
            "-c",
            "log.showSignature=false",
            "show",
            "-s",
            "--decorate=full",
            "--no-notes",
            &fmt,
            &sha,
            "--",
        ])?;
        let text = String::from_utf8_lossy(&out).into_owned();
        let f: Vec<&str> = text.splitn(13, US).collect();
        let [
            sha,
            parents,
            author,
            email,
            time,
            cn,
            ce,
            ct,
            deco,
            g,
            gs,
            gk,
            body,
        ] = f[..]
        else {
            return Err(Error::Unexpected(format!("show: {text}")));
        };
        let mut refs = parse_decorations(deco);
        let marks = self.bisect_marks()?.into_iter();
        refs.extend(marks.filter(|(s, _)| s == sha).map(|(_, mark)| mark));
        let body = body.trim_end();
        let (subject, rest) = body.split_once('\n').unwrap_or((body, ""));
        let status = match g {
            "G" => "good",
            "B" => "bad",
            "U" => "unknown",
            "X" | "Y" => "expired",
            "R" => "revoked",
            "E" => "error",
            _ => "none",
        };
        let sha = sha.trim();
        let parents: Vec<String> = parents.split_whitespace().map(str::to_string).collect();
        for (i, p) in parents.iter().enumerate() {
            self.remember(p, p);
            self.remember(&format!("{sha}^{}", i + 1), p);
        }
        Ok(CommitInfo {
            sha: sha.into(),
            parents,
            author: author.into(),
            email: email.into(),
            time: time.parse().unwrap_or(0),
            committer: cn.into(),
            committer_email: ce.into(),
            commit_time: ct.parse().unwrap_or(0),
            subject: subject.trim().into(),
            body: rest.trim_start_matches('\n').into(),
            refs,
            signature: Signature {
                status: status.into(),
                signer: Some(gs.to_string()).filter(|s| !s.is_empty()),
                key: Some(gk.to_string()).filter(|s| !s.is_empty()),
            },
        })
    }

    /// Files changed between `base` (None: the commit's first parent, or
    /// nothing for a root commit) and `sha`, with line counts.
    pub fn changed_files(&self, sha: &str, base: Option<&str>) -> Result<Vec<ChangedFile>> {
        let sha = self.commit_sha(sha)?;
        let base = match base {
            Some(b) => self.commit_sha(b)?,
            None => self
                .resolve(&format!("{sha}^1"))?
                .unwrap_or_else(|| EMPTY_TREE.to_string()),
        };
        let out = self.run(&[
            "diff",
            "--raw",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            &base,
            &sha,
            "--",
        ])?;
        // Every `:modes shas status` record, then every count.
        let (raw, numstat) = out.split_at(raw_len(&out));
        let counts: HashMap<String, (Option<u64>, Option<u64>)> =
            crate::parse::parse_numstat(numstat)?
                .into_iter()
                .map(|e| {
                    let c = e.change;
                    let v = if c.binary {
                        (None, None)
                    } else {
                        (Some(c.added), Some(c.removed))
                    };
                    (e.path, v)
                })
                .collect();
        let fields = split_z(raw);
        let mut out = Vec::new();
        let mut it = fields.into_iter();
        while let Some(head) = it.next() {
            let Some(status) = head.split(' ').nth(4) else {
                continue;
            };
            let code = status.chars().next().unwrap_or('M');
            let first = it.next().unwrap_or_default();
            let (path, orig) = if code == 'R' || code == 'C' {
                (it.next().unwrap_or_default(), Some(first))
            } else {
                (first, None)
            };
            let (added, removed) = counts.get(&path).copied().unwrap_or((None, None));
            out.push(ChangedFile {
                binary: added.is_none(),
                path,
                orig,
                status: code,
                added,
                removed,
            });
        }
        Ok(out)
    }

    /// Commits whose parent `sha` is, among those reachable from HEAD or any
    /// branch or tag (at most `scan` commits back from the tips): what a
    /// stash is made of and what Braid keeps for undo aren't anyone's work. `since` is when `sha`
    /// was committed: nothing older can be its child, give or take a clock
    /// that was wrong by a day.
    pub fn children_of(&self, sha: &str, since: i64, scan: usize) -> Result<Vec<String>> {
        let sha = self.commit_sha(sha)?;
        let max = format!("--max-count={scan}");
        // Not `--since`, which takes a small number for a day or a year.
        let since = format!("--max-age={}", (since - 86_400).max(0));
        let out = self.run(&[
            "rev-list",
            "--exclude=refs/stash",
            "--exclude=refs/braid/*",
            "--exclude=refs/notes/*",
            "--all",
            "--parents",
            &since,
            &max,
            "--",
        ])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| {
                let mut p = l.split(' ');
                let child = p.next()?;
                p.any(|x| x == sha).then(|| child.to_string())
            })
            .collect())
    }

    /// Author, time and subject of many commits in one call.
    pub fn summaries(&self, shas: &[String]) -> Result<HashMap<String, (String, i64, String)>> {
        if shas.is_empty() {
            return Ok(HashMap::new());
        }
        let mut input = String::new();
        for s in shas {
            input.push_str(s);
            input.push('\n');
        }
        let out = self.run_with_input(
            &[
                "log",
                "--no-walk=unsorted",
                "--ignore-missing",
                "--stdin",
                "-z",
                "--format=%H%x1f%an%x1f%at%x1f%s",
            ],
            input.as_bytes(),
            &[0],
        )?;
        Ok(split_z(&out)
            .into_iter()
            .filter_map(|r| {
                let f: Vec<&str> = r.trim_start_matches('\n').split(US).collect();
                let [sha, author, time, subject] = f[..] else {
                    return None;
                };
                Some((
                    sha.to_string(),
                    (author.to_string(), time.parse().ok()?, subject.to_string()),
                ))
            })
            .collect())
    }

    // Undo primitives ---------------------------------------------------

    /// Where HEAD points: `Ok(Some(branch))` on a branch, `Ok(None)` when
    /// detached.
    pub fn head_branch(&self) -> Result<Option<String>> {
        Ok(self.head()?.branch)
    }

    /// Moves `refname` to `new` if it still is `old` (None: must not
    /// exist), or deletes it when `new` is None.
    pub fn update_ref(
        &self,
        refname: &str,
        new: Option<&str>,
        old: Option<&str>,
        msg: &str,
    ) -> Result<()> {
        if !refname.starts_with("refs/") {
            return Err(Error::Invalid(format!("{refname} is not a full ref name.")));
        }
        const ZERO: &str = "0000000000000000000000000000000000000000";
        match new {
            Some(n) => {
                let old = old.unwrap_or(ZERO);
                self.run_noted(&["update-ref", "-m", msg, refname, n, old])?;
            }
            None => {
                let mut args = vec!["update-ref", "-m", msg, "-d", refname];
                if let Some(o) = old {
                    args.push(o);
                }
                self.run_noted(&args)?;
            }
        }
        Ok(())
    }

    /// Records uncommitted changes as a stash commit without touching the
    /// working tree; None when there are none.
    pub fn stash_create(&self) -> Result<Option<String>> {
        let out = self.run(&["stash", "create"])?;
        Ok(Some(String::from_utf8_lossy(&out).trim().to_string()).filter(|s| !s.is_empty()))
    }

    /// Moves the current branch to `sha`, keeping local changes, as `git
    /// reset --keep` does (it refuses when they'd be lost).
    pub fn reset_keep(&self, sha: &str, live: Live<'_>) -> Result<()> {
        let sha = self.commit_sha(sha)?;
        self.write(&["reset", "-q", "--keep", &sha, "--"], None, live)?
            .check(self, &["reset", "--keep"])?;
        Ok(())
    }

    /// Applies a stash commit by SHA, restoring the index too.
    pub fn stash_apply_sha(&self, sha: &str, live: Live<'_>) -> Result<()> {
        let sha = self.commit_sha(sha)?;
        self.write(&["stash", "apply", "--index", &sha], None, live)?
            .check(self, &["stash", "apply"])?;
        Ok(())
    }

    /// The best common ancestor of two commits, if they have one.
    pub fn merge_base(&self, a: &str, b: &str) -> Result<Option<String>> {
        let (a, b) = (self.commit_sha(a)?, self.commit_sha(b)?);
        Ok(self
            .run_ok(&["merge-base", &a, &b])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|s| !s.is_empty()))
    }

    /// The last commit `sha` shares with any of these refs. Refs that
    /// don't exist are passed over.
    pub fn forked_at(&self, sha: &str, refs: &[&str]) -> Result<Option<String>> {
        let mut args = vec!["merge-base".to_string(), self.commit_sha(sha)?];
        for r in refs {
            args.extend(self.resolve(&format!("{r}^{{commit}}"))?);
        }
        if args.len() < 3 {
            return Ok(None);
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        Ok(self
            .run_ok(&args)?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|s| !s.is_empty()))
    }

    /// A blob's bytes by SHA; None if there is no such blob.
    pub fn blob_bytes(&self, sha: &str) -> Result<Option<Vec<u8>>> {
        if sha.len() < 7 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Invalid(format!("{sha} is not a blob")));
        }
        self.run_ok(&["cat-file", "blob", sha])
    }

    /// Moves, makes and deletes refs together: all of them, or none when one
    /// isn't where `(ref, new, old)` says it is.
    pub fn update_refs(
        &self,
        refs: &[(String, Option<String>, Option<String>)],
        msg: &str,
    ) -> Result<()> {
        if refs.is_empty() {
            return Ok(());
        }
        let mut text = String::new();
        for (r, new, old) in refs {
            if !r.starts_with("refs/") {
                return Err(Error::Invalid(format!("{r} is not a full ref name.")));
            }
            text.push_str(&match (new, old) {
                (Some(new), Some(old)) => format!("update {r}\0{new}\0{old}\0"),
                (Some(new), None) => format!("create {r}\0{new}\0"),
                (None, Some(old)) => format!("delete {r}\0{old}\0"),
                (None, None) => continue,
            });
        }
        let args = ["update-ref", "-m", msg, "-z", "--stdin"];
        note("git", &args);
        self.run_with_input(&args, text.as_bytes(), &[0])?;
        Ok(())
    }

    /// Every local branch and tag as (full ref, the object it's at).
    pub fn heads_and_tags(&self) -> Result<Vec<(String, String)>> {
        let out = self.run(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/tags",
        ])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.rsplit_once(' '))
            .map(|(r, sha)| (r.to_string(), sha.to_string()))
            .collect())
    }

    /// The object a full ref points at, without peeling tags.
    pub fn ref_object(&self, refname: &str) -> Result<Option<String>> {
        if !refname.starts_with("refs/") {
            return Ok(None);
        }
        Ok(self
            .run_ok(&["rev-parse", "-q", "--verify", refname])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|s| !s.is_empty()))
    }
}

/// How much of `git diff --raw --numstat -z` the raw records take.
fn raw_len(out: &[u8]) -> usize {
    let mut at = 0;
    while out.get(at) == Some(&b':') {
        let mut fields = out[at..].split(|b| *b == 0);
        let head = fields.next().unwrap_or_default();
        let two = head
            .rsplit(|b| *b == b' ')
            .next()
            .is_some_and(|s| matches!(s.first(), Some(b'R' | b'C')));
        at += head.len() + 1;
        for path in fields.take(if two { 2 } else { 1 }) {
            at += path.len() + 1;
        }
    }
    at.min(out.len())
}
