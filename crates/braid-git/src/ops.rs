//! Writes: staging, commits, checkout, branches, tags, merge, cherry-pick,
//! revert, reset, stashes, the controls of an operation in progress,
//! conflicts and bisect. Every one runs git itself; nothing here edits the
//! repo's files behind git's back except a resolved file's content.
//!
//! Names are checked with `git check-ref-format`, revisions are resolved to
//! SHAs first, and paths always follow `--`, so nothing a person types can
//! become an option.

use serde::Serialize;

use crate::diff::{DiffOpts, DiffSpec, Direction, partial_patch};
use crate::run::{Exec, Live, Output};
use crate::{Error, Repo, Result};

/// Settings every write gets: no editor ever opens.
const NO_EDITOR: [(&str, &str); 2] = [("GIT_EDITOR", "true"), ("GIT_MERGE_AUTOEDIT", "no")];

/// How a write ended.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    /// False when it stopped on conflicts.
    pub ok: bool,
    /// Everything git printed.
    pub output: String,
    pub conflicts: Vec<String>,
    /// The new HEAD, when it moved.
    pub sha: Option<String>,
}

/// Which side a selection of lines comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinesFrom {
    Work,
    Index,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinesAction {
    Stage,
    Unstage,
    Discard,
}

/// A selection of lines in one file's diff.
#[derive(Debug, Clone, Copy)]
pub struct LinesRequest<'a> {
    pub path: &'a str,
    pub from: LinesFrom,
    pub action: LinesAction,
    /// The `key` of the diff the selection was made on.
    pub key: &'a str,
    /// `[hunk, line]` indexes into that diff.
    pub chosen: &'a [(usize, usize)],
    /// The context lines that diff had.
    pub context: u32,
}

#[derive(Debug, Clone, Default)]
pub struct CommitOpts {
    pub message: String,
    pub amend: bool,
    pub signoff: bool,
    /// `Some(true)` signs, `Some(false)` never signs, `None` follows
    /// `commit.gpgsign`.
    pub sign: Option<bool>,
    pub no_verify: bool,
    pub allow_empty: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastForward {
    /// Fast-forward when possible, else a merge commit.
    Auto,
    /// Always a merge commit.
    Never,
    /// Fast-forward or refuse.
    Only,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetMode {
    Soft,
    Mixed,
    Hard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpAction {
    Continue,
    Skip,
    Abort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Ours,
    Theirs,
}

/// One conflicted file, as the three-way resolver needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictSides {
    pub path: String,
    pub kind: String,
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    /// The file on disk, with conflict markers.
    pub merged: Option<String>,
    /// The same conflicts with the base's lines in each, whatever
    /// `merge.conflictStyle` says. Git can't split conflicts as finely
    /// this way, so one here can cover several in `merged`.
    pub diff3: Option<String>,
    /// Not text Braid can merge by line (binary, or not UTF-8): the texts
    /// above are left out, and one side is kept whole.
    pub binary: bool,
    /// Whether each side has the file at all; the other one deleted it.
    pub has_ours: bool,
    pub has_theirs: bool,
}

#[derive(Debug, Clone, Default)]
pub struct StashOpts {
    pub message: Option<String>,
    /// The files to stash, new ones too; none means every change.
    pub paths: Vec<String>,
    /// New files as well, when every change is stashed.
    pub untracked: bool,
    pub keep_index: bool,
}

impl Repo {
    /// Runs a write with no editor. A non-zero exit is data here.
    pub(crate) fn write(
        &self,
        args: &[&str],
        input: Option<&[u8]>,
        live: Live<'_>,
    ) -> Result<Output> {
        self.exec(
            args,
            Exec {
                input,
                env: &NO_EDITOR,
                live,
            },
        )
    }

    fn write_checked(&self, args: &[&str], input: Option<&[u8]>, live: Live<'_>) -> Result<Output> {
        self.write(args, input, live)?.check(self, args)
    }

    /// Runs `args` on these paths, which are names and never patterns (see
    /// [`Repo::command`]).
    fn on_paths(
        &self,
        args: &[&str],
        paths: impl IntoIterator<Item = impl AsRef<str>>,
        live: Live<'_>,
    ) -> Result<Output> {
        let paths: Vec<_> = paths.into_iter().collect();
        let mut argv = args.to_vec();
        argv.push("--");
        argv.extend(paths.iter().map(AsRef::as_ref));
        self.write_checked(&argv, None, live)
    }

    /// Turns the end of a command that may stop on conflicts into an
    /// outcome: conflicts are a stop, any other failure an error.
    fn settle(&self, out: Output, args: &[&str]) -> Result<Outcome> {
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
        if out.code != 0 && conflicts.is_empty() {
            return Err(Error::Failed {
                repo: self.root().to_path_buf(),
                args: args.join(" "),
                stderr: out.text.trim().to_string(),
            });
        }
        Ok(Outcome {
            ok: out.code == 0 && conflicts.is_empty(),
            output: out.text,
            conflicts,
            sha: self.head()?.sha,
        })
    }

    fn done(&self, out: Output) -> Result<Outcome> {
        Ok(Outcome {
            ok: true,
            output: out.text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    // Staging ---------------------------------------------------------

    /// Stages whole paths, deletions included. No paths and `all` stages
    /// everything.
    pub fn stage(&self, paths: &[String], all: bool, live: Live<'_>) -> Result<Outcome> {
        if paths.is_empty() && !all {
            return Err(Error::Invalid("Nothing to stage.".into()));
        }
        let out = self.on_paths(&["add", "-A"], if all { &[] } else { paths }, live)?;
        self.done(out)
    }

    /// Unstages whole paths, keeping their changes in the working tree.
    pub fn unstage(&self, paths: &[String], all: bool, live: Live<'_>) -> Result<Outcome> {
        if paths.is_empty() && !all {
            return Err(Error::Invalid("Nothing to unstage.".into()));
        }
        let born = self.head()?.sha.is_some();
        let args: &[&str] = if born {
            &["restore", "--staged"]
        } else {
            &["rm", "--cached", "-r", "-q", "--ignore-unmatch"]
        };
        let out = if all {
            self.on_paths(args, ["."], live)?
        } else {
            self.on_paths(args, self.old_names(paths)?.iter().chain(paths), live)?
        };
        self.done(out)
    }

    /// The old names of the staged renames among `paths`. To git a rename is
    /// two changes, a deletion and a new file, so what's done to one path is
    /// done to both.
    fn old_names(&self, paths: &[String]) -> Result<Vec<String>> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        Ok(self
            .status()?
            .files
            .into_iter()
            .filter(|f| f.index == 'R' && paths.contains(&f.path))
            .filter_map(|f| f.orig)
            .collect())
    }

    /// Saves the working-tree content of `paths` as blobs, so a discard
    /// can be undone: (path, blob) for every file that exists.
    pub fn save_blobs(&self, paths: &[String]) -> Result<Vec<(String, String)>> {
        let files: Vec<&String> = paths
            .iter()
            // A link's own content is where it points, not what's there.
            .filter(|p| self.is_plain_file(p))
            .collect();
        if files.is_empty() {
            return Ok(Vec::new());
        }
        if files.iter().any(|p| p.contains('\n')) {
            // git reads the list line by line.
            return files
                .into_iter()
                .map(|p| {
                    let out = self.run(&["hash-object", "-w", "--no-filters", "--", p])?;
                    Ok((p.clone(), String::from_utf8_lossy(&out).trim().to_string()))
                })
                .collect();
        }
        let mut input = String::new();
        for p in &files {
            input.push_str(p);
            input.push('\n');
        }
        let out = self.run_with_input(
            &["hash-object", "-w", "--no-filters", "--stdin-paths"],
            input.as_bytes(),
            &[0],
        )?;
        Ok(files
            .into_iter()
            .cloned()
            .zip(String::from_utf8_lossy(&out).lines().map(str::to_string))
            .collect())
    }

    /// Throws away unstaged changes to `paths`: tracked files go back to
    /// their staged content, untracked files are deleted. Call
    /// [`Repo::save_blobs`] first to keep a way back.
    pub fn discard(&self, paths: &[String], live: Live<'_>) -> Result<Outcome> {
        if paths.is_empty() {
            return Err(Error::Invalid("Nothing to discard.".into()));
        }
        let status = self.status()?;
        let mut tracked = Vec::new();
        for p in paths {
            let st = status.files.iter().find(|f| &f.path == p);
            match st {
                Some(f) if f.conflict.is_some() => {
                    return Err(Error::Invalid(format!(
                        "{p} has a conflict: resolve it instead."
                    )));
                }
                Some(f) if f.untracked() => {
                    let full = self.root().join(p);
                    std::fs::remove_file(&full)
                        .map_err(|e| Error::Invalid(format!("Braid can't delete {p}: {e}")))?;
                }
                Some(_) => tracked.push(p.as_str()),
                None => {}
            }
        }
        let mut text = String::new();
        if !tracked.is_empty() {
            text = self
                .on_paths(&["restore", "--worktree"], tracked, live)?
                .text;
        }
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    /// Stages, unstages or discards chosen lines of one file. `key` must
    /// match the diff the selection was made on.
    pub fn apply_lines(&self, req: &LinesRequest<'_>, live: Live<'_>) -> Result<Outcome> {
        let LinesRequest {
            path,
            from,
            action,
            key,
            chosen,
            context,
        } = *req;
        let spec = match from {
            LinesFrom::Work => DiffSpec::Work,
            LinesFrom::Index => DiffSpec::Index,
        };
        let mut opts = DiffOpts {
            paths: vec![path.to_string()],
            context,
            full: true,
            ..DiffOpts::default()
        };
        let mut files = self.diff(&spec, &opts)?;
        // A renamed file's diff names both paths.
        if !files.iter().any(|f| f.path == path && f.key == key)
            && let Some(orig) = self
                .status()?
                .files
                .into_iter()
                .find(|f| f.path == path)
                .and_then(|f| f.orig)
        {
            opts.paths.push(orig);
            files = self.diff(&spec, &opts)?;
        }
        let Some(file) = files.into_iter().find(|f| f.path == path) else {
            return Err(Error::Stale);
        };
        if file.key != key {
            return Err(Error::Stale);
        }
        let (dir, args): (Direction, Vec<&str>) = match (action, from) {
            (LinesAction::Stage, LinesFrom::Work) => (
                Direction::Forward,
                vec!["apply", "--cached", "--whitespace=nowarn"],
            ),
            (LinesAction::Unstage, LinesFrom::Index) => (
                Direction::Reverse,
                vec!["apply", "--cached", "--reverse", "--whitespace=nowarn"],
            ),
            (LinesAction::Discard, LinesFrom::Work) => (
                Direction::Reverse,
                vec!["apply", "--reverse", "--whitespace=nowarn"],
            ),
            _ => {
                return Err(Error::Invalid(
                    "Stage and discard work on unstaged lines, unstage on staged ones.".into(),
                ));
            }
        };
        let patch = partial_patch(&file, chosen, dir)?;
        let mut args = args;
        if context == 0 {
            args.push("--unidiff-zero");
        }
        args.push("-");
        let out = self.write_checked(&args, Some(patch.as_bytes()), live)?;
        self.done(out)
    }

    // Commits ----------------------------------------------------------

    pub fn commit(&self, opts: &CommitOpts, live: Live<'_>) -> Result<Outcome> {
        let message = opts.message.trim();
        if message.is_empty() && !opts.amend {
            return Err(Error::Invalid("Write a commit message first.".into()));
        }
        let mut args = vec!["commit", "--cleanup=whitespace"];
        if message.is_empty() {
            args.push("--no-edit");
        } else {
            args.extend(["-F", "-"]);
        }
        if opts.amend {
            args.push("--amend");
        }
        if opts.signoff {
            args.push("--signoff");
        }
        match opts.sign {
            Some(true) => args.push("-S"),
            Some(false) => args.push("--no-gpg-sign"),
            None => {}
        }
        if opts.no_verify {
            args.push("--no-verify");
        }
        if opts.allow_empty {
            args.push("--allow-empty");
        }
        let input = (!message.is_empty()).then(|| format!("{message}\n"));
        let out = self.write_checked(&args, input.as_ref().map(|s| s.as_bytes()), live)?;
        self.done(out)
    }

    // Checkout and branches ---------------------------------------------

    /// Checks a name is a valid branch name.
    pub fn check_branch_name(&self, name: &str) -> Result<()> {
        if name.is_empty() || name.starts_with('-') {
            return Err(Error::Invalid(format!("{name} isn't a valid branch name.")));
        }
        if self
            .run_ok(&["check-ref-format", "--branch", name])?
            .is_none()
        {
            return Err(Error::Invalid(format!("{name} isn't a valid branch name.")));
        }
        Ok(())
    }

    fn check_tag_name(&self, name: &str) -> Result<()> {
        let full = format!("refs/tags/{name}");
        if name.is_empty()
            || name.starts_with('-')
            || self.run_ok(&["check-ref-format", &full])?.is_none()
        {
            return Err(Error::Invalid(format!("{name} isn't a valid tag name.")));
        }
        Ok(())
    }

    pub fn local_branch_exists(&self, name: &str) -> Result<bool> {
        let r = format!("refs/heads/{name}");
        Ok(self
            .run_ok(&["show-ref", "--verify", "--quiet", &r])?
            .is_some())
    }

    fn remote_branch_exists(&self, name: &str) -> Result<bool> {
        let r = format!("refs/remotes/{name}");
        Ok(self
            .run_ok(&["show-ref", "--verify", "--quiet", &r])?
            .is_some())
    }

    /// Checks out a local branch, a new branch at `rev` (tracking it when
    /// `rev` is a remote branch and `track`), or `rev` detached.
    pub fn checkout(
        &self,
        rev: &str,
        create: Option<&str>,
        track: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let out = if let Some(name) = create {
            self.check_branch_name(name)?;
            if self.remote_branch_exists(rev)? {
                let mode = if track { "--track" } else { "--no-track" };
                let start = format!("refs/remotes/{rev}");
                self.switch(&["switch", mode, "-c", name, &start], live)?
            } else {
                let sha = self.commit_sha(rev)?;
                self.switch(&["switch", "--no-track", "-c", name, &sha], live)?
            }
        } else if self.local_branch_exists(rev)? {
            self.check_branch_name(rev)?;
            self.switch(&["switch", "--no-guess", rev], live)?
        } else {
            let sha = self.commit_sha(rev)?;
            self.switch(&["switch", "--detach", &sha], live)?
        };
        self.done(out)
    }

    /// Runs a `git switch`, naming the files in its way.
    fn switch(&self, args: &[&str], live: Live<'_>) -> Result<Output> {
        let out = self.write(args, None, live)?;
        if out.code != 0 && !out.cancelled {
            let (changed, new) = in_the_way(&out.text);
            if !new.is_empty() {
                return Err(Error::Untracked(new));
            }
            if !changed.is_empty() {
                return Err(Error::InTheWay(changed));
            }
        }
        out.check(self, args)
    }

    /// [`Repo::checkout`] that takes local changes along: stashed, then put
    /// back, staged ones staged. When they don't fit what's checked out,
    /// `ok` is false: the files say where, and the stash keeps them whole.
    pub fn checkout_with_changes(
        &self,
        rev: &str,
        create: Option<&str>,
        track: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        // Only git knows whether they're in the way at all.
        match self.checkout(rev, create, track, live) {
            Err(Error::InTheWay(_)) => {}
            done => return done,
        }
        let had = self.stash_pairs()?;
        let message = format!("Braid: changes from before checking out {rev}");
        let push = ["stash", "push", "-m", message.as_str()];
        // Cancel stops the checkout, never a step that has the changes.
        let whole = Live {
            cancel: None,
            ..live
        };
        self.write_checked(&push, None, whole)?;
        let now = self.stash_pairs()?;
        if now.len() != had.len() + 1 || now[1..] != had[..] {
            return Err(Error::Invalid(
                "Another stash was made just now. Your changes are in the stashes.".into(),
            ));
        }
        // Whatever happens next, the changes come back.
        let back = || -> Result<Output> {
            let out = self.write(&["stash", "pop", "--index"], None, whole)?;
            // What was staged doesn't apply by itself: the files still may.
            if out.code != 0 && out.text.contains("Try without --index") {
                return self.write(&["stash", "pop"], None, whole);
            }
            Ok(out)
        };
        let mut done = match self.checkout(rev, create, track, live) {
            Ok(done) => done,
            Err(e) => {
                if back()?.code != 0 {
                    return Err(Error::Invalid(format!(
                        "{e} Your changes are in the newest stash."
                    )));
                }
                return Err(e);
            }
        };
        let out = back()?;
        if out.code != 0 {
            done.ok = false;
            done.conflicts = self
                .status()?
                .files
                .into_iter()
                .filter(|f| f.conflict.is_some())
                .map(|f| f.path)
                .collect();
        }
        done.output.push_str(&out.text);
        Ok(done)
    }

    /// Creates a branch at `at`, optionally checking it out.
    pub fn branch_create(
        &self,
        name: &str,
        at: &str,
        checkout: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_branch_name(name)?;
        if self.local_branch_exists(name)? {
            return Err(Error::Invalid(format!(
                "A branch named {name} already exists."
            )));
        }
        if checkout {
            return self.checkout(at, Some(name), false, live);
        }
        let sha = self.commit_sha(at)?;
        let out = self.write_checked(&["branch", "--no-track", name, &sha], None, live)?;
        self.done(out)
    }

    pub fn branch_rename(&self, from: &str, to: &str, live: Live<'_>) -> Result<Outcome> {
        self.can_rename(from, to)?;
        let out = self.write_checked(&["branch", "-m", from, to], None, live)?;
        self.done(out)
    }

    pub(crate) fn can_rename(&self, from: &str, to: &str) -> Result<()> {
        self.check_branch_name(from)?;
        self.check_branch_name(to)?;
        if !self.local_branch_exists(from)? {
            return Err(Error::Invalid(format!("There is no branch {from}.")));
        }
        // Another case of the same letters is the same branch on some disks.
        if !from.eq_ignore_ascii_case(to) && self.local_branch_exists(to)? {
            return Err(Error::Invalid(format!("There is a branch {to} already.")));
        }
        Ok(())
    }

    /// Deletes local branches: all of them, or none when one can't go.
    /// Without `force` that includes any with commits no other branch, here
    /// or on a remote, has. (git's own `branch -d` asks something else: whether
    /// the upstream or the checked-out branch has them.)
    pub fn branch_delete(&self, names: &[String], force: bool, live: Live<'_>) -> Result<Outcome> {
        self.can_delete(names, &[], force)?;
        self.delete_branches(names, live)
    }

    /// Whether these branches can go, with the copies on remotes that go
    /// too (`origin/feat`).
    pub(crate) fn can_delete(
        &self,
        names: &[String],
        copies: &[String],
        force: bool,
    ) -> Result<()> {
        if names.is_empty() {
            return Err(Error::Invalid("No branch named.".into()));
        }
        let branches = self.branches()?;
        for n in names {
            self.check_branch_name(n)?;
            let Some(b) = branches.iter().find(|b| b.name == *n) else {
                return Err(Error::Invalid(format!("There is no branch {n}.")));
            };
            if b.current || b.worktree.is_some() {
                return Err(Error::Invalid(format!(
                    "{n} is checked out{}. Check out another branch there first.",
                    b.worktree
                        .as_ref()
                        .map_or(String::new(), |w| format!(" in {w}"))
                )));
            }
        }
        if !force {
            let lost = self.unmerged(names, copies)?;
            if !lost.is_empty() {
                return Err(Error::Unmerged(lost));
            }
        }
        Ok(())
    }

    pub(crate) fn delete_branches(&self, names: &[String], live: Live<'_>) -> Result<Outcome> {
        let mut args = vec!["branch", "-D"];
        args.extend(names.iter().map(String::as_str));
        let out = self.write_checked(&args, None, live);
        if let Err(Error::Failed { stderr, .. }) = &out {
            let (kept, gone): (Vec<&String>, Vec<&String>) = names
                .iter()
                .partition(|n| self.local_branch_exists(n).unwrap_or(true));
            if !gone.is_empty() {
                let list =
                    |v: &[&String]| v.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ");
                let why = stderr
                    .lines()
                    .find_map(|l| l.strip_prefix("error: "))
                    .unwrap_or("it didn't say why");
                return Err(Error::Invalid(format!(
                    "Deleted {}, but git kept {}: {}.",
                    list(&gone),
                    list(&kept),
                    why.trim_end_matches('.')
                )));
            }
        }
        self.done(out?)
    }

    /// The branches with commits that nothing which stays has, and how many.
    /// `copies` go too, and their commits count for the branch tracking them.
    fn unmerged(&self, names: &[String], copies: &[String]) -> Result<Vec<(String, usize)>> {
        let mut stays = vec!["--not".to_string(), "HEAD".into()];
        stays.extend(names.iter().map(|n| format!("--exclude={n}")));
        stays.push("--branches".into());
        stays.extend(copies.iter().map(|c| format!("--exclude={c}")));
        stays.push("--remotes".into());
        let branches = self.branches()?;
        let mut lost = Vec::new();
        for n in names {
            let local = format!("refs/heads/{n}");
            let copy = branches
                .iter()
                .find(|b| b.name == *n)
                .and_then(|b| b.upstream.as_ref())
                .filter(|u| copies.contains(u))
                .map(|u| format!("refs/remotes/{u}"));
            let mut args = vec!["rev-list", "--count", &local];
            args.extend(copy.as_deref());
            args.extend(stays.iter().map(String::as_str));
            let out = self.run(&args)?;
            let count: usize = String::from_utf8_lossy(&out).trim().parse().unwrap_or(0);
            if count > 0 {
                lost.push((n.clone(), count));
            }
        }
        Ok(lost)
    }

    /// Sets or removes a branch's upstream.
    pub fn branch_upstream(
        &self,
        branch: &str,
        upstream: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_branch_name(branch)?;
        let out = match upstream {
            Some(up) => {
                if !self.remote_branch_exists(up)? && !self.local_branch_exists(up)? {
                    return Err(Error::Invalid(format!("There is no branch {up}.")));
                }
                let flag = format!("--set-upstream-to={up}");
                self.write_checked(&["branch", &flag, branch], None, live)?
            }
            None => self.write_checked(&["branch", "--unset-upstream", branch], None, live)?,
        };
        self.done(out)
    }

    /// Moves `branch` forward to `to` (default: its upstream) without
    /// checking it out. Refuses anything that isn't a fast-forward.
    pub fn branch_fast_forward(
        &self,
        branch: &str,
        to: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.fast_forward(&[(branch, to)], live)
    }

    /// Moves branches forward to their upstreams: all of them, or none when
    /// one can't.
    pub fn fast_forward_all(&self, names: &[String], live: Live<'_>) -> Result<Outcome> {
        let moves: Vec<_> = names.iter().map(|n| (n.as_str(), None)).collect();
        self.fast_forward(&moves, live)
    }

    fn fast_forward(&self, moves: &[(&str, Option<&str>)], live: Live<'_>) -> Result<Outcome> {
        let branches = self.branches()?;
        let (mut refs, mut here) = (Vec::new(), None);
        for (branch, to) in moves {
            self.check_branch_name(branch)?;
            let Some(b) = branches.iter().find(|b| b.name == *branch) else {
                return Err(Error::Invalid(format!("There is no branch {branch}.")));
            };
            let target = to
                .map(str::to_string)
                .or_else(|| b.upstream.clone())
                .ok_or_else(|| Error::Invalid(format!("{branch} has no upstream.")))?;
            let sha = self.commit_sha(&target)?;
            if !self.is_ancestor(&b.sha, &sha)? {
                return Err(Error::Invalid(format!(
                    "{branch} can't fast-forward to {target}: they have diverged."
                )));
            }
            if b.worktree.is_some() {
                return Err(Error::Invalid(format!(
                    "{branch} is checked out in another worktree; update it there."
                )));
            }
            if b.current {
                here = Some(sha);
            } else {
                refs.push((
                    format!("refs/heads/{branch}"),
                    Some(sha),
                    Some(b.sha.clone()),
                ));
            }
        }
        // The one checked out first: local changes can stop it.
        let mut text = String::new();
        if let Some(sha) = here {
            text = self
                .write_checked(&["merge", "--ff-only", &sha], None, live)?
                .text;
        }
        self.update_refs(&refs, "fast-forward")?;
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    // Tags -------------------------------------------------------------

    pub fn tag_create(
        &self,
        name: &str,
        at: &str,
        message: Option<&str>,
        sign: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        self.check_tag_name(name)?;
        let sha = self.commit_sha(at)?;
        let message = message.map(str::trim).filter(|m| !m.is_empty());
        let mut args = vec!["tag"];
        if sign {
            args.push("-s");
        } else if message.is_some() {
            args.push("-a");
        }
        if sign || message.is_some() {
            args.extend(["-F", "-"]);
        }
        args.extend([name, sha.as_str()]);
        let input = (sign || message.is_some()).then(|| format!("{}\n", message.unwrap_or(name)));
        let out = self.write_checked(&args, input.as_ref().map(|s| s.as_bytes()), live)?;
        self.done(out)
    }

    pub fn tag_delete(&self, names: &[String], live: Live<'_>) -> Result<Outcome> {
        if names.is_empty() {
            return Err(Error::Invalid("No tag named.".into()));
        }
        for n in names {
            self.check_tag_name(n)?;
        }
        let mut args = vec!["tag", "-d"];
        args.extend(names.iter().map(String::as_str));
        let out = self.write_checked(&args, None, live)?;
        self.done(out)
    }

    // Merge, cherry-pick, revert, reset ---------------------------------

    /// A revision as git should name it in messages: a branch or remote
    /// branch name when it is one, else its SHA.
    fn named(&self, rev: &str) -> Result<String> {
        if !rev.starts_with('-')
            && (self.local_branch_exists(rev)? || self.remote_branch_exists(rev)?)
        {
            return Ok(rev.to_string());
        }
        self.commit_sha(rev)
    }

    pub fn merge(
        &self,
        rev: &str,
        ff: FastForward,
        squash: bool,
        no_commit: bool,
        message: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        // git refuses the first in words about its own options, and does the
        // second without stopping.
        if squash && ff == FastForward::Never {
            return Err(Error::Invalid(
                "Squashing makes no merge commit, so it can't also always make one.".into(),
            ));
        }
        if no_commit && ff != FastForward::Never {
            return Err(Error::Invalid(
                "There is only a commit to stop before when a merge commit is always made.".into(),
            ));
        }
        let target = self.named(rev)?;
        let mut args = vec!["merge"];
        args.push(match ff {
            FastForward::Auto => "--ff",
            FastForward::Never => "--no-ff",
            FastForward::Only => "--ff-only",
        });
        if squash {
            args.push("--squash");
        }
        if no_commit {
            args.push("--no-commit");
        }
        // `git merge` reads -F from a file, never stdin: give it -m.
        let message = message.map(str::trim).filter(|m| !m.is_empty());
        match message {
            Some(m) => args.extend(["-m", m]),
            None => args.push("--no-edit"),
        }
        args.extend(["--end-of-options", target.as_str()]);
        let out = self.write(&args, None, live)?;
        self.settle(out, &args)
    }

    /// Sorts commits so every ancestor comes before its descendants, by
    /// date where they aren't related; `newest_first` reverses it.
    pub(crate) fn in_order(&self, shas: &[String], newest_first: bool) -> Result<Vec<String>> {
        const MAX: usize = 200;
        if shas.len() > MAX {
            return Err(Error::Invalid(format!(
                "Choose at most {MAX} commits at once."
            )));
        }
        let mut resolved = Vec::new();
        for s in shas {
            let sha = self.commit_sha(s)?;
            if !resolved.contains(&sha) {
                resolved.push(sha);
            }
        }
        let mut args = vec!["rev-list", "--no-walk=sorted", "--reverse"];
        args.extend(resolved.iter().map(String::as_str));
        args.push("--");
        let out = self.run(&args)?;
        let by_date: Vec<String> = String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect();
        // Dates tie and lie; ancestry doesn't. Count each commit's
        // ancestors among the chosen ones and sort by that, stably.
        let mut ranked = Vec::with_capacity(by_date.len());
        for c in &by_date {
            let mut below = 0usize;
            for other in &by_date {
                if other != c && self.is_ancestor(other, c)? {
                    below += 1;
                }
            }
            ranked.push((below, c.clone()));
        }
        ranked.sort_by_key(|(below, _)| *below);
        let mut order: Vec<String> = ranked.into_iter().map(|(_, c)| c).collect();
        if newest_first {
            order.reverse();
        }
        Ok(order)
    }

    pub fn cherry_pick(
        &self,
        shas: &[String],
        record: bool,
        mainline: Option<u32>,
        no_commit: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        if shas.is_empty() {
            return Err(Error::Invalid("No commit chosen.".into()));
        }
        let order = self.in_order(shas, false)?;
        let m = mainline.map(|m| m.to_string());
        let mut args = vec!["cherry-pick"];
        if record {
            args.push("-x");
        }
        if let Some(m) = &m {
            args.extend(["-m", m.as_str()]);
        }
        if no_commit {
            args.push("--no-commit");
        }
        args.push("--end-of-options");
        args.extend(order.iter().map(String::as_str));
        let out = self.write(&args, None, live)?;
        self.settle(out, &args)
    }

    pub fn revert(
        &self,
        shas: &[String],
        mainline: Option<u32>,
        no_commit: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        if shas.is_empty() {
            return Err(Error::Invalid("No commit chosen.".into()));
        }
        let order = self.in_order(shas, true)?;
        let m = mainline.map(|m| m.to_string());
        let mut args = vec!["revert", "--no-edit"];
        if let Some(m) = &m {
            args.extend(["-m", m.as_str()]);
        }
        if no_commit {
            args.push("--no-commit");
        }
        args.push("--end-of-options");
        args.extend(order.iter().map(String::as_str));
        let out = self.write(&args, None, live)?;
        self.settle(out, &args)
    }

    pub fn reset(&self, to: &str, mode: ResetMode, live: Live<'_>) -> Result<Outcome> {
        let sha = self.commit_sha(to)?;
        let flag = match mode {
            ResetMode::Soft => "--soft",
            ResetMode::Mixed => "--mixed",
            ResetMode::Hard => "--hard",
        };
        let out = self.write_checked(&["reset", "-q", flag, &sha, "--"], None, live)?;
        self.done(out)
    }

    /// Puts one file back to its content at `rev`, staged; deletes it when
    /// `rev` doesn't have it.
    pub fn reset_file(&self, path: &str, rev: &str, live: Live<'_>) -> Result<Outcome> {
        let sha = self.commit_sha(rev)?;
        let out = if self.exists_at(&sha, path)? {
            let source = format!("--source={sha}");
            self.on_paths(
                &["restore", &source, "--staged", "--worktree"],
                [path],
                live,
            )?
        } else {
            self.on_paths(&["rm", "-q", "-f", "--ignore-unmatch"], [path], live)?
        };
        self.done(out)
    }

    // The operation in progress -----------------------------------------

    /// Continues, skips or aborts the merge, rebase, cherry-pick, revert or
    /// bisect in progress. A merge continues with `message` if given.
    pub fn op_control(
        &self,
        action: OpAction,
        message: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let Some(op) = self.op_state()? else {
            return Err(Error::Invalid("Nothing is in progress.".into()));
        };
        let message = message.map(str::trim).filter(|m| !m.is_empty());
        let flag = match action {
            OpAction::Continue => "--continue",
            OpAction::Skip => "--skip",
            OpAction::Abort => "--abort",
        };
        let args: Vec<&str> = match (op.kind.as_str(), action) {
            ("merge", OpAction::Continue) => {
                if message.is_some() {
                    vec!["commit", "--cleanup=whitespace", "-F", "-"]
                } else {
                    vec!["commit", "--no-edit"]
                }
            }
            ("merge", OpAction::Abort) => vec!["merge", "--abort"],
            ("merge", OpAction::Skip) => {
                return Err(Error::Invalid(
                    "A merge can't skip; continue or abort it.".into(),
                ));
            }
            ("bisect", OpAction::Abort) => vec!["bisect", "reset"],
            ("bisect", _) => {
                return Err(Error::Invalid(
                    "Mark commits good or bad, or end the bisect.".into(),
                ));
            }
            ("rebase", _) => vec!["rebase", flag],
            ("cherry-pick", _) => vec!["cherry-pick", flag],
            ("revert", _) => vec!["revert", flag],
            _ => return Err(Error::Invalid(format!("Braid can't {flag} a {}.", op.kind))),
        };
        let input = message.map(|m| format!("{m}\n"));
        let out = self.write(&args, input.as_ref().map(|s| s.as_bytes()), live)?;
        if action == OpAction::Abort {
            let out = out.check(self, &args)?;
            return self.done(out);
        }
        // Git exits 0 when it stops at the next `edit` step: not done yet.
        let mut end = self.settle(out, &args)?;
        end.ok = end.ok && self.op_state()?.is_none();
        Ok(end)
    }

    // Conflicts ----------------------------------------------------------

    /// The base, ours, theirs and on-disk versions of a conflicted file.
    pub fn conflict(&self, path: &str) -> Result<ConflictSides> {
        let status = self.status()?;
        let Some(f) = status
            .files
            .iter()
            .find(|f| f.path == path && f.conflict.is_some())
        else {
            return Err(Error::Invalid(format!("{path} has no conflict.")));
        };
        let stage = |n: u8| -> Result<Option<Vec<u8>>> {
            let spec = format!(":{n}:{path}");
            self.run_ok(&["cat-file", "blob", &spec])
        };
        let (base, ours, theirs) = (stage(1)?, stage(2)?, stage(3)?);
        let merged = std::fs::read(self.root().join(path)).ok();
        let binary = [&base, &ours, &theirs, &merged]
            .iter()
            .filter_map(|b| b.as_ref())
            .any(|b| looks_binary(b) || std::str::from_utf8(b).is_err());
        let diff3 = match (&ours, &theirs) {
            (Some(o), Some(t)) if !binary => self.diff3(o, base.as_deref().unwrap_or(b""), t)?,
            _ => None,
        };
        let text = |b: Option<Vec<u8>>| b.and_then(|b| String::from_utf8(b).ok());
        Ok(ConflictSides {
            diff3: text(diff3),
            path: path.to_string(),
            kind: f.conflict.clone().unwrap_or_default(),
            has_ours: ours.is_some(),
            has_theirs: theirs.is_some(),
            base: if binary { None } else { text(base) },
            ours: if binary { None } else { text(ours) },
            theirs: if binary { None } else { text(theirs) },
            merged: if binary { None } else { text(merged) },
            binary,
        })
    }

    /// Merges three versions of a file again, showing the base's lines too.
    fn diff3(&self, ours: &[u8], base: &[u8], theirs: &[u8]) -> Result<Option<Vec<u8>>> {
        let dir = tempfile::tempdir().map_err(Error::Spawn)?;
        let mut files = Vec::new();
        for (name, text) in [("ours", ours), ("base", base), ("theirs", theirs)] {
            let file = dir.path().join(name);
            std::fs::write(&file, text).map_err(Error::Spawn)?;
            files.push(file.display().to_string());
        }
        // Merges compare lines this way; merge-file does since git 2.44.
        for alg in [Some("--diff-algorithm=histogram"), None] {
            let mut args = vec!["merge-file", "-p", "-q", "--diff3"];
            args.extend(alg);
            args.extend(["-L", "", "-L", "", "-L", ""]);
            args.extend(files.iter().map(String::as_str));
            let out = self.read_command(&args).output().map_err(Error::Spawn)?;
            // The exit code counts the conflicts, up to 127.
            if out.status.code().is_some_and(|c| (0..=127).contains(&c)) {
                return Ok(Some(out.stdout));
            }
        }
        Ok(None)
    }

    /// Resolves a conflicted file by taking one side, writing `content`,
    /// or deleting it, then stages the result.
    pub fn resolve_conflict(
        &self,
        path: &str,
        take: Option<Take>,
        content: Option<&str>,
        delete: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let status = self.status()?;
        if !status
            .files
            .iter()
            .any(|f| f.path == path && f.conflict.is_some())
        {
            return Err(Error::Invalid(format!("{path} has no conflict.")));
        }
        if delete {
            let out = self.on_paths(&["rm", "-q"], [path], live)?;
            return self.done(out);
        }
        if let Some(take) = take {
            let side = match take {
                Take::Ours => "--ours",
                Take::Theirs => "--theirs",
            };
            self.on_paths(&["checkout", side], [path], live)?;
        } else if let Some(content) = content {
            let full = self.root().join(path);
            std::fs::write(&full, content)
                .map_err(|e| Error::Invalid(format!("Braid can't write {path}: {e}")))?;
        } else {
            return Err(Error::Invalid("Choose a side or give the result.".into()));
        }
        let out = self.on_paths(&["add"], [path], live)?;
        self.done(out)
    }

    // Stashes ------------------------------------------------------------

    /// Stashes every change, or those of `paths` only.
    pub fn stash_push(&self, opts: &StashOpts, live: Live<'_>) -> Result<Outcome> {
        if !opts.paths.is_empty() {
            return self.stash_picked(opts, live);
        }
        let mut args = vec!["stash", "push"];
        let message = opts
            .message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty());
        if let Some(m) = message {
            args.extend(["-m", m]);
        }
        if opts.untracked {
            args.push("--include-untracked");
        }
        if opts.keep_index {
            args.push("--keep-index");
        }
        let out = self.write_checked(&args, None, live)?;
        self.done(out)
    }

    /// Applies (or pops) a stash, restoring the staged state too when
    /// `index`.
    pub fn stash_apply(
        &self,
        index: u32,
        pop: bool,
        reinstate_index: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let entry = format!("stash@{{{index}}}");
        self.commit_sha(&entry)?;
        if reinstate_index && let Some(staged) = self.staged_beside(&entry)? {
            let args = ["stash", "apply", &entry];
            let mut done = self.settle(self.write(&args, None, live)?, &args)?;
            if done.ok {
                self.write_checked(&["read-tree", &staged], None, Live::quiet())?;
                self.write(&["update-index", "-q", "--refresh"], None, Live::quiet())?;
                if pop {
                    let drop = self.write_checked(&["stash", "drop", &entry], None, live)?;
                    done.output.push_str(&drop.text);
                }
            }
            return Ok(done);
        }
        let mut args = vec!["stash", if pop { "pop" } else { "apply" }];
        if reinstate_index {
            args.push("--index");
        }
        args.push(&entry);
        let out = self.write(&args, None, live)?;
        self.settle(out, &args)
    }

    /// Drops stash entries, highest index first so the others keep theirs.
    pub fn stash_drop(&self, indexes: &[u32], live: Live<'_>) -> Result<Outcome> {
        let mut sorted = indexes.to_vec();
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        sorted.dedup();
        let mut text = String::new();
        for i in sorted {
            let entry = format!("stash@{{{i}}}");
            text.push_str(
                &self
                    .write_checked(&["stash", "drop", &entry], None, live)?
                    .text,
            );
        }
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    /// Stores a commit as a stash entry (to rename or restore one).
    pub fn stash_store(&self, sha: &str, message: &str, live: Live<'_>) -> Result<Outcome> {
        let sha = self.commit_sha(sha)?;
        let out = self.write_checked(&["stash", "store", "-m", message, &sha], None, live)?;
        self.done(out)
    }

    // Bisect --------------------------------------------------------------

    /// `start`, `good`, `bad`, `skip` or `reset`, at `rev` or HEAD.
    /// Starts, marks a commit in, or ends a bisect. A mark git can't go on
    /// from (local changes in the way of the next commit) isn't kept: it can
    /// be made again once they're out of the way.
    pub fn bisect(&self, action: &str, rev: Option<&str>, live: Live<'_>) -> Result<Outcome> {
        let sha = rev.map(|r| self.commit_sha(r)).transpose()?;
        let mut args = vec!["bisect"];
        match action {
            "start" | "good" | "bad" | "skip" | "reset" => args.push(action),
            _ => return Err(Error::Invalid(format!("Bisect can't {action}."))),
        }
        if action != "reset"
            && let Some(s) = &sha
        {
            args.push(s);
        }
        let marks = matches!(action, "good" | "bad" | "skip");
        let before = if marks {
            self.not_the_other(action, sha.as_deref())?;
            Some(self.bisect_now()?)
        } else {
            None
        };
        let mut out = self.write(&args, None, live)?;
        // With only skipped commits left git exits with 2, though the mark
        // is made: the operation's state says that's where it ended.
        if out.code == 2 && self.op_state()?.is_some_and(|o| o.total.is_some()) {
            out.code = 0;
        }
        if out.code != 0 {
            // A hook can fail after git went on, and then the mark counts.
            if let Some(before) = before
                && before.head == self.head()?.sha
            {
                self.bisect_back(before)?;
            }
            let (changed, new) = in_the_way(&out.text);
            if !new.is_empty() {
                return Err(Error::Untracked(new));
            }
            if !changed.is_empty() {
                return Err(Error::InTheWay(changed));
            }
        }
        self.done(out.check(self, &args)?)
    }

    /// Refuses to call a commit good that's marked bad, or the other way
    /// round: git would keep both marks, and then nothing works any more.
    fn not_the_other(&self, action: &str, sha: Option<&str>) -> Result<()> {
        let other = match action {
            "good" => "bisect-bad",
            "bad" => "bisect-good",
            _ => return Ok(()),
        };
        let sha = match sha {
            Some(s) => s.to_string(),
            None => self.commit_sha("HEAD")?,
        };
        let marks = self.bisect_marks()?;
        match marks.iter().find(|(s, m)| *s == sha && m.kind == other) {
            None => Ok(()),
            Some((_, m)) => Err(Error::Invalid(format!(
                "{} is marked {} already, so it can't be {action} too. Mark another commit, or stop and start again.",
                &sha[..7],
                m.name
            ))),
        }
    }

    fn bisect_now(&self) -> Result<BisectNow> {
        let dir = self.git_dir()?;
        let files = BISECT_FILES.map(|f| (dir.join(f), std::fs::read(dir.join(f)).ok()));
        Ok(BisectNow {
            head: self.head()?.sha,
            files: files.into(),
            refs: self.bisect_refs()?,
        })
    }

    fn bisect_back(&self, before: BisectNow) -> Result<()> {
        let now = self.bisect_refs()?;
        for (name, sha) in &now {
            if !before.refs.iter().any(|(n, _)| n == name) {
                self.update_ref(name, None, Some(sha), "braid: a mark taken back")?;
            }
        }
        for r @ (name, sha) in &before.refs {
            if !now.contains(r) {
                let is = now.iter().find(|(n, _)| n == name);
                let is = is.map(|(_, sha)| sha.as_str());
                self.update_ref(name, Some(sha), is, "braid: a mark taken back")?;
            }
        }
        for (path, was) in before.files {
            match was {
                Some(bytes) => std::fs::write(&path, bytes).map_err(Error::Spawn)?,
                None if path.exists() => std::fs::remove_file(&path).map_err(Error::Spawn)?,
                None => {}
            }
        }
        Ok(())
    }

    /// The refs git keeps a bisect's marks in, by full name.
    fn bisect_refs(&self) -> Result<Vec<(String, String)>> {
        let format = "--format=%(refname) %(objectname)";
        let out = self.run(&["for-each-ref", format, "refs/bisect/"])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(name, sha)| (name.to_string(), sha.to_string()))
            .collect())
    }

    // Submodules ------------------------------------------------------------

    /// `update` (checks out the recorded commits, initialising first),
    /// `init` or `sync` (copies URLs from `.gitmodules`), for `paths` or
    /// every submodule.
    pub fn submodule(&self, action: &str, paths: &[String], live: Live<'_>) -> Result<Outcome> {
        let mut args: Vec<&str> = match action {
            "update" => vec!["submodule", "update", "--init", "--recursive", "--progress"],
            "init" => vec!["submodule", "init"],
            "sync" => vec!["submodule", "sync", "--recursive"],
            _ => return Err(Error::Invalid(format!("Submodules can't {action}."))),
        };
        args.push("--");
        args.extend(paths.iter().map(String::as_str));
        let out = self.write_checked(&args, None, live)?;
        self.done(out)
    }
}

/// Whether bytes look like a binary file: a NUL in the first 8,000.
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// What a mark in a bisect changes besides what's checked out.
struct BisectNow {
    head: Option<String>,
    files: Vec<(std::path::PathBuf, Option<Vec<u8>>)>,
    refs: Vec<(String, String)>,
}

const BISECT_FILES: [&str; 4] = [
    "BISECT_LOG",
    "BISECT_TERMS",
    "BISECT_EXPECTED_REV",
    "BISECT_ANCESTORS_OK",
];

/// The files a checkout refuses to write over: ones with local changes, and
/// ones git doesn't have.
fn in_the_way(text: &str) -> (Vec<String>, Vec<String>) {
    let (mut changed, mut new) = (Vec::new(), Vec::new());
    let mut list = None;
    for line in text.lines() {
        if let Some(path) = line.strip_prefix('\t') {
            match list {
                Some(true) => changed.push(path.to_string()),
                Some(false) => new.push(path.to_string()),
                None => {}
            }
            continue;
        }
        list = if line.contains("local changes to the following files would be overwritten") {
            Some(true)
        } else if line.contains("untracked working tree files would be") {
            Some(false)
        } else {
            None
        };
    }
    (changed, new)
}
