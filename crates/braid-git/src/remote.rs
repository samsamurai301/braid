//! Remotes and the network: managing remotes, fetch, pull, push, clone and
//! init. Network commands run only when called; git's own credential
//! helpers and SSH setup do the signing in, and `GIT_TERMINAL_PROMPT=0`
//! keeps a missing credential from hanging on a prompt nobody sees.

use std::path::{Path, PathBuf};

use crate::ops::Outcome;
use crate::refs::RemoteBranch;
use crate::run::{Exec, Live};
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

/// One of several branches to push.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct BranchPush {
    pub branch: String,
    pub remote: String,
    /// Its name there.
    pub to: String,
    /// Track it afterwards.
    #[serde(default)]
    pub track: bool,
}

/// What a porcelain push line means: `<refs>\t[rejected] (fetch first)`.
fn why_refused(rest: &str) -> String {
    let said = rest.split('\t').next_back().unwrap_or(rest);
    if said.contains("(fetch first)") || said.contains("(non-fast-forward)") {
        return "it has commits this one doesn't. Pull first, then push again".into();
    }
    match said.split_once('(') {
        Some((_, reason)) => reason.trim_end_matches(')').to_string(),
        None => said.to_string(),
    }
}

fn plain(word: &str, what: &str) -> Result<()> {
    if word.is_empty() || word.starts_with('-') || word.contains(char::is_whitespace) {
        return Err(Error::Invalid(format!("{word} isn't a valid {what}.")));
    }
    Ok(())
}

impl Repo {
    pub(crate) fn check_remote(&self, name: &str) -> Result<()> {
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

    pub fn has_remotes(&self) -> Result<bool> {
        Ok(!self.run(&["remote"])?.is_empty())
    }

    /// Fetches every remote as one repo of many: without progress lines,
    /// which would read as another repo's.
    pub fn fetch_plainly(&self, prune: bool, live: Live<'_>) -> Result<()> {
        let mut args = vec!["fetch", "--all"];
        if prune {
            args.push("--prune");
        }
        self.exec_checked(&args, live)?;
        Ok(())
    }

    /// Fetches every remote with nobody waiting for it: it never asks for a
    /// password, prunes only when git's own config says so, and leaves
    /// `FETCH_HEAD` to the person's last fetch. True when a ref moved.
    pub fn fetch_unasked(&self, live: Live<'_>) -> Result<bool> {
        let refs = || self.run_ok(&["show-ref"]);
        let ssh = self.ssh_that_never_asks()?;
        let mut env = vec![
            ("GIT_ASKPASS", ""),
            ("SSH_ASKPASS", ""),
            ("SSH_ASKPASS_REQUIRE", "never"),
            ("GCM_INTERACTIVE", "never"),
        ];
        if let Some(ssh) = &ssh {
            env.push(("GIT_SSH_COMMAND", ssh));
        }
        let args = ["fetch", "--all", "--no-write-fetch-head"];
        let before = refs()?;
        let opts = Exec {
            env: &env,
            live,
            ..Exec::default()
        };
        self.exec(&args, opts)?.check(self, &args)?;
        Ok(refs()? != before)
    }

    /// The person's own ssh command, told not to ask for anything. None
    /// when it's a program that may not know ssh's options.
    fn ssh_that_never_asks(&self) -> Result<Option<String>> {
        let own = match std::env::var("GIT_SSH_COMMAND") {
            Ok(own) => Some(own),
            Err(_) => self.config("core.sshCommand")?,
        };
        let ssh = match own.filter(|c| !c.trim().is_empty()) {
            Some(own) => own,
            None if std::env::var_os("GIT_SSH").is_some() => return Ok(None),
            None => "ssh".to_string(),
        };
        let program = ssh.split_whitespace().next().unwrap_or_default();
        let known = Path::new(program).file_name().is_some_and(|n| n == "ssh");
        Ok(known.then(|| format!("{ssh} -o BatchMode=yes")))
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

    /// Pushes branches, each to its own place, never forced. When a remote
    /// refuses some, the others have gone and the error says which.
    pub fn push_branches(&self, pushes: &[BranchPush], live: Live<'_>) -> Result<Outcome> {
        if pushes.is_empty() {
            return Err(Error::Invalid("No branch named.".into()));
        }
        for p in pushes {
            self.check_remote(&p.remote)?;
            self.check_branch_name(&p.branch)?;
            self.check_branch_name(&p.to)?;
        }
        // git takes one remote at a time, and --set-upstream for all it's
        // given or none.
        let mut groups: Vec<(&str, bool)> = Vec::new();
        for p in pushes {
            if !groups.contains(&(&p.remote, p.track)) {
                groups.push((&p.remote, p.track));
            }
        }
        let (mut text, mut went, mut refused) = (String::new(), Vec::new(), Vec::new());
        for (remote, track) in groups {
            let these: Vec<&BranchPush> = pushes
                .iter()
                .filter(|p| p.remote == remote && p.track == track)
                .collect();
            let mut args: Vec<String> =
                vec!["push".into(), "--progress".into(), "--porcelain".into()];
            if track {
                args.push("--set-upstream".into());
            }
            args.push(remote.to_string());
            args.extend(
                these
                    .iter()
                    .map(|p| format!("refs/heads/{}:refs/heads/{}", p.branch, p.to)),
            );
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
            text.push_str(&out.text);
            let answer = String::from_utf8_lossy(&out.stdout).into_owned();
            for p in these {
                let spec = format!("refs/heads/{}:refs/heads/{}", p.branch, p.to);
                let line = answer.lines().find_map(|l| {
                    l.split_once('\t')
                        .filter(|(_, r)| r.split('\t').next() == Some(&spec))
                });
                match line {
                    Some((flag, _)) if flag != "!" => went.push(p.branch.as_str()),
                    Some((_, rest)) => refused.push(format!(
                        "{remote}/{} didn't take {}: {}.",
                        p.to,
                        p.branch,
                        why_refused(rest)
                    )),
                    None => refused.push(format!(
                        "{} didn't get to {remote}: {}",
                        p.branch,
                        out.text.trim()
                    )),
                }
            }
        }
        if !refused.is_empty() {
            let sent = if went.is_empty() {
                String::new()
            } else {
                format!("Pushed {}. ", went.join(", "))
            };
            return Err(Error::Invalid(format!("{sent}{}", refused.join(" "))));
        }
        self.outcome(text)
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

    /// Deletes tags on a remote. One it doesn't have stops nothing.
    pub fn delete_remote_tags(
        &self,
        remote: &str,
        names: &[String],
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_remote(remote)?;
        if names.is_empty() {
            return Err(Error::Invalid("No tag named.".into()));
        }
        let mut args = vec!["push".to_string(), "--progress".into(), remote.to_string()];
        for n in names {
            plain(n, "tag name")?;
            args.push(format!(":refs/tags/{n}"));
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.exec_checked(&argv, live)?;
        self.outcome(out.text)
    }

    /// Deletes branches on a remote: all of them, or none when one has
    /// changed since the last fetch.
    pub fn delete_remote_branches(
        &self,
        remote: &str,
        names: &[String],
        live: Live<'_>,
    ) -> Result<Outcome> {
        if names.is_empty() {
            return Err(Error::Invalid("No branch named.".into()));
        }
        let known = self.remote_branches()?;
        let mut refs = Vec::new();
        for n in names {
            let Some(b) = known.iter().find(|b| b.remote == remote && b.name == *n) else {
                return Err(Error::Invalid(format!("There is no {remote}/{n}.")));
            };
            refs.push((b.name.clone(), Some(b.sha.clone()), None));
        }
        let text = self.push_seen(remote, &refs, live)?;
        self.outcome(text)
    }

    /// Renames a branch here and `there`, the branch on a remote it tracks
    /// (`origin/feat`). That one keeps its commits: what isn't pushed yet
    /// stays unpushed. The remote goes first, so when it refuses nothing has
    /// changed here either.
    pub fn branch_rename_both(
        &self,
        from: &str,
        to: &str,
        there: &str,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.can_rename(from, to)?;
        let copy = self
            .copies(&[from.to_string()], &[there.to_string()])?
            .remove(0);
        if copy.name == to {
            return self.branch_rename(from, to, live);
        }
        let new = format!("{}/{to}", copy.remote);
        if self.remote_branches()?.iter().any(|b| b.full == new) {
            return Err(Error::Invalid(format!("There is a {new} already.")));
        }
        let mut text = self.push_seen(
            &copy.remote,
            &[
                (to.to_string(), None, Some(copy.sha.clone())),
                (copy.name.clone(), Some(copy.sha.clone()), None),
            ],
            live,
        )?;
        let done = self.branch_rename(from, to, live)?;
        self.set_config(&format!("branch.{to}.merge"), &[format!("refs/heads/{to}")])?;
        text.push_str(&done.output);
        self.outcome(text)
    }

    /// Deletes branches here and the ones they track on remotes (`there`,
    /// as `origin/feat`): the remotes' first, so when one refuses the
    /// branches here stay.
    pub fn branch_delete_both(
        &self,
        names: &[String],
        there: &[String],
        force: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let copies = self.copies(names, there)?;
        self.can_delete(names, there, force)?;
        let mut text = String::new();
        let mut gone: Vec<&str> = Vec::new();
        let mut remotes: Vec<&str> = copies.iter().map(|c| c.remote.as_str()).collect();
        remotes.dedup();
        for remote in remotes {
            let of: Vec<_> = copies.iter().filter(|c| c.remote == remote).collect();
            let refs: Vec<_> = of
                .iter()
                .map(|c| (c.name.clone(), Some(c.sha.clone()), None))
                .collect();
            match self.push_seen(remote, &refs, live) {
                Ok(t) => text.push_str(&t),
                Err(e) if gone.is_empty() => return Err(e),
                Err(e) => {
                    return Err(Error::Invalid(format!(
                        "Deleted {}, and nothing else: {e}",
                        gone.join(", ")
                    )));
                }
            }
            gone.extend(of.iter().map(|c| c.full.as_str()));
        }
        text.push_str(&self.delete_branches(names, live)?.output);
        self.outcome(text)
    }

    pub fn remote_branches(&self) -> Result<Vec<RemoteBranch>> {
        Ok(self
            .remotes()?
            .into_iter()
            .flat_map(|r| r.branches)
            .collect())
    }

    /// The remote branches `there`, by remote. Each must be what one of the
    /// branches `names` tracks and no other branch does: someone working on
    /// main never means origin/main by "its copy" of a branch made from it.
    fn copies(&self, names: &[String], there: &[String]) -> Result<Vec<RemoteBranch>> {
        let (branches, on_remotes) = (self.branches()?, self.remote_branches()?);
        let mut found = Vec::new();
        for full in there {
            let tracking = |stays: bool| {
                branches
                    .iter()
                    .find(|b| b.upstream.as_ref() == Some(full) && names.contains(&b.name) != stays)
            };
            if tracking(false).is_none() {
                return Err(Error::Invalid(format!(
                    "{} doesn't track {full} any more.",
                    names.join(", ")
                )));
            }
            if let Some(b) = tracking(true) {
                return Err(Error::Invalid(format!(
                    "{} tracks {full} too, so it stays. Nothing was changed.",
                    b.name
                )));
            }
            let Some(copy) = on_remotes.iter().find(|b| b.full == *full) else {
                return Err(Error::Invalid(format!("There is no {full}.")));
            };
            found.push(copy.clone());
        }
        found.sort_by(|a, b| (&a.remote, &a.name).cmp(&(&b.remote, &b.name)));
        Ok(found)
    }

    /// Moves, makes and deletes branches on a remote, each `(name, where it
    /// was at the last fetch, where it goes)`: all of them, or none when one
    /// has changed since. A remote that can't promise that does them one by
    /// one, in this order, up to the first it refuses.
    fn push_seen(
        &self,
        remote: &str,
        refs: &[(String, Option<String>, Option<String>)],
        live: Live<'_>,
    ) -> Result<String> {
        self.check_remote(remote)?;
        for (name, ..) in refs {
            self.check_branch_name(name)?;
        }
        let push = |refs: &[(String, Option<String>, Option<String>)], atomic: bool| {
            let mut args: Vec<String> = vec!["push".into(), "--progress".into()];
            if atomic {
                args.push("--atomic".into());
            }
            for (name, seen, _) in refs {
                let seen = seen.as_deref().unwrap_or("");
                args.push(format!("--force-with-lease=refs/heads/{name}:{seen}"));
            }
            args.push(remote.to_string());
            for (name, _, to) in refs {
                args.push(format!("{}:refs/heads/{name}", to.as_deref().unwrap_or("")));
            }
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            self.exec(
                &argv,
                Exec {
                    live,
                    ..Exec::default()
                },
            )
        };
        let mut out = push(refs, true)?;
        if out.code != 0 && out.text.contains("does not support --atomic") {
            for one in refs {
                out = push(std::slice::from_ref(one), false)?;
                if out.code != 0 {
                    break;
                }
            }
        }
        if out.code != 0 && out.text.contains("(stale info)") {
            let moved: Vec<String> = refs
                .iter()
                .map(|(n, ..)| n)
                .filter(|n| {
                    out.text
                        .lines()
                        .any(|l| l.contains("(stale info)") && l.contains(n.as_str()))
                })
                .map(|n| format!("{remote}/{n}"))
                .collect();
            return Err(Error::Invalid(format!(
                "{} changed since the last fetch. Fetch to see what's new there, then try again.",
                moved.join(", ")
            )));
        }
        Ok(out.check(self, &["push", remote])?.text)
    }

    /// Checks a remote answers, without changing anything.
    pub fn remote_test(&self, remote: &str, live: Live<'_>) -> Result<usize> {
        self.check_remote(remote)?;
        self.branches_at(remote, live)
    }

    /// [`Repo::remote_test`] for a URL that may not be a remote's yet.
    pub fn url_test(&self, url: &str, live: Live<'_>) -> Result<usize> {
        plain(url, "URL")?;
        self.branches_at(url, live)
    }

    fn branches_at(&self, remote: &str, live: Live<'_>) -> Result<usize> {
        let out = self.exec_checked(&["ls-remote", "--heads", remote], live)?;
        Ok(String::from_utf8_lossy(&out.stdout).lines().count())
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

/// The new folder a clone of `url` goes to: `name`, or the one git would
/// pick, inside `into`.
pub fn clone_folder(url: &str, into: &Path, name: Option<&str>) -> Result<PathBuf> {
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
    Ok(dest)
}

/// Clones `url` into a new folder `name` inside `into`, returning its path.
pub fn clone(url: &str, into: &Path, name: Option<&str>, live: Live<'_>) -> Result<PathBuf> {
    let dest = clone_folder(url, into, name)?;
    let to = dest.file_name().unwrap_or_default().to_string_lossy();
    Repo::at(into).exec_checked(&["clone", "--progress", "--", url, &to], live)?;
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
