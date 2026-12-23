//! Worktrees: list, add and remove linked checkouts, and the facts Braid
//! checks before removing one: uncommitted changes, and commits that no
//! other branch, tag or remote has.

use std::path::{Path, PathBuf};

use crate::{Error, Repo, Result, split_z};

/// One checkout of a repo, as `git worktree list` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// The checkout's top level, as git recorded it.
    pub path: PathBuf,
    /// None in a repo with no commits yet.
    pub head: Option<String>,
    /// The short branch name; None when HEAD is detached.
    pub branch: Option<String>,
    pub bare: bool,
    pub locked: bool,
    /// The folder is gone; `git worktree prune` would drop the entry.
    pub prunable: bool,
}

impl Repo {
    /// Every checkout of the repo, the main one first.
    pub fn worktrees(&self) -> Result<Vec<WorktreeEntry>> {
        let out = self.run(&["worktree", "list", "--porcelain", "-z"])?;
        parse_worktrees(&out)
    }

    /// Adds a checkout at `path` on a new branch `branch` starting at
    /// `base`. The branch tracks nothing, so a push never lands on the base.
    pub fn add_worktree(&self, path: &Path, branch: &str, base: &str) -> Result<()> {
        let path = utf8(path)?;
        self.run_noted(&[
            "worktree",
            "add",
            "--quiet",
            "--no-track",
            "-b",
            branch,
            "--",
            path,
            base,
        ])?;
        Ok(())
    }

    /// Adds a checkout at `path` of the local branch `branch`.
    pub fn add_worktree_on(&self, path: &Path, branch: &str) -> Result<()> {
        self.run_noted(&["worktree", "add", "--quiet", "--", utf8(path)?, branch])?;
        Ok(())
    }

    /// Adds a checkout at `path` on a new branch that tracks `remote`
    /// (`origin/feat`).
    pub fn add_worktree_tracking(&self, path: &Path, branch: &str, remote: &str) -> Result<()> {
        let path = utf8(path)?;
        self.run_noted(&[
            "worktree", "add", "--quiet", "--track", "-b", branch, "--", path, remote,
        ])?;
        Ok(())
    }

    /// Removes the checkout at `path`. Without `force` git refuses a
    /// checkout with changes; with it, changes and a lock are overridden.
    pub fn remove_worktree(&self, path: &Path, force: bool) -> Result<()> {
        let path = utf8(path)?;
        let mut args = vec!["worktree", "remove"];
        if force {
            // Twice: once for changes, once more for a locked checkout.
            args.extend(["--force", "--force"]);
        }
        args.extend(["--", path]);
        self.run_noted(&args)?;
        Ok(())
    }

    /// Drops the records of checkouts whose folders are gone.
    pub fn prune_worktrees(&self) -> Result<()> {
        self.run_noted(&["worktree", "prune"])?;
        Ok(())
    }

    /// Whether `refs/heads/<name>` exists.
    pub fn branch_exists(&self, name: &str) -> Result<bool> {
        let r = format!("refs/heads/{name}");
        Ok(self
            .run_ok(&["show-ref", "--verify", "--quiet", &r])?
            .is_some())
    }

    /// Deletes a local branch whatever it holds. Callers check first, with
    /// [`Repo::commits_only_on`], that nothing would be lost.
    pub fn delete_branch(&self, name: &str) -> Result<()> {
        self.run_noted(&["branch", "--quiet", "-D", "--", name])?;
        Ok(())
    }

    /// Paths with uncommitted changes in this checkout, untracked files
    /// that aren't ignored included. A rename counts once, by its new path.
    pub fn changed_paths(&self) -> Result<Vec<String>> {
        let out = self.run(&[
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=dirty",
        ])?;
        Ok(parse_status(&out))
    }

    /// How many commits `head` has that `base` doesn't (ahead) and the
    /// other way round (behind).
    pub fn ahead_behind(&self, base: &str, head: &str) -> Result<(u64, u64)> {
        let range = format!("{base}...{head}");
        let out = self.run(&["rev-list", "--left-right", "--count", &range, "--"])?;
        let text = String::from_utf8_lossy(&out);
        let mut parts = text.split_whitespace().map(str::parse::<u64>);
        match (parts.next(), parts.next()) {
            (Some(Ok(behind)), Some(Ok(ahead))) => Ok((ahead, behind)),
            _ => Err(Error::Unexpected(format!("rev-list --count: {text}"))),
        }
    }

    /// How many commits reachable from `revs` no branch, tag or remote has,
    /// leaving out the branch `own` (the one about to be deleted). These
    /// are the commits a removal would lose.
    pub fn commits_only_on(&self, revs: &[&str], own: Option<&str>) -> Result<u64> {
        if revs.is_empty() {
            return Ok(0);
        }
        let exclude = own.map(|b| format!("--exclude={b}"));
        let mut args = vec!["rev-list", "--count"];
        args.extend(revs);
        args.push("--not");
        if let Some(exclude) = &exclude {
            args.push(exclude);
        }
        args.extend(["--branches", "--tags", "--remotes", "--"]);
        let out = self.run(&args)?;
        let text = String::from_utf8_lossy(&out);
        text.trim()
            .parse()
            .map_err(|_| Error::Unexpected(format!("rev-list --count: {text}")))
    }
}

fn utf8(path: &Path) -> Result<&str> {
    path.to_str()
        .ok_or_else(|| Error::Unexpected(format!("{} is not UTF-8", path.display())))
}

/// Parses `git worktree list --porcelain -z`: one field per NUL, records
/// ended by an empty field.
pub fn parse_worktrees(bytes: &[u8]) -> Result<Vec<WorktreeEntry>> {
    let mut out = Vec::new();
    let mut current: Option<WorktreeEntry> = None;
    for field in bytes.split(|b| *b == 0) {
        let field = String::from_utf8_lossy(field);
        if field.is_empty() {
            out.extend(current.take());
            continue;
        }
        let (key, value) = field.split_once(' ').unwrap_or((&field, ""));
        if key == "worktree" {
            out.extend(current.take());
            current = Some(WorktreeEntry {
                path: PathBuf::from(value),
                head: None,
                branch: None,
                bare: false,
                locked: false,
                prunable: false,
            });
            continue;
        }
        let Some(entry) = current.as_mut() else {
            return Err(Error::Unexpected(format!("worktree list: {field}")));
        };
        match key {
            "HEAD" => {
                entry.head = Some(value.to_string()).filter(|s| !s.bytes().all(|b| b == b'0'))
            }
            "branch" => {
                entry.branch = Some(value.strip_prefix("refs/heads/").unwrap_or(value).into())
            }
            "bare" => entry.bare = true,
            "locked" => entry.locked = true,
            "prunable" => entry.prunable = true,
            // `detached` and anything a newer git adds.
            _ => {}
        }
    }
    out.extend(current);
    Ok(out)
}

/// Parses `git status --porcelain=v1 -z` into the changed paths. A rename
/// or copy record is followed by its old path, which is skipped.
pub fn parse_status(bytes: &[u8]) -> Vec<String> {
    let fields = split_z(bytes);
    let mut out = Vec::new();
    let mut fields = fields.into_iter();
    while let Some(record) = fields.next() {
        let Some(path) = record.get(3..) else {
            continue;
        };
        let code = record.as_bytes();
        if code[0] == b'R' || code[0] == b'C' || code[1] == b'R' || code[1] == b'C' {
            fields.next();
        }
        out.push(path.to_string());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_list_reads_main_linked_detached_locked_and_prunable() {
        let raw = b"worktree /code/web\0HEAD 1111111111111111111111111111111111111111\0branch refs/heads/main\0\0\
worktree /code/web.worktrees/fix cart\0HEAD 2222222222222222222222222222222222222222\0branch refs/heads/braid/fix-cart\0locked\0\0\
worktree /code/web.worktrees/probe\0HEAD 3333333333333333333333333333333333333333\0detached\0prunable gitdir file points to non-existent location\0\0";
        let list = parse_worktrees(raw).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].path, PathBuf::from("/code/web"));
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list[1].path, PathBuf::from("/code/web.worktrees/fix cart"));
        assert_eq!(list[1].branch.as_deref(), Some("braid/fix-cart"));
        assert!(list[1].locked && !list[1].prunable);
        assert_eq!(list[2].branch, None);
        assert!(list[2].prunable && !list[2].locked);
    }

    #[test]
    fn an_unborn_head_is_none() {
        let raw = b"worktree /r\0HEAD 0000000000000000000000000000000000000000\0branch refs/heads/main\0\0";
        let list = parse_worktrees(raw).unwrap();
        assert_eq!(list[0].head, None);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
    }

    #[test]
    fn status_counts_a_rename_once_and_keeps_spaces() {
        let raw = b" M src/a.ts\0R  new name.ts\0old name.ts\0?? notes/todo.md\0";
        assert_eq!(
            parse_status(raw),
            vec!["src/a.ts", "new name.ts", "notes/todo.md"]
        );
    }
}
