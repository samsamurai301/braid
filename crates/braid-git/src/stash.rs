//! Stashing the files a person picked. `git stash push -- <paths>` also
//! puts everything that is staged in the stash, and stops halfway when a
//! picked file is a staged deletion or half of a rename, so the stash is put
//! together here: the same three commits git makes, from copies of the
//! index, stored with `git stash store`. The files change only once it is
//! stored.

use std::collections::HashSet;
use std::path::Path;

use crate::diff::IndexCopy;
use crate::ops::{Outcome, StashOpts};
use crate::run::{Exec, Live, Output};
use crate::{Error, Repo, Result, split_z};

/// The picked files by what has to happen to them.
#[derive(Default)]
struct Picked {
    tracked: Vec<String>,
    untracked: Vec<String>,
}

impl Repo {
    /// Stashes the changes of `opts.paths` and no others: staged, unstaged
    /// and new files, a renamed file with its old name.
    pub(crate) fn stash_picked(&self, opts: &StashOpts, live: Live<'_>) -> Result<Outcome> {
        let head = self.head()?;
        let Some(sha) = head.sha.clone() else {
            return Err(Error::Invalid(
                "Commit once first: a stash needs a commit to go back to.".into(),
            ));
        };
        let files = self.status()?.files;
        if files.iter().any(|f| f.conflict.is_some()) {
            return Err(Error::Invalid(
                "Resolve the conflicts first: git can't stash while there are any.".into(),
            ));
        }
        let is_picked = |path: &str| {
            opts.paths.iter().any(|p| {
                path.strip_prefix(p.trim_end_matches('/'))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        let mut picked = Picked::default();
        let mut others = Vec::new();
        for f in &files {
            let renamed = f.orig.as_ref().filter(|_| f.index == 'R');
            if f.untracked() {
                if is_picked(&f.path) {
                    picked.untracked.push(f.path.clone());
                }
            } else if is_picked(&f.path) && !f.submodule {
                picked.tracked.push(f.path.clone());
                picked.tracked.extend(renamed.cloned());
            } else if f.index != '.' {
                others.push(f.path.as_str());
                others.extend(renamed.map(String::as_str));
            }
        }
        // Deleted in the index and there again on disk: one file, not two.
        let tracked: HashSet<&String> = picked.tracked.iter().collect();
        picked.untracked.retain(|p| !tracked.contains(p));
        if picked.tracked.is_empty() && picked.untracked.is_empty() {
            return Err(Error::Invalid(
                "Nothing to stash: these files have no changes.".into(),
            ));
        }

        let on = head.branch.as_deref().unwrap_or("(no branch)");
        let subject = self.run(&["log", "-1", "--no-show-signature", "--format=%h %s", &sha])?;
        let at = format!("{on}: {}", String::from_utf8_lossy(&subject).trim());
        let message = match opts.message.as_deref().map(str::trim) {
            Some(m) if !m.is_empty() => format!("On {on}: {m}"),
            _ => format!("WIP on {at}"),
        };

        // What is staged, then what is on disk on top of it.
        let copy = IndexCopy::new(&self.git_dir()?.join("index"))?;
        if !others.is_empty() {
            let mut unstage = vec!["reset", "-q", "HEAD", "--"];
            unstage.extend(&others);
            self.in_index(&copy, &unstage)?;
        }
        let staged = self.tree_of(&copy)?;
        let known: HashSet<String> = {
            let mut ls = vec!["ls-files", "-z", "--"];
            ls.extend(picked.tracked.iter().map(String::as_str));
            split_z(&self.in_index(&copy, &ls)?.stdout)
                .into_iter()
                .collect()
        };
        let there: Vec<&str> = picked
            .tracked
            .iter()
            .filter(|p| known.contains(*p) || self.root().join(p).symlink_metadata().is_ok())
            .map(String::as_str)
            .collect();
        if !there.is_empty() {
            let mut add = vec!["add", "-A", "-f", "--"];
            add.extend(&there);
            self.in_index(&copy, &add)?;
        }
        let disk = self.tree_of(&copy)?;

        let index_commit = self.commit_tree(&staged, &[&sha], &format!("index on {at}"))?;
        let mut parents = vec![sha.as_str(), index_commit.as_str()];
        let new_files;
        if !picked.untracked.is_empty() {
            let empty = IndexCopy::new(Path::new(""))?;
            let mut add = vec!["add", "-f", "--"];
            add.extend(picked.untracked.iter().map(String::as_str));
            self.in_index(&empty, &add)?;
            let tree = self.tree_of(&empty)?;
            new_files = self.commit_tree(&tree, &[], &format!("untracked files on {at}"))?;
            parents.push(&new_files);
        }
        let stash = self.commit_tree(&disk, &parents, &message)?;
        let store = ["stash", "store", "-m", &message, &stash];
        self.exec_checked(&store, live)?;

        self.put_back(&picked, &sha, opts.keep_index)
            .map_err(|e| {
                Error::Invalid(format!(
                    "The stash is made and has all the changes, but Braid couldn't take them out of your files: {e}"
                ))
            })?;
        Ok(Outcome {
            ok: true,
            output: format!("Saved {message}"),
            conflicts: Vec::new(),
            sha: Some(sha),
        })
    }

    /// The index as it is now with a stash's staged changes on top, as a
    /// tree, when other changes are staged. `git stash apply --index` can't
    /// do that: it unstages those and then stops halfway.
    pub(crate) fn staged_beside(&self, entry: &str) -> Result<Option<String>> {
        let clean = ["diff", "--cached", "--quiet", "HEAD"];
        if self.run_ok(&clean)?.is_some() {
            return Ok(None);
        }
        let (from, to) = (format!("{entry}^1"), format!("{entry}^2"));
        let staged = self.run(&["diff-tree", "-p", "--binary", "--full-index", &from, &to])?;
        let copy = IndexCopy::new(&self.git_dir()?.join("index"))?;
        if !staged.is_empty() {
            let file = copy.0.display().to_string();
            let exec = Exec {
                input: Some(&staged),
                env: &[("GIT_INDEX_FILE", file.as_str())],
                ..Exec::default()
            };
            let args = ["apply", "--cached", "--whitespace=nowarn", "-"];
            if !self.exec(&args, exec)?.ok() {
                return Err(Error::Invalid(
                    "What was staged in this stash doesn't fit with what is staged now. Apply it without restoring what was staged.".into(),
                ));
            }
        }
        self.tree_of(&copy).map(Some)
    }

    /// Takes the picked changes out of the files, now that they're stashed.
    fn put_back(&self, picked: &Picked, head: &str, keep_index: bool) -> Result<()> {
        let paths = |args: &[&'static str], list: &[String]| -> Result<Vec<u8>> {
            if list.is_empty() {
                return Ok(Vec::new());
            }
            let mut argv = args.to_vec();
            argv.push("--");
            argv.extend(list.iter().map(String::as_str));
            Ok(self.exec_checked(&argv, Live::quiet())?.stdout)
        };
        if keep_index {
            let staged = split_z(&paths(&["ls-files", "-z"], &picked.tracked)?);
            paths(&["restore", "--worktree"], &staged)?;
        } else {
            let mut ls = vec!["ls-tree", "-r", "-z", "--name-only", head, "--"];
            ls.extend(picked.tracked.iter().map(String::as_str));
            let old: HashSet<String> = split_z(&self.run(&ls)?).into_iter().collect();
            let (old, new): (Vec<String>, Vec<String>) = picked
                .tracked
                .iter()
                .cloned()
                .partition(|p| old.contains(p));
            paths(&["rm", "-q", "-f", "--ignore-unmatch"], &new)?;
            paths(
                &["restore", "--source=HEAD", "--staged", "--worktree"],
                &old,
            )?;
        }
        paths(&["clean", "-q", "-f"], &picked.untracked)?;
        Ok(())
    }

    fn in_index(&self, index: &IndexCopy, args: &[&str]) -> Result<Output> {
        let file = index.0.display().to_string();
        let exec = Exec {
            env: &[("GIT_INDEX_FILE", file.as_str())],
            ..Exec::default()
        };
        self.exec(args, exec)?.check(self, args)
    }

    fn tree_of(&self, index: &IndexCopy) -> Result<String> {
        let out = self.in_index(index, &["write-tree"])?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn commit_tree(&self, tree: &str, parents: &[&str], message: &str) -> Result<String> {
        let mut args = vec!["commit-tree", tree, "-m", message];
        for p in parents {
            args.extend(["-p", p]);
        }
        let out = self.exec_checked(&args, Live::quiet())?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}
