//! The working copy as git trees, so it can be put back exactly: tracked
//! files as they are on disk, what's staged, and new files. Everything is
//! read through an index of its own, so neither the person's index nor their
//! files change while Braid looks.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::ops::Outcome;
use crate::run::{Exec, Live, Output};
use crate::{Error, Repo, Result, split_z};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkTrees {
    /// Tracked files as they are on disk.
    pub disk: String,
    /// What's staged; None while files are in conflict.
    pub staged: Option<String>,
    /// Which index this was: a hash of its entries, conflicts included.
    pub mark: String,
}

/// Files with the tree that holds their content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Files {
    pub tree: String,
    pub paths: Vec<String>,
}

/// Every value of some config keys.
pub type Config = Vec<(String, Vec<String>)>;

/// An index file that's gone when this is.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("braid-index-{}-{n}", std::process::id())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Repo {
    fn on_index(&self, index: &Scratch, args: &[&str], input: Option<&[u8]>) -> Result<Output> {
        let path = index.0.display().to_string();
        let opts = Exec {
            input,
            env: &[("GIT_INDEX_FILE", &path)],
            ..Exec::default()
        };
        self.exec(args, opts)?.check(self, args)
    }

    /// A copy of the index with every tracked file as it is on disk.
    fn index_of_disk(&self) -> Result<Scratch> {
        let out = self.run(&["rev-parse", "--git-path", "index"])?;
        let real = self
            .root()
            .join(String::from_utf8_lossy(&out).trim_end_matches('\n'));
        let index = Scratch::new();
        if real.exists() {
            std::fs::copy(&real, &index.0)
                .map_err(|e| Error::Invalid(format!("Braid can't copy git's index: {e}")))?;
        }
        self.on_index(&index, &["add", "-u"], None)?;
        Ok(index)
    }

    /// The working copy now, new files left out.
    pub fn work_trees(&self) -> Result<WorkTrees> {
        let index = self.index_of_disk()?;
        let entries = self.run(&["ls-files", "-s", "-z"])?;
        Ok(WorkTrees {
            disk: self.on_index(&index, &["write-tree"], None)?.out(),
            staged: self
                .run_ok(&["write-tree"])?
                .map(|o| String::from_utf8_lossy(&o).trim().to_string()),
            mark: crate::diff::fnv(&String::from_utf8_lossy(&entries)),
        })
    }

    /// Points HEAD at a branch, or at a commit without one, and leaves the
    /// files and the index as they are.
    pub fn point_head(&self, branch: Option<&str>, sha: &str) -> Result<()> {
        match branch {
            Some(b) => {
                let full = format!("refs/heads/{b}");
                self.run(&["symbolic-ref", "-m", "braid undo", "HEAD", &full])?;
            }
            None => {
                self.run(&["update-ref", "--no-deref", "-m", "braid undo", "HEAD", sha])?;
            }
        }
        Ok(())
    }

    /// The files a stash changed, as it has them, against the ones on disk;
    /// `args` is the `git diff` to run. New files count on both sides.
    pub(crate) fn stash_against_disk(&self, index: u32, args: &[String]) -> Result<Vec<u8>> {
        let tip = self.commit_sha(&format!("stash@{{{index}}}"))?;
        let new = self.resolve(&format!("{tip}^3"))?;
        let base = format!("{tip}^1");
        let names = [
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &base,
            &tip,
            "--",
        ];
        let mut paths = split_z(&self.run(&names)?);
        if let Some(new) = &new {
            let list = ["ls-tree", "-r", "--name-only", "-z", new.as_str()];
            paths.extend(split_z(&self.run(&list)?));
        }
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let scratch = Scratch::new();
        let mut trees = vec!["read-tree", tip.as_str()];
        trees.extend(new.as_deref());
        self.on_index(&scratch, &trees, None)?;
        // Deleted in the stash, but there again: git diff looks only at
        // files its index has.
        let has = split_z(&self.on_index(&scratch, &["ls-files", "-z"], None)?.stdout);
        let back: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| !has.iter().any(|h| h == p) && self.on_disk(p))
            .collect();
        if !back.is_empty() {
            let mut add = vec!["--literal-pathspecs", "add", "--force", "-N", "--"];
            add.extend(back);
            self.on_index(&scratch, &add, None)?;
        }
        let mut diff: Vec<&str> = vec!["--literal-pathspecs"];
        diff.extend(args.iter().map(String::as_str));
        diff.push("--");
        diff.extend(paths.iter().map(String::as_str));
        Ok(self.on_index(&scratch, &diff, None)?.stdout)
    }

    /// Puts tracked files and the index back to `to`, whatever they are now:
    /// call it only when what's there now is known and kept. git refuses
    /// before it changes anything when a new file is in the way.
    pub fn restore_work(&self, to: &WorkTrees, live: Live<'_>) -> Result<()> {
        let staged = to
            .staged
            .as_deref()
            .ok_or_else(|| Error::Invalid("Files were in conflict then.".into()))?;
        let index = self.index_of_disk()?;
        let now = self.on_index(&index, &["write-tree"], None)?.out();
        // The files first: this checks every one before it writes any.
        self.on_index(&index, &["read-tree", "-m", "-u", &now, &to.disk], None)?;
        self.exec_checked(&["read-tree", staged], live)?;
        // Not an error when files differ from what's staged: they may.
        self.exec(&["update-index", "-q", "--refresh"], Exec::default())?;
        Ok(())
    }

    /// The new files: not tracked, not ignored. Other repos inside this one
    /// (named with a slash at the end) are left out: git never touches them.
    pub fn untracked(&self) -> Result<Vec<String>> {
        Ok(self
            .status()?
            .files
            .into_iter()
            .filter(|f| f.untracked() && !f.path.ends_with('/'))
            .map(|f| f.path)
            .collect())
    }

    /// Saves files as they are on disk (links and the executable bit too).
    pub fn save_files(&self, paths: Vec<String>) -> Result<Files> {
        let index = Scratch::new();
        let list = paths.join("\0");
        self.on_index(
            &index,
            &["update-index", "--add", "-z", "--stdin"],
            Some(list.as_bytes()),
        )?;
        let tree = self.on_index(&index, &["write-tree"], None)?.out();
        Ok(Files { tree, paths })
    }

    /// Writes saved files back to disk. Refuses to replace one that's there.
    pub fn put_files(&self, files: &Files) -> Result<()> {
        if let Some(p) = files.paths.iter().find(|p| self.on_disk(p)) {
            return Err(Error::Invalid(format!("There is another {p} now.")));
        }
        let index = Scratch::new();
        self.on_index(&index, &["read-tree", &files.tree], None)?;
        self.on_index(
            &index,
            &["checkout-index", "-z", "--stdin"],
            Some(files.paths.join("\0").as_bytes()),
        )?;
        Ok(())
    }

    /// Whether every one of these files is still as it was saved.
    pub fn files_are(&self, files: &Files) -> bool {
        files.paths.iter().all(|p| self.on_disk(p))
            && self
                .save_files(files.paths.clone())
                .is_ok_and(|now| now.tree == files.tree)
    }

    /// Whether git still has all of these objects.
    pub fn has_objects(&self, shas: &[&str]) -> bool {
        if shas.is_empty() {
            return true;
        }
        let list = shas.join("\n") + "\n";
        self.run_with_input(&["cat-file", "--batch-check"], list.as_bytes(), &[0])
            .is_ok_and(|out| !String::from_utf8_lossy(&out).contains(" missing"))
    }

    /// Whether something is at `path`, a dangling link included.
    pub fn on_disk(&self, path: &str) -> bool {
        self.root().join(path).symlink_metadata().is_ok()
    }

    /// Deletes files, and the folders that leaves empty.
    pub fn remove_files(&self, paths: &[String]) -> Result<()> {
        for p in paths {
            let full = self.root().join(p);
            std::fs::remove_file(&full)
                .map_err(|e| Error::Invalid(format!("Braid can't delete {p}: {e}")))?;
            let mut dir = full.parent();
            while let Some(d) = dir.filter(|d| *d != self.root()) {
                if std::fs::remove_dir(d).is_err() {
                    break;
                }
                dir = d.parent();
            }
        }
        Ok(())
    }

    // The stash list ---------------------------------------------------------

    /// Makes the stash list exactly `want` (commits with their messages,
    /// newest first), leaving the older entries both have as they are.
    pub fn stash_set(&self, want: &[(String, String)], live: Live<'_>) -> Result<Outcome> {
        let have = self.stash_pairs()?;
        let same = have
            .iter()
            .rev()
            .zip(want.iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let mut failed = None;
        for _ in same..have.len() {
            let drop = ["stash", "drop", "-q", "stash@{0}"];
            failed = failed.or(self.exec_checked(&drop, live).err());
        }
        // Even when a drop failed: a stash in the list twice beats one lost.
        for (sha, message) in want[..want.len() - same].iter().rev() {
            failed = failed.or(self.stash_store(sha, message, live).err());
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(Outcome {
                ok: true,
                ..Outcome::default()
            }),
        }
    }

    /// The stash list as (commit, message), newest first.
    pub fn stash_pairs(&self) -> Result<Vec<(String, String)>> {
        Ok(self
            .stash_list()?
            .into_iter()
            .map(|s| (s.sha, s.message))
            .collect())
    }

    // Config -----------------------------------------------------------------

    /// The repo's own config under these sections (`branch.`, `gitflow.`).
    pub fn local_config(&self, sections: &[&str]) -> Result<Config> {
        let out = self.run(&["config", "--local", "-z", "--list"])?;
        let mut all: Config = Vec::new();
        for entry in split_z(&out) {
            let (key, value) = entry.split_once('\n').unwrap_or((&entry, ""));
            if !sections.iter().any(|s| key.starts_with(s)) {
                continue;
            }
            match all.iter_mut().find(|(k, _)| k == key) {
                Some((_, values)) => values.push(value.to_string()),
                None => all.push((key.to_string(), vec![value.to_string()])),
            }
        }
        Ok(all)
    }

    /// Gives a key exactly these values; none removes it.
    pub fn set_config(&self, key: &str, values: &[String]) -> Result<()> {
        // 5: there was nothing to unset.
        let unset = ["config", "--local", "--unset-all", key];
        let out = self.exec(&unset, Exec::default())?;
        if out.code != 5 {
            out.check(self, &unset)?;
        }
        for v in values {
            self.exec_checked(&["config", "--local", "--add", key, v], Live::quiet())?;
        }
        Ok(())
    }
}
