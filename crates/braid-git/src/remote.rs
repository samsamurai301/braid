//! Remotes and the network: managing remotes, fetch, pull, push, clone and
//! init. Network commands run only when called; git's own credential
//! helpers and SSH setup do the signing in, and `GIT_TERMINAL_PROMPT=0`
//! keeps a missing credential from hanging on a prompt nobody sees.

use std::path::{Path, PathBuf};

use crate::ops::Outcome;
use crate::run::Live;
use crate::{Error, Repo, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Force {
    No,
    /// `--force-with-lease`: only if the remote is where we last saw it.
    Lease,
    Force,
}

#[derive(Debug, Clone)]
pub struct PushOpts {
    pub remote: String,
    /// The local branch to push; None pushes only tags (with `tags`).
    pub branch: Option<String>,
    /// The name on the remote; defaults to the branch's own name.
    pub to: Option<String>,
    pub force: Force,
    pub tags: bool,
    pub set_upstream: bool,
}

fn plain(word: &str, what: &str) -> Result<()> {
    if word.is_empty() || word.starts_with('-') || word.contains(char::is_whitespace) {
        return Err(Error::Invalid(format!("{word} isn't a valid {what}.")));
    }
    Ok(())
}

impl Repo {
    fn check_remote(&self, name: &str) -> Result<()> {
        plain(name, "remote name")?;
        let names = self.run(&["remote"])?;
        if !String::from_utf8_lossy(&names).lines().any(|l| l == name) {
            return Err(Error::Invalid(format!("There is no remote {name}.")));
        }
        Ok(())
    }

    pub fn remote_add(&self, name: &str, url: &str, live: Live<'_>) -> Result<Outcome> {
        plain(name, "remote name")?;
        plain(url, "URL")?;
        let check = format!("refs/remotes/{name}/x");
        if self.run_ok(&["check-ref-format", &check])?.is_none() {
            return Err(Error::Invalid(format!("{name} isn't a valid remote name.")));
        }
        let out = self.exec_checked(&["remote", "add", name, url], live)?;
        self.outcome(out.text)
    }

    pub fn remote_edit(
        &self,
        name: &str,
        new_name: Option<&str>,
        url: Option<&str>,
        push_url: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_remote(name)?;
        let mut text = String::new();
        if let Some(u) = url {
            plain(u, "URL")?;
            text.push_str(
                &self
                    .exec_checked(&["remote", "set-url", name, u], live)?
                    .text,
            );
        }
        if let Some(u) = push_url {
            plain(u, "URL")?;
            text.push_str(
                &self
                    .exec_checked(&["remote", "set-url", "--push", name, u], live)?
                    .text,
            );
        }
        if let Some(n) = new_name.filter(|n| *n != name) {
            plain(n, "remote name")?;
            text.push_str(
                &self
                    .exec_checked(&["remote", "rename", name, n], live)?
                    .text,
            );
        }
        self.outcome(text)
    }

    pub fn remote_remove(&self, name: &str, live: Live<'_>) -> Result<Outcome> {
        self.check_remote(name)?;
        let out = self.exec_checked(&["remote", "remove", name], live)?;
        self.outcome(out.text)
    }

    /// Fetches one remote, or all of them.
    pub fn fetch(
        &self,
        remote: Option<&str>,
        prune: bool,
        tags: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let mut args = vec!["fetch", "--progress"];
        if prune {
            args.push("--prune");
        }
        if tags {
            args.push("--tags");
        }
        match remote {
            Some(r) => {
                self.check_remote(r)?;
                args.push(r);
            }
            None => args.push("--all"),
        }
        let out = self.exec_checked(&args, live)?;
        self.outcome(out.text)
    }

    /// Pulls the current branch's upstream (or `remote`/`branch`) by merge
    /// or rebase.
    pub fn pull(
        &self,
        remote: Option<&str>,
        branch: Option<&str>,
        rebase: bool,
        autostash: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let mut args = vec!["pull", "--progress", "--no-edit"];
        args.push(if rebase { "--rebase" } else { "--no-rebase" });
        if autostash {
            args.push("--autostash");
        }
        if let Some(r) = remote {
            self.check_remote(r)?;
            args.push(r);
            if let Some(b) = branch {
                plain(b, "branch name")?;
                args.push(b);
            }
        }
        let out = self.write(&args, None, live)?;
        if out.cancelled {
            return Err(Error::Cancelled);
        }
        let conflicts: Vec<String> = self
            .status()?
            .files
            .into_iter()
            .filter(|f| f.conflict.is_some())
            .map(|f| f.path)
            .collect();
        if out.code != 0 && conflicts.is_empty() && self.op_state()?.is_none() {
            return Err(Error::Failed {
                repo: self.root().to_path_buf(),
                args: args.join(" "),
                stderr: out.text.trim().to_string(),
            });
        }
        Ok(Outcome {
            ok: out.code == 0,
            output: out.text,
            conflicts,
            sha: self.head()?.sha,
        })
    }

    pub fn push(&self, opts: &PushOpts, live: Live<'_>) -> Result<Outcome> {
        self.check_remote(&opts.remote)?;
        let mut args: Vec<String> = vec!["push".into(), "--progress".into()];
        match opts.force {
            Force::No => {}
            Force::Lease => args.push("--force-with-lease".into()),
            Force::Force => args.push("--force".into()),
        }
        if opts.set_upstream {
            args.push("--set-upstream".into());
        }
        if opts.tags {
            args.push("--tags".into());
        }
        args.push(opts.remote.clone());
        if let Some(b) = &opts.branch {
            self.check_branch_name(b)?;
            let to = opts.to.as_deref().unwrap_or(b);
            self.check_branch_name(to)?;
            args.push(format!("refs/heads/{b}:refs/heads/{to}"));
        } else if !opts.tags {
            return Err(Error::Invalid("Choose a branch or tags to push.".into()));
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.exec_checked(&argv, live)?;
        self.outcome(out.text)
    }

    /// Pushes tags by name.
    pub fn push_tags(&self, remote: &str, names: &[String], live: Live<'_>) -> Result<Outcome> {
        self.check_remote(remote)?;
        if names.is_empty() {
            return Err(Error::Invalid("No tag named.".into()));
        }
        let refs: Vec<String> = names
            .iter()
            .map(|n| {
                plain(n, "tag name")?;
                Ok(format!("refs/tags/{n}"))
            })
            .collect::<Result<_>>()?;
        let mut args = vec!["push", "--progress", remote];
        args.extend(refs.iter().map(String::as_str));
        let out = self.exec_checked(&args, live)?;
        self.outcome(out.text)
    }

    /// Deletes branches or tags on a remote.
    pub fn delete_remote_refs(
        &self,
        remote: &str,
        refs: &[String],
        tags: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_remote(remote)?;
        if refs.is_empty() {
            return Err(Error::Invalid("Nothing named.".into()));
        }
        let full: Vec<String> = refs
            .iter()
            .map(|r| {
                plain(r, "name")?;
                Ok(if tags {
                    format!(":refs/tags/{r}")
                } else {
                    format!(":refs/heads/{r}")
                })
            })
            .collect::<Result<_>>()?;
        let mut args = vec!["push", "--progress", remote];
        args.extend(full.iter().map(String::as_str));
        let out = self.exec_checked(&args, live)?;
        self.outcome(out.text)
    }

    /// Checks a remote answers, without changing anything.
    pub fn remote_test(&self, remote: &str, live: Live<'_>) -> Result<Outcome> {
        self.check_remote(remote)?;
        let out = self.exec_checked(&["ls-remote", "--heads", remote], live)?;
        self.outcome(String::new()).map(|mut o| {
            o.output = format!(
                "{} branches",
                String::from_utf8_lossy(&out.stdout).lines().count()
            );
            o
        })
    }

    fn outcome(&self, text: String) -> Result<Outcome> {
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }
}

/// Clones `url` into a new folder `name` inside `into`, returning its path.
pub fn clone(url: &str, into: &Path, name: Option<&str>, live: Live<'_>) -> Result<PathBuf> {
    plain(url, "URL")?;
    if !into.is_dir() {
        return Err(Error::Invalid(format!(
            "{} isn't a folder.",
            into.display()
        )));
    }
    let name = match name {
        Some(n) => n.to_string(),
        None => default_name(url).ok_or_else(|| Error::Invalid("Name the new folder.".into()))?,
    };
    if name.is_empty() || name.starts_with('-') || name.contains('/') || name == "." || name == ".."
    {
        return Err(Error::Invalid(format!("{name} isn't a valid folder name.")));
    }
    let dest = into.join(&name);
    if dest.exists() {
        return Err(Error::Invalid(format!(
            "{} already exists.",
            dest.display()
        )));
    }
    let here = Repo::at(into);
    here.exec_checked(&["clone", "--progress", "--", url, &name], live)?;
    Ok(dest)
}

/// Makes a new repo at `path` (creating the folder).
pub fn init(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path).map_err(|e| Error::Invalid(e.to_string()))?;
    Repo::at(path).exec_checked(&["init", "-q"], Live::quiet())?;
    Ok(())
}

/// The folder name git would pick for a clone: the URL's last part
/// without `.git`.
pub fn default_name(url: &str) -> Option<String> {
    let trimmed = url.trim_end_matches('/').trim_end_matches(".git");
    let last = trimmed.rsplit(['/', ':']).next()?;
    Some(last.to_string()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_names_follow_git() {
        assert_eq!(
            default_name("https://github.com/a/braid.git").as_deref(),
            Some("braid")
        );
        assert_eq!(
            default_name("git@github.com:a/braid").as_deref(),
            Some("braid")
        );
        assert_eq!(default_name("/srv/repos/x.git/").as_deref(), Some("x"));
    }

    #[test]
    fn options_are_never_names() {
        assert!(plain("--upload-pack=evil", "URL").is_err());
        assert!(plain("origin", "remote name").is_ok());
    }
}
