//! Worktree per task (Phase 3, "Worktree lifecycle"). Each task gets its own
//! checkout at `<repo>.worktrees/<name>` on a `braid/<name>` branch, set up
//! with the repo's `setup` command from `braid.toml`. A branch that exists,
//! here or on a remote, can have one too. Parking keeps it on disk but takes
//! it off the map; removal takes the branch Braid made with it (never one
//! that was there before), and is refused while anything would be lost.
//!
//! Braid's record of a worktree (its ID, base, whether it's parked, how
//! setup went) lives in that worktree's own folder in the repo's git
//! directory, `.git/worktrees/<id>/braid-worktree.toml`, so removing the
//! worktree, with Braid or with `git worktree remove`, leaves nothing behind.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use braid_git::Repo;
use serde::{Deserialize, Serialize};

use crate::{Error, Result, write_atomic};

/// The prefix of every branch Braid creates for a worktree.
pub const BRANCH_PREFIX: &str = "braid/";

const META_FILE: &str = "braid-worktree.toml";
const MAX_NAME: usize = 48;

/// Braid's record of one worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeMeta {
    /// A ULID, created with the record. Never derived from a path.
    pub id: String,
    /// What the worktree started from, e.g. `main`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The branch Braid created for it. Removal deletes only this branch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Unix seconds; 0 for a worktree Braid didn't create.
    #[serde(default)]
    pub created: i64,
    #[serde(default)]
    pub parked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<SetupRun>,
}

/// How the last setup command went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupRun {
    pub command: String,
    /// None when the command couldn't start or a signal ended it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<i32>,
}

impl SetupRun {
    pub fn ok(&self) -> bool {
        self.code == Some(0)
    }
}

/// One checkout of a repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worktree {
    /// The folder name.
    pub name: String,
    pub path: PathBuf,
    /// None when HEAD is detached.
    pub branch: Option<String>,
    pub head: Option<String>,
    /// The repo's main checkout, which Braid never parks or removes.
    pub main: bool,
    pub locked: bool,
    /// The folder is gone.
    pub missing: bool,
    /// None for a worktree Braid hasn't created or parked.
    pub meta: Option<WorktreeMeta>,
}

impl Worktree {
    pub fn parked(&self) -> bool {
        self.meta.as_ref().is_some_and(|m| m.parked)
    }

    /// The branch removal would delete: Braid's own, if it still exists
    /// under that name.
    fn own_branch(&self) -> Option<&str> {
        self.meta.as_ref().and_then(|m| m.branch.as_deref())
    }
}

/// What a worktree holds that removing it would lose.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loss {
    /// Paths with uncommitted changes, untracked files included.
    pub uncommitted: Vec<String>,
    /// Commits that no other branch, tag or remote has.
    pub commits: u64,
}

impl Loss {
    pub fn is_empty(&self) -> bool {
        self.uncommitted.is_empty() && self.commits == 0
    }

    /// "2 uncommitted changes and 1 commit that no other branch has".
    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        match self.uncommitted.len() {
            0 => {}
            1 => parts.push("1 uncommitted change".to_string()),
            n => parts.push(format!("{n} uncommitted changes")),
        }
        match self.commits {
            0 => {}
            1 => parts.push("1 commit that no other branch has".to_string()),
            n => parts.push(format!("{n} commits that no other branch has")),
        }
        parts.join(" and ")
    }
}

/// Changes in a worktree, for lists and the map.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WorktreeStatus {
    /// Paths with uncommitted changes, untracked files included.
    pub changed: usize,
    /// Commits ahead of and behind its base; None without a known base.
    pub ahead_behind: Option<(u64, u64)>,
}

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub path: PathBuf,
    /// The branch deleted with the worktree.
    pub deleted_branch: Option<String>,
    /// A branch left in place because Braid didn't create it.
    pub kept_branch: Option<String>,
}

/// Turns a task name into a worktree name: lowercase letters, digits and
/// single dashes, at most 48 characters. None if nothing is left.
pub fn slug(name: &str) -> Option<String> {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if out.len() >= MAX_NAME {
            break;
        }
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    (!out.is_empty()).then(|| out.to_string())
}

/// Where the worktree `name` of the repo checked out at `main_root` goes:
/// `<repo>.worktrees/<name>`, beside the repo.
pub fn worktree_dir(main_root: &Path, name: &str) -> PathBuf {
    let repo_name = main_root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let parent = main_root.parent().unwrap_or(main_root);
    parent.join(format!("{repo_name}.worktrees")).join(name)
}

/// Every checkout of the repo holding `repo_path`, the main one first.
pub fn list(repo_path: &Path) -> Result<Vec<Worktree>> {
    list_repo(&Repo::open(repo_path)?)
}

/// The main checkout of the repo holding `repo_path` (which may be any of
/// its worktrees).
pub fn main_root(repo_path: &Path) -> Result<PathBuf> {
    let repo = Repo::open(repo_path)?;
    Ok(main_of(&repo)?.0)
}

/// Creates the worktree `name` (made into a [`slug`]) from `base`, or from
/// the repo's default branch. Doesn't run setup: see [`run_setup`].
pub fn create(repo_path: &Path, name: &str, base: Option<&str>) -> Result<Worktree> {
    let slugged = slug(name).ok_or_else(|| Error::BadWorktreeName(name.to_string()))?;
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let path = worktree_dir(&main, &slugged);
    if path.exists() {
        return Err(Error::WorktreeExists(path));
    }
    let branch = format!("{BRANCH_PREFIX}{slugged}");
    if repo.branch_exists(&branch)? {
        return Err(Error::BranchExists(branch));
    }
    let base = resolve_base(&repo, base)?;
    make_parent(&path)?;
    repo.add_worktree(&path, &branch, &base)?;
    noted(&repo, &main, &slugged, &path, Some(base), Some(branch))
}

/// Checks out a branch that exists in a worktree of its own: a local one
/// (`feat`), or one on a remote (`origin/feat`), which gets a local branch
/// that tracks it unless there is one of that name. The folder is named
/// after the branch unless `name` says otherwise.
pub fn check_out(repo_path: &Path, name: Option<&str>, branch: &str) -> Result<Worktree> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let there = repo
        .remote_branches()?
        .into_iter()
        .find(|b| b.full == branch);
    let local = match &there {
        Some(b) if !repo.branch_exists(branch)? => b.name.clone(),
        _ => branch.to_string(),
    };
    let named = name.map(str::trim).filter(|n| !n.is_empty());
    let named = named.unwrap_or(&local);
    let slugged = slug(named).ok_or_else(|| Error::BadWorktreeName(named.to_string()))?;
    let path = worktree_dir(&main, &slugged);
    if path.exists() {
        return Err(Error::WorktreeExists(path));
    }
    let known = repo.branches()?.into_iter().find(|b| b.name == local);
    let (base, made) = match (&known, there) {
        (Some(b), _) => {
            let in_use = repo
                .worktrees()?
                .into_iter()
                .find(|w| w.branch.as_ref() == Some(&local));
            if let Some(w) = in_use {
                return Err(Error::BranchInUse {
                    branch: local,
                    path: w.path,
                });
            }
            make_parent(&path)?;
            repo.add_worktree_on(&path, &local)?;
            let base = match &b.upstream {
                Some(up) if !b.gone => Some(up.clone()),
                _ => repo.default_branch()?.filter(|d| *d != local),
            };
            (base, None)
        }
        (None, Some(b)) => {
            make_parent(&path)?;
            repo.add_worktree_tracking(&path, &local, &b.full)?;
            (Some(b.full), Some(local))
        }
        (None, None) => return Err(Error::NoSuchBranch(branch.to_string())),
    };
    noted(&repo, &main, &slugged, &path, base, made)
}

fn make_parent(path: &Path) -> Result<()> {
    match path.parent() {
        Some(parent) => std::fs::create_dir_all(parent).map_err(crate::io_err(parent)),
        None => Ok(()),
    }
}

/// Writes Braid's record of the worktree just added at `path`, or takes it
/// away again: half a worktree is worse than none. `made` is the branch
/// Braid made for it.
fn noted(
    repo: &Repo,
    main: &Path,
    name: &str,
    path: &Path,
    base: Option<String>,
    made: Option<String>,
) -> Result<Worktree> {
    let meta = WorktreeMeta {
        id: ulid::Ulid::new().to_string(),
        base,
        branch: made.clone(),
        created: now(),
        parked: false,
        setup: None,
    };
    let saved = admin_dir(&repo.common_dir()?, path)
        .ok_or_else(|| Error::NoSuchWorktree {
            name: name.to_string(),
            repo: main.to_path_buf(),
        })
        .and_then(|admin| save_meta(&admin, &meta));
    if let Err(err) = saved {
        let _ = repo.remove_worktree(path, true);
        if let Some(b) = made {
            let _ = repo.delete_branch(&b);
        }
        return Err(err);
    }
    let at = path.display().to_string();
    find(&list_repo(repo)?, &at, main).cloned()
}

/// Runs `command` in the worktree `name` with `sh -c`, and records how it
/// went. The command gets `BRAID_WORKTREE` (the worktree's folder),
/// `BRAID_WORKTREE_NAME` and `BRAID_REPO` (the main checkout), so it can
/// copy files such as `.env` across.
pub fn run_setup(
    repo_path: &Path,
    name: &str,
    command: &str,
    stdout: Stdio,
    stderr: Stdio,
) -> Result<SetupRun> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let list = list_repo(&repo)?;
    let wt = linked(find(&list, name, &main)?)?;
    let status = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(&wt.path)
        .env("BRAID_WORKTREE", &wt.path)
        .env("BRAID_WORKTREE_NAME", &wt.name)
        .env("BRAID_REPO", &main)
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .status();
    let run = SetupRun {
        command: command.to_string(),
        code: status.ok().and_then(|s| s.code()),
    };
    update_meta(&repo, wt, |m| m.setup = Some(run.clone()))?;
    Ok(run)
}

/// [`run_setup`] with its output line by line as it arrives, and cancel. A
/// cancelled setup is recorded as one that didn't finish.
pub fn run_setup_live(
    repo_path: &Path,
    name: &str,
    command: &str,
    live: braid_git::run::Live<'_>,
) -> Result<(SetupRun, bool)> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let list = list_repo(&repo)?;
    let wt = linked(find(&list, name, &main)?)?;
    let (path, main) = (wt.path.display().to_string(), main.display().to_string());
    let out = braid_git::run::run_program(
        "sh",
        &["-c", command],
        &wt.path,
        braid_git::run::Exec {
            env: &[
                ("BRAID_WORKTREE", &path),
                ("BRAID_WORKTREE_NAME", &wt.name),
                ("BRAID_REPO", &main),
            ],
            live,
            ..Default::default()
        },
    );
    let (code, cancelled) = match out {
        Ok(o) => (Some(o.code).filter(|c| *c >= 0), o.cancelled),
        Err(_) => (None, false),
    };
    let run = SetupRun {
        command: command.to_string(),
        code: code.filter(|_| !cancelled),
    };
    update_meta(&repo, wt, |m| m.setup = Some(run.clone()))?;
    Ok((run, cancelled))
}

/// Parks the worktree `name` (it stays on disk but leaves the map), or
/// brings it back.
pub fn set_parked(repo_path: &Path, name: &str, parked: bool) -> Result<Worktree> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let list = list_repo(&repo)?;
    let wt = linked(find(&list, name, &main)?)?;
    let meta = update_meta(&repo, wt, |m| m.parked = parked)?;
    Ok(Worktree {
        meta: Some(meta),
        ..wt.clone()
    })
}

/// What removing the worktree `name` would lose.
pub fn loss(repo_path: &Path, name: &str) -> Result<Loss> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let list = list_repo(&repo)?;
    loss_of(&repo, linked(find(&list, name, &main)?)?)
}

/// Uncommitted changes and distance from the base, for one worktree.
pub fn status(wt: &Worktree) -> Result<WorktreeStatus> {
    if wt.missing {
        return Ok(WorktreeStatus::default());
    }
    let repo = Repo::open(&wt.path)?;
    let changed = repo.changed_paths()?.len();
    let base = wt.meta.as_ref().and_then(|m| m.base.as_deref());
    let ahead_behind = match (base, wt.head.as_deref()) {
        (Some(base), Some(head)) if repo.resolve(base)?.is_some() => {
            Some(repo.ahead_behind(base, head)?)
        }
        _ => None,
    };
    Ok(WorktreeStatus {
        changed,
        ahead_behind,
    })
}

/// Removes the worktree `name` and the branch Braid made for it. Refused
/// while it has uncommitted changes, commits that no other branch has, or
/// a lock, unless `force`, which loses them.
pub fn remove(repo_path: &Path, name: &str, force: bool) -> Result<Removed> {
    let (main, repo) = main_of(&Repo::open(repo_path)?)?;
    let list = list_repo(&repo)?;
    let wt = linked(find(&list, name, &main)?)?;
    if wt.locked && !force {
        return Err(Error::WorktreeLocked(wt.name.clone()));
    }
    let lost = loss_of(&repo, wt)?;
    if !lost.is_empty() && !force {
        return Err(Error::WouldLoseWork {
            name: wt.name.clone(),
            loss: lost,
        });
    }
    if wt.missing {
        repo.prune_worktrees()?;
    } else {
        repo.remove_worktree(&wt.path, force)?;
    }
    let own = wt.own_branch().map(str::to_string);
    let deleted_branch = match own {
        Some(b) if repo.branch_exists(&b)? => {
            repo.delete_branch(&b)?;
            Some(b)
        }
        _ => None,
    };
    let kept_branch = wt
        .branch
        .clone()
        .filter(|b| Some(b) != deleted_branch.as_ref());
    // The `<repo>.worktrees` folder goes with its last worktree.
    if let Some(parent) = wt.path.parent()
        && parent
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with(".worktrees"))
    {
        let _ = std::fs::remove_dir(parent);
    }
    Ok(Removed {
        path: wt.path.clone(),
        deleted_branch,
        kept_branch,
    })
}

fn list_repo(repo: &Repo) -> Result<Vec<Worktree>> {
    let common = repo.common_dir()?;
    let mut out = Vec::new();
    for (i, e) in repo.worktrees()?.into_iter().enumerate() {
        if e.bare {
            continue;
        }
        let main = i == 0;
        let meta = if main {
            None
        } else {
            admin_dir(&common, &e.path).and_then(|d| load_meta(&d))
        };
        out.push(Worktree {
            name: e
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            missing: e.prunable || !e.path.exists(),
            path: e.path,
            branch: e.branch,
            head: e.head,
            main,
            locked: e.locked,
            meta,
        });
    }
    Ok(out)
}

/// The main checkout's folder, and the repo opened there.
fn main_of(repo: &Repo) -> Result<(PathBuf, Repo)> {
    let first = repo.worktrees()?.into_iter().find(|e| !e.bare);
    match first {
        Some(e) if e.path.exists() => {
            let main = Repo::open(&e.path)?;
            Ok((e.path, main))
        }
        _ => Ok((repo.root().to_path_buf(), repo.clone())),
    }
}

/// Finds a worktree by folder name, path, branch or the task name it was
/// made from (`fix-cart`, `/code/web.worktrees/fix-cart`, `braid/fix-cart`
/// or `Fix cart`).
fn find<'a>(list: &'a [Worktree], query: &str, main: &Path) -> Result<&'a Worktree> {
    let as_path = Path::new(query);
    let slugged = slug(query);
    let matches: Vec<&Worktree> = list
        .iter()
        .filter(|w| {
            w.name == query
                || slugged.as_deref() == Some(w.name.as_str())
                || w.branch.as_deref() == Some(query)
                || w.branch.as_deref() == Some(&format!("{BRANCH_PREFIX}{query}"))
                || (as_path.is_absolute() && same_path(&w.path, as_path))
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::NoSuchWorktree {
            name: query.to_string(),
            repo: main.to_path_buf(),
        }),
        many => {
            // A path or a folder name under `<repo>.worktrees` wins.
            let braid_dir = worktree_dir(main, slugged.as_deref().unwrap_or(query));
            many.iter()
                .find(|w| same_path(&w.path, &braid_dir))
                .copied()
                .ok_or_else(|| Error::AmbiguousWorktree {
                    name: query.to_string(),
                    paths: many.iter().map(|w| w.path.clone()).collect(),
                })
        }
    }
}

fn linked(wt: &Worktree) -> Result<&Worktree> {
    if wt.main {
        Err(Error::MainCheckout(wt.path.clone()))
    } else {
        Ok(wt)
    }
}

fn loss_of(repo: &Repo, wt: &Worktree) -> Result<Loss> {
    let uncommitted = if wt.missing {
        Vec::new()
    } else {
        Repo::open(&wt.path)?.changed_paths()?
    };
    let own = match wt.own_branch() {
        Some(b) if repo.branch_exists(b)? => Some(b),
        _ => None,
    };
    // Braid's own branch goes with the worktree; a detached HEAD's commits
    // are left only in the reflog. Someone else's branch stays, and its
    // commits with it.
    let mut tips: Vec<&str> = own.into_iter().collect();
    if wt.branch.is_none()
        && let Some(head) = wt.head.as_deref()
    {
        tips.push(head);
    }
    let commits = repo.commits_only_on(&tips, own)?;
    Ok(Loss {
        uncommitted,
        commits,
    })
}

fn resolve_base(repo: &Repo, base: Option<&str>) -> Result<String> {
    let wanted = match base {
        Some(b) if b.starts_with('-') => return Err(Error::NoBase(b.to_string())),
        Some(b) => b.to_string(),
        None => repo
            .default_branch()?
            .ok_or_else(|| Error::NoBase("HEAD".into()))?,
    };
    if repo.resolve(&wanted)?.is_some() {
        return Ok(wanted);
    }
    // A fresh clone may have only the remote's branch.
    if base.is_none() {
        let remote = format!("origin/{wanted}");
        if repo.resolve(&remote)?.is_some() {
            return Ok(remote);
        }
    }
    Err(Error::NoBase(wanted))
}

fn update_meta(
    repo: &Repo,
    wt: &Worktree,
    change: impl FnOnce(&mut WorktreeMeta),
) -> Result<WorktreeMeta> {
    let admin = admin_dir(&repo.common_dir()?, &wt.path).ok_or_else(|| Error::NoSuchWorktree {
        name: wt.name.clone(),
        repo: repo.root().to_path_buf(),
    })?;
    // Read it again now: `wt` can be minutes old (a setup run holds it
    // while its command runs), and writing that copy back would undo a
    // park made in the meantime.
    let mut meta = load_meta(&admin)
        .or_else(|| wt.meta.clone())
        .unwrap_or_else(|| WorktreeMeta {
            id: ulid::Ulid::new().to_string(),
            ..WorktreeMeta::default()
        });
    change(&mut meta);
    save_meta(&admin, &meta)?;
    Ok(meta)
}

/// The worktree's folder in the repo's git directory.
fn admin_dir(common_dir: &Path, wt: &Path) -> Option<PathBuf> {
    // A linked worktree's `.git` is a file naming that folder.
    if let Ok(text) = std::fs::read_to_string(wt.join(".git"))
        && let Some(dir) = text.lines().next().and_then(|l| l.strip_prefix("gitdir: "))
    {
        let dir = PathBuf::from(dir.trim());
        return Some(if dir.is_absolute() { dir } else { wt.join(dir) });
    }
    // The folder is gone: find the git directory's folder that points at it.
    let target = wt.join(".git");
    let entries = std::fs::read_dir(common_dir.join("worktrees")).ok()?;
    entries.flatten().map(|e| e.path()).find(|admin| {
        std::fs::read_to_string(admin.join("gitdir")).is_ok_and(|text| {
            let p = PathBuf::from(text.trim());
            let p = if p.is_absolute() { p } else { admin.join(p) };
            same_path(&p, &target)
        })
    })
}

fn load_meta(admin: &Path) -> Option<WorktreeMeta> {
    let text = std::fs::read_to_string(admin.join(META_FILE)).ok()?;
    toml::from_str(&text).ok()
}

fn save_meta(admin: &Path, meta: &WorktreeMeta) -> Result<()> {
    let body = toml::to_string_pretty(meta)?;
    write_atomic(&admin.join(META_FILE), &body)
}

fn same_path(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_lowercase_dashes_and_bounded() {
        assert_eq!(slug("Fix cart totals").as_deref(), Some("fix-cart-totals"));
        assert_eq!(
            slug("  --API: v2 / auth!! ").as_deref(),
            Some("api-v2-auth")
        );
        assert_eq!(slug("x.lock").as_deref(), Some("x-lock"));
        assert_eq!(slug("../../etc").as_deref(), Some("etc"));
        assert_eq!(slug("¿?"), None);
        assert_eq!(slug(&"a".repeat(80)).map(|s| s.len()), Some(48));
    }

    #[test]
    fn worktrees_go_beside_the_repo() {
        assert_eq!(
            worktree_dir(Path::new("/code/web"), "fix-cart"),
            PathBuf::from("/code/web.worktrees/fix-cart")
        );
    }

    #[test]
    fn loss_reads_as_a_sentence() {
        let loss = Loss {
            uncommitted: vec!["a".into(), "b".into()],
            commits: 1,
        };
        assert_eq!(
            loss.describe(),
            "2 uncommitted changes and 1 commit that no other branch has"
        );
        assert!(Loss::default().is_empty());
    }
}
