//! Undo for the git client: before a write that moves refs or changes
//! files, Braid notes what it will move; afterwards it records the old and
//! new values. Undo puts them back only if none of them has moved since, so
//! it never overwrites work done in the meantime. That holds for each entry
//! by itself: deleting a branch can be undone after ten commits on another.
//!
//! What records nothing: whatever has its reverse one key away (staging and
//! unstaging), what happens on a remote (a push, a deleted remote branch),
//! the settings of a remote, and what moves nothing here (a fetch).
//!
//! A merge, rebase, cherry-pick or revert that stops is one action from
//! where it began, whoever began it: while it's going there is nothing to
//! undo (aborting is the way back), and the write that ends it records the
//! whole of it.
//!
//! Entries are kept per checkout under `~/.braid/undo/`, newest first.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use braid_git::run::Live;
use braid_git::status::OpStart;
use braid_git::work::{Config, Files, WorkTrees};
use braid_git::{Head, Repo};
use serde::{Deserialize, Serialize};

use crate::state::lock;

/// Entries kept per checkout.
const KEEP: usize = 30;

/// What a write will move, decided before it runs.
#[derive(Debug, Clone)]
pub enum Plan {
    None,
    /// The checked-out branch (or detached HEAD) moves. `soft` puts the
    /// changes back in the index (undoing a commit); otherwise the branch
    /// moves back keeping local changes. `snapshot` saves uncommitted
    /// changes first (a hard reset would lose them).
    Head {
        soft: bool,
        snapshot: bool,
    },
    /// The checked-out branch moves and what's staged with it, but no file.
    Unstage,
    /// The checked-out branch moves, and other branches may move with it.
    Rebase,
    /// These full refs move, are made or are deleted.
    Refs(Vec<String>),
    /// A branch is renamed.
    Rename {
        from: String,
        to: String,
    },
    /// HEAD switches to another branch or commit; `made` names a branch
    /// the switch creates.
    Checkout {
        made: Option<String>,
    },
    /// The same, with local changes stashed and put back around it.
    Switch {
        made: Option<String>,
    },
    /// Files lose their unstaged changes; their content is saved first.
    Files(Vec<String>),
    /// Stash entries are dropped or renamed.
    StashList,
    /// Files change, on disk or staged, and maybe the stash list with them,
    /// but no branch moves. `untracked`: new files may go too, so they are
    /// saved first.
    Work {
        untracked: bool,
    },
    /// Any branch or tag may move, be made or be deleted, and HEAD switch.
    Repo,
    /// Settings of branches change (what they track), under a title of
    /// their own when that's not all the write does.
    Config(Option<String>),
}

/// The repo's own settings that branches and Git Flow have.
const SETTINGS: [&str; 2] = ["branch.", "gitflow."];

/// What [`Plan`] found before the write.
#[derive(Debug, Clone, Default)]
pub struct Before {
    branch: Option<String>,
    sha: Option<String>,
    refs: Vec<(String, Option<String>)>,
    snapshot: Option<String>,
    blobs: Vec<(String, String)>,
    /// Which of those can be run.
    exec: Vec<String>,
    /// Links, and where they point.
    links: Vec<(String, String)>,
    stashes: Vec<(String, String)>,
    config: Config,
    work: Option<WorkTrees>,
    /// The tree of what's staged.
    staged: Option<String>,
    /// New files: their names, and their content when the write may take
    /// them.
    untracked: Vec<String>,
    saved: Option<Files>,
}

/// A ref that moved: (full ref, before, after).
type Moved = (String, Option<String>, Option<String>);
/// A setting that changed: (key, values before, values after).
type Changed = (String, Vec<String>, Vec<String>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    Head {
        branch: Option<String>,
        from: String,
        to: String,
        soft: bool,
        snapshot: Option<String>,
        /// Other branches that moved with it.
        #[serde(default)]
        refs: Vec<Moved>,
        /// What was staged, and the mark of what is since, when no file
        /// changed.
        #[serde(default)]
        index: Option<(String, String)>,
    },
    Refs {
        refs: Vec<Moved>,
        /// What the branches' settings were: git forgets those of a branch
        /// it deletes.
        #[serde(default)]
        config: Vec<Changed>,
    },
    Rename {
        from: String,
        to: String,
    },
    Checkout {
        from_branch: Option<String>,
        from_sha: String,
        to_branch: Option<String>,
        to_sha: String,
        made: Option<String>,
    },
    Files {
        /// (path, blob saved before or None when the write created it,
        /// hash of the content after or None when the write deleted it)
        files: Vec<(String, Option<String>, Option<String>)>,
        /// Links: (path, where it pointed before, where after).
        #[serde(default)]
        links: Vec<(String, Option<String>, Option<String>)>,
        /// Files whose executable bit the write changed, or that it deleted
        /// with one: whether they could be run before.
        #[serde(default)]
        exec: Vec<(String, bool)>,
    },
    /// Dropped stashes, as entries from before [`Action::StashList`] have it.
    Stashes {
        /// (stash commit, message)
        entries: Vec<(String, String)>,
    },
    /// The whole stash list, newest first, as (stash commit, message).
    StashList {
        before: Vec<(String, String)>,
        after: Vec<(String, String)>,
    },
    Work {
        /// Where HEAD was throughout.
        head: Option<String>,
        from: WorkTrees,
        to: WorkTrees,
        /// New files the write made, and those it took away.
        made: Option<Files>,
        took: Option<Files>,
        /// The stash list before and after, when that changed too.
        stashes: Option<StashLists>,
    },
    /// A checkout that took local changes along: what happened to them, as
    /// [`Action::Work`] has it, and where HEAD was.
    Switch {
        /// (branch, commit) checked out before and after.
        from: (Option<String>, String),
        to: (Option<String>, String),
        /// The branch it made.
        made: Option<String>,
        work: Box<Action>,
    },
    Repo {
        /// (branch, commit) checked out before and after.
        from: (Option<String>, String),
        to: (Option<String>, String),
        refs: Vec<Moved>,
        config: Vec<Changed>,
    },
    Config {
        config: Vec<Changed>,
    },
}

/// A stash list before and after.
type StashLists = (Vec<(String, String)>, Vec<(String, String)>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub title: String,
    /// Unix milliseconds.
    pub time: i64,
    pub action: Action,
}

#[derive(Debug, Clone, Serialize)]
pub struct WireEntry {
    pub id: String,
    pub title: String,
    pub time: i64,
    /// Nothing it moved has moved since, so it can be undone.
    pub available: bool,
    /// Why it can't be, in words.
    pub why: Option<String>,
}

/// Fails when files the write is about to throw away can't be saved.
pub fn before(repo: &Repo, plan: &Plan) -> braid_git::Result<Before> {
    let head = repo.head().unwrap_or_default();
    let mut b = Before {
        branch: head.branch,
        sha: head.sha,
        ..Before::default()
    };
    match plan {
        Plan::Head { snapshot: true, .. } => {
            b.snapshot = repo.stash_create().ok().flatten();
            if let Some(s) = &b.snapshot {
                // Keep it from garbage collection until it's undone.
                let name = format!("refs/braid/undo/{}", &s[..s.len().min(12)]);
                let _ = repo.update_ref(&name, Some(s), None, "braid undo snapshot");
            }
        }
        Plan::Unstage => b.staged = repo.staged().ok().and_then(|(tree, _)| tree),
        Plan::Rebase => {
            b.refs = repo
                .branches_in_head()
                .unwrap_or_default()
                .into_iter()
                .map(|(r, sha)| (r, Some(sha)))
                .collect();
        }
        Plan::Refs(refs) => {
            b.refs = refs
                .iter()
                .map(|r| (r.clone(), repo.ref_object(r).ok().flatten()))
                .collect();
            b.config = settings(repo);
        }
        Plan::Repo => {
            b.refs = every_ref(repo);
            b.config = settings(repo);
        }
        Plan::Config(_) => b.config = settings(repo),
        Plan::StashList => b.stashes = repo.stash_pairs().unwrap_or_default(),
        Plan::Switch { .. } => {
            b.work = repo.work_trees().ok();
            b.stashes = repo.stash_pairs().unwrap_or_default();
            b.untracked = repo.untracked().unwrap_or_default();
        }
        Plan::Work { untracked } => {
            b.work = repo.work_trees().ok();
            b.stashes = repo.stash_pairs().unwrap_or_default();
            b.untracked = repo.untracked().unwrap_or_default();
            if *untracked && !b.untracked.is_empty() {
                b.saved = repo.save_files(b.untracked.clone()).ok();
            }
        }
        Plan::Files(paths) => {
            b.blobs = repo.save_blobs(paths)?;
            let all = paths.iter();
            b.exec = all.clone().filter(|p| runs(repo, p)).cloned().collect();
            b.links = all
                .filter_map(|p| Some((p.clone(), link(repo, p)?)))
                .collect();
        }
        _ => {}
    }
    Ok(b)
}

/// What a write left to undo, with its title when that isn't the write's
/// own: the operation in progress it ended, else what its plan moved.
pub fn record(
    repo: &Repo,
    plan: &Plan,
    before: Before,
    start: Option<&OpStart>,
) -> Option<(Option<String>, Action)> {
    let going = repo.op_start().ok()?.is_some();
    match (start, going) {
        (Some(s), false) => {
            if let Some((title, action)) = finished(repo, s) {
                return Some((Some(title), action));
            }
        }
        // It stopped part-way: abort is the way back. Not for a flow, whose
        // earlier steps are done: undoing those waits until this one is over.
        (None, true) if !matches!(plan, Plan::Repo) => return None,
        _ => {}
    }
    let title = match plan {
        Plan::Config(title) => title.clone(),
        _ => None,
    };
    after(repo, plan, before).map(|a| (title, a))
}

fn settings(repo: &Repo) -> Config {
    repo.local_config(&SETTINGS).unwrap_or_default()
}

/// Every branch and tag with where it is.
fn every_ref(repo: &Repo) -> Vec<(String, Option<String>)> {
    repo.heads_and_tags()
        .unwrap_or_default()
        .into_iter()
        .map(|(r, sha)| (r, Some(sha)))
        .collect()
}

/// The settings that aren't what they were.
fn changed(before: &Config, now: &Config) -> Vec<Changed> {
    let of = |c: &Config, key: &str| {
        c.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let mut keys: Vec<&String> = before.iter().chain(now).map(|(k, _)| k).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter()
        .map(|k| (k.clone(), of(before, k), of(now, k)))
        .filter(|(_, was, is)| was != is)
        .collect()
}

/// The operation that began at `start` and has just ended, as one action.
/// None when it didn't end the way such an operation does (aborted, quit
/// or reset away), since going back to its start would then be a guess.
fn finished(repo: &Repo, start: &OpStart) -> Option<(String, Action)> {
    let head = repo.head().ok()?;
    let to = head.sha?;
    let from = start.sha.clone();
    let ended = head.branch == start.branch
        && match start.kind.as_str() {
            "rebase" => true,
            "merge" => {
                let parent = |n: u8| repo.commit_sha(&format!("{to}^{n}")).ok();
                parent(1).as_deref() == Some(from.as_str()) && parent(2).is_some()
            }
            _ => repo.is_ancestor(&from, &to).unwrap_or(false),
        };
    if !ended {
        return None;
    }
    let refs = moved(
        repo,
        start
            .refs
            .iter()
            .map(|(r, sha)| (r.clone(), Some(sha.clone())))
            .collect(),
    );
    if from == to && refs.is_empty() {
        return None;
    }
    let incoming = start.incoming.as_ref().map(|i| {
        repo.branch_at(i)
            .ok()
            .flatten()
            .unwrap_or_else(|| short(i).to_string())
    });
    let count = || {
        let n = repo.ahead_behind(&from, &to).map_or(1, |(ahead, _)| ahead);
        if n == 1 {
            "1 commit".to_string()
        } else {
            format!("{n} commits")
        }
    };
    let title = match (start.kind.as_str(), &start.branch, incoming) {
        ("rebase", Some(b), Some(i)) => format!("Rebase {b} onto {i}"),
        ("rebase", None, Some(i)) => format!("Rebase onto {i}"),
        ("rebase", Some(b), None) => format!("Rebase {b} from the first commit"),
        ("rebase", None, None) => "Rebase from the first commit".to_string(),
        ("merge", _, Some(i)) => format!("Merge {i}"),
        ("merge", _, None) => "Merge".to_string(),
        ("revert", ..) => format!("Revert {}", count()),
        _ => format!("Cherry-pick {}", count()),
    };
    Some((
        title,
        Action::Head {
            branch: head.branch,
            from,
            to,
            soft: false,
            snapshot: None,
            refs,
            index: None,
        },
    ))
}

/// A SHA cut to seven characters; a name as it is.
fn short(rev: &str) -> &str {
    if rev.len() == 40 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        &rev[..7]
    } else {
        rev
    }
}

/// The refs that aren't where they were, with where they are now.
fn moved(repo: &Repo, refs: Vec<(String, Option<String>)>) -> Vec<Moved> {
    refs.into_iter()
        .map(|(r, old)| {
            let new = repo.ref_object(&r).ok().flatten();
            (r, old, new)
        })
        .filter(|(_, old, new)| old != new)
        .collect()
}

/// What the write moved, as an undo action, or None when nothing moved.
fn after(repo: &Repo, plan: &Plan, b: Before) -> Option<Action> {
    let head = repo.head().ok()?;
    match plan {
        Plan::None => None,
        Plan::Head { .. } | Plan::Rebase => {
            let (from, to) = (b.sha?, head.sha?);
            let refs = moved(repo, b.refs);
            (from != to || b.snapshot.is_some() || !refs.is_empty()).then_some(Action::Head {
                branch: head.branch,
                from,
                to,
                soft: matches!(plan, Plan::Head { soft: true, .. }),
                snapshot: b.snapshot,
                refs,
                index: None,
            })
        }
        Plan::Unstage => {
            let (from, to, was) = (b.sha?, head.sha?, b.staged?);
            let (now, mark) = repo.staged().ok()?;
            (from != to || now.as_ref() != Some(&was)).then_some(Action::Head {
                branch: head.branch,
                from,
                to,
                soft: false,
                snapshot: None,
                refs: Vec::new(),
                index: Some((was, mark)),
            })
        }
        Plan::Refs(_) => {
            let refs = moved(repo, b.refs);
            (!refs.is_empty()).then(|| Action::Refs {
                refs,
                config: changed(&b.config, &settings(repo)),
            })
        }
        Plan::Repo => {
            let (from, to) = (b.sha?, head.sha?);
            let mut all = b.refs;
            for (r, _) in every_ref(repo) {
                if !all.iter().any(|(known, _)| *known == r) {
                    all.push((r, None));
                }
            }
            let refs = moved(repo, all);
            let config = changed(&b.config, &settings(repo));
            let same = from == to && b.branch == head.branch;
            (!same || !refs.is_empty() || !config.is_empty()).then_some(Action::Repo {
                from: (b.branch, from),
                to: (head.branch, to),
                refs,
                config,
            })
        }
        Plan::Config(_) => {
            let config = changed(&b.config, &settings(repo));
            (!config.is_empty()).then_some(Action::Config { config })
        }
        Plan::StashList => {
            let after = repo.stash_pairs().ok()?;
            (after != b.stashes).then_some(Action::StashList {
                before: b.stashes,
                after,
            })
        }
        // A branch that moved after all: files alone would say too little.
        Plan::Work { .. } if b.sha != head.sha => None,
        Plan::Work { .. } => worked(repo, b, head.sha),
        Plan::Switch { made } => {
            let from = (b.branch.clone(), b.sha.clone()?);
            let to = (head.branch, head.sha.clone()?);
            if from == to {
                return worked(repo, b, head.sha);
            }
            let made = made.clone();
            Some(match worked(repo, b, head.sha) {
                Some(work) => Action::Switch {
                    from,
                    to,
                    made,
                    work: Box::new(work),
                },
                // The files are the same on both sides.
                None => Action::Checkout {
                    from_branch: from.0,
                    from_sha: from.1,
                    to_branch: to.0,
                    to_sha: to.1,
                    made,
                },
            })
        }
        Plan::Rename { from, to } => Some(Action::Rename {
            from: from.clone(),
            to: to.clone(),
        }),
        Plan::Checkout { made } => {
            let (from_sha, to_sha) = (b.sha?, head.sha?);
            (from_sha != to_sha || b.branch != head.branch).then_some(Action::Checkout {
                from_branch: b.branch,
                from_sha,
                to_branch: head.branch,
                to_sha,
                made: made.clone(),
            })
        }
        Plan::Files(paths) => {
            let of = |list: &[(String, String)], p: &String| {
                list.iter().find(|(q, _)| q == p).map(|(_, v)| v.clone())
            };
            let (mut files, mut links, mut exec) = (Vec::new(), Vec::new(), Vec::new());
            for p in paths {
                let (was, now) = (of(&b.blobs, p), content_hash(repo, p));
                let ran = b.exec.contains(p);
                if was.is_some() && ran != runs(repo, p) {
                    exec.push((p.clone(), ran));
                }
                if was.is_some() || now.is_some() {
                    files.push((p.clone(), was, now));
                }
                let (was, now) = (of(&b.links, p), link(repo, p));
                if was != now {
                    links.push((p.clone(), was, now));
                }
            }
            let any = !files.is_empty() || !links.is_empty();
            any.then_some(Action::Files { files, links, exec })
        }
    }
}

/// What a write did to the working copy and the stashes, or None when it
/// did nothing or can't be told.
fn worked(repo: &Repo, b: Before, head: Option<String>) -> Option<Action> {
    let (from, to) = (b.work?, repo.work_trees().ok()?);
    from.staged.as_ref()?;
    let now = repo.untracked().ok()?;
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|p| !b.contains(p)).cloned().collect()
    };
    let made = match only(&now, &b.untracked) {
        new if new.is_empty() => None,
        new => Some(repo.save_files(new).ok()?),
    };
    // A new file that's tracked now isn't gone; `from` has it as
    // untracked, so undoing would have to say both. It can't happen
    // with what uses this plan: git refuses to write over new files.
    let gone: Vec<String> = only(&b.untracked, &now)
        .into_iter()
        .filter(|p| !repo.on_disk(p))
        .collect();
    let took = match (gone.is_empty(), b.saved) {
        (true, _) => None,
        (false, Some(saved)) => Some(Files {
            tree: saved.tree,
            paths: gone,
        }),
        (false, None) => return None,
    };
    let list = repo.stash_pairs().ok()?;
    let stashes = (list != b.stashes).then_some((b.stashes, list));
    let same = from == to && made.is_none() && took.is_none() && stashes.is_none();
    (!same).then_some(Action::Work {
        head,
        from,
        to,
        made,
        took,
        stashes,
    })
}

/// Where the link at `path` points.
fn link(repo: &Repo, path: &str) -> Option<String> {
    let to = std::fs::read_link(repo.root().join(path)).ok()?;
    Some(to.to_string_lossy().into_owned())
}

#[cfg(unix)]
fn runs(repo: &Repo, path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let meta = repo.root().join(path).symlink_metadata();
    meta.is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o100 != 0)
}

#[cfg(not(unix))]
fn runs(_: &Repo, _: &str) -> bool {
    false
}

/// Puts files back as they were before the write.
fn files_back(
    repo: &Repo,
    files: &[Moved],
    links: &[Moved],
    exec: &[(String, bool)],
) -> Result<(), String> {
    let at = |p: &str| repo.root().join(p);
    // Everything saved is read before anything is written.
    let mut content = Vec::new();
    for (p, blob, _) in files {
        if let Some(blob) = blob {
            let bytes = repo.blob_bytes(blob).ok().flatten();
            content.push((
                p,
                bytes.ok_or_else(|| format!("Braid can't find the saved copy of {p}."))?,
            ));
        }
    }
    let made = files
        .iter()
        .filter(|(_, was, now)| was.is_none() && now.is_some());
    let gone: Vec<&str> = made
        .clone()
        .chain(links.iter().filter(|(_, was, _)| was.is_none()))
        .map(|(p, ..)| p.as_str())
        .collect();
    let mut back: Vec<&str> = content.iter().map(|(p, _)| p.as_str()).collect();
    back.extend(links.iter().filter(|l| l.1.is_some()).map(|l| l.0.as_str()));
    back.extend(exec.iter().map(|(p, _)| p.as_str()));
    back.sort_unstable();
    back.dedup();
    for (what, paths) in [("rm", &gone), ("edit", &back)] {
        if !paths.is_empty() {
            braid_git::run::note(what, paths);
        }
    }
    for (p, ..) in made.chain(links.iter().filter(|(_, _, now)| now.is_some())) {
        std::fs::remove_file(at(p)).map_err(|e| format!("Braid can't remove {p}: {e}"))?;
    }
    let cant = |p: &str, e: std::io::Error| format!("Braid can't write {p}: {e}");
    let folder = |p: &str| {
        if let Some(dir) = at(p).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
    };
    for (p, bytes) in content {
        folder(p);
        std::fs::write(at(p), bytes).map_err(|e| cant(p, e))?;
    }
    #[cfg(unix)]
    for (p, to, _) in links {
        if let Some(to) = to {
            folder(p);
            std::os::unix::fs::symlink(to, at(p)).map_err(|e| cant(p, e))?;
        }
    }
    #[cfg(unix)]
    for (p, run) in exec {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(at(p)).map_err(|e| cant(p, e))?;
        let mode = mode.permissions().mode();
        // Whoever can read it can run it, as git does.
        let mode = if *run {
            mode | ((mode & 0o444) >> 2)
        } else {
            mode & !0o111
        };
        std::fs::set_permissions(at(p), std::fs::Permissions::from_mode(mode))
            .map_err(|e| cant(p, e))?;
    }
    #[cfg(not(unix))]
    let _ = exec;
    Ok(())
}

fn content_hash(repo: &Repo, path: &str) -> Option<String> {
    let full = repo.root().join(path);
    if !repo.is_plain_file(path) {
        return None;
    }
    let bytes = std::fs::read(&full).ok()?;
    Some(braid_git::diff::fnv(&String::from_utf8_lossy(&bytes)))
}

/// The objects undoing an action puts back.
fn needs(action: &Action) -> Vec<&str> {
    fn old(refs: &[Moved]) -> impl Iterator<Item = &str> {
        refs.iter().filter_map(|(_, old, _)| old.as_deref())
    }
    match action {
        Action::Head {
            from,
            snapshot,
            refs,
            index,
            ..
        } => std::iter::once(from.as_str())
            .chain(snapshot.as_deref())
            .chain(index.as_ref().map(|(tree, _)| tree.as_str()))
            .chain(old(refs))
            .collect(),
        Action::Refs { refs, .. } => old(refs).collect(),
        Action::Repo { from, refs, .. } => {
            std::iter::once(from.1.as_str()).chain(old(refs)).collect()
        }
        Action::Checkout { from_sha, .. } => vec![from_sha],
        Action::Switch { from, work, .. } => {
            let mut all = needs(work);
            all.push(&from.1);
            all
        }
        Action::Files { files, .. } => old(files).collect(),
        Action::Stashes { entries } => entries.iter().map(|(s, _)| s.as_str()).collect(),
        Action::StashList { before, .. } => before.iter().map(|(s, _)| s.as_str()).collect(),
        Action::Work {
            from,
            took,
            stashes,
            ..
        } => std::iter::once(from.disk.as_str())
            .chain(from.staged.as_deref())
            .chain(took.as_ref().map(|t| t.tree.as_str()))
            .chain(
                stashes
                    .iter()
                    .flat_map(|(before, _)| before.iter().map(|(s, _)| s.as_str())),
            )
            .collect(),
        Action::Rename { .. } | Action::Config { .. } => Vec::new(),
    }
}

/// The repo as it is now, each part read once however many entries ask.
pub struct Now<'a> {
    repo: &'a Repo,
    head: Head,
    work: OnceCell<Option<WorkTrees>>,
    stashes: OnceCell<Vec<(String, String)>>,
    config: OnceCell<Config>,
    refs: OnceCell<HashMap<String, String>>,
    op: OnceCell<Option<String>>,
}

impl<'a> Now<'a> {
    pub fn new(repo: &'a Repo) -> Self {
        Self {
            repo,
            head: repo.head().unwrap_or_default(),
            work: OnceCell::new(),
            stashes: OnceCell::new(),
            config: OnceCell::new(),
            refs: OnceCell::new(),
            op: OnceCell::new(),
        }
    }

    /// Why an action can't be undone now, or None when it can: everything it
    /// moved is where it left it, and no operation is in the way.
    pub fn blocked(&self, action: &Action) -> Option<String> {
        if let Some(kind) = self.in_the_way(action) {
            return Some(format!("Finish or abort the {kind} first, then undo this."));
        }
        if !self.unmoved(action) {
            return Some(
                "Something has changed since, so Braid won't undo this: it would overwrite newer work."
                    .into(),
            );
        }
        (!self.repo.has_objects(&needs(action))).then(|| {
            "git has cleaned up what this needs: it drops what no branch or stash has after about two weeks."
                .into()
        })
    }

    /// The operation in progress that undoing would cut across: moving HEAD
    /// in the middle of a merge, cherry-pick or revert loses what it had
    /// done.
    fn in_the_way(&self, action: &Action) -> Option<String> {
        if !matches!(
            action,
            Action::Head { .. }
                | Action::Checkout { .. }
                | Action::Switch { .. }
                | Action::Repo { .. }
        ) {
            return None;
        }
        self.op
            .get_or_init(|| self.repo.op_state().ok().flatten().map(|o| o.kind))
            .clone()
            .filter(|k| matches!(k.as_str(), "merge" | "cherry-pick" | "revert"))
    }

    fn refs_are(&self, refs: &[Moved]) -> bool {
        let now = self.refs.get_or_init(|| {
            let all = self.repo.heads_and_tags().unwrap_or_default();
            all.into_iter().collect()
        });
        refs.iter().all(|(r, _, new)| now.get(r) == new.as_ref())
    }

    fn config_is(&self, config: &[Changed]) -> bool {
        config.is_empty() || {
            let now = self.config.get_or_init(|| settings(self.repo));
            config.iter().all(|(key, _, after)| {
                let is = now.iter().find(|(k, _)| k == key);
                is.map_or(after.is_empty(), |(_, v)| v == after)
            })
        }
    }

    fn stashes_are(&self, list: &[(String, String)]) -> bool {
        self.stashes
            .get_or_init(|| self.repo.stash_pairs().unwrap_or_default())
            == list
    }

    fn unmoved(&self, action: &Action) -> bool {
        let (repo, head) = (self.repo, &self.head);
        match action {
            Action::Head {
                branch,
                to,
                refs,
                index,
                ..
            } => {
                head.branch == *branch
                    && head.sha.as_deref() == Some(to)
                    && self.refs_are(refs)
                    && index
                        .as_ref()
                        .is_none_or(|(_, mark)| repo.staged().is_ok_and(|(_, now)| now == *mark))
            }
            Action::Refs { refs, config } => self.refs_are(refs) && self.config_is(config),
            Action::Rename { from, to } => {
                repo.local_branch_exists(to).unwrap_or(false)
                    && !repo.local_branch_exists(from).unwrap_or(true)
            }
            Action::Checkout {
                to_branch, to_sha, ..
            } => head.branch == *to_branch && head.sha.as_deref() == Some(to_sha),
            Action::Switch { from, to, work, .. } => {
                // Going back puts the files as they were on the branch as it
                // was: commits made on it since would show as changes.
                let still = from.0.as_ref().is_none_or(|b| {
                    let at = Some(from.1.clone());
                    self.refs_are(&[(format!("refs/heads/{b}"), None, at)])
                });
                still
                    && head.branch == to.0
                    && head.sha.as_ref() == Some(&to.1)
                    && self.unmoved(work)
            }
            Action::Files { files, links, .. } => {
                files
                    .iter()
                    .all(|(p, _, after)| content_hash(repo, p) == *after)
                    && links.iter().all(|(p, _, after)| link(repo, p) == *after)
                    // Something else may be where a file was.
                    && files.iter().chain(links).all(|(p, _, after)| {
                        after.is_some()
                            || !repo.on_disk(p)
                            || files.iter().chain(links).any(|(q, _, now)| q == p && now.is_some())
                    })
            }
            Action::Stashes { .. } => true,
            Action::StashList { after, .. } => self.stashes_are(after),
            Action::Work {
                head: at,
                to,
                made,
                took,
                stashes,
                ..
            } => {
                head.sha == *at
                    && stashes
                        .as_ref()
                        .is_none_or(|(_, now)| self.stashes_are(now))
                    && took
                        .as_ref()
                        .is_none_or(|t| !t.paths.iter().any(|p| repo.on_disk(p)))
                    && made.as_ref().is_none_or(|m| repo.files_are(m))
                    && self
                        .work
                        .get_or_init(|| repo.work_trees().ok())
                        .as_ref()
                        .is_some_and(|w| w == to)
            }
            Action::Repo {
                to, refs, config, ..
            } => {
                head.branch == to.0
                    && head.sha.as_ref() == Some(&to.1)
                    && self.refs_are(refs)
                    && self.config_is(config)
            }
            Action::Config { config } => self.config_is(config),
        }
    }
}

/// Puts things back. Refuses when something has moved since.
pub fn undo(repo: &Repo, action: &Action, live: Live<'_>) -> Result<(), String> {
    if let Some(why) = Now::new(repo).blocked(action) {
        return Err(why);
    }
    let fail = |e: braid_git::Error| e.to_string();
    match action {
        Action::Head {
            from,
            soft,
            snapshot,
            refs,
            index,
            ..
        } => {
            if *soft || index.is_some() {
                repo.reset(from, braid_git::ops::ResetMode::Soft, live)
                    .map_err(fail)?;
                if let Some((tree, _)) = index {
                    repo.restage(tree, live).map_err(fail)?;
                }
            } else {
                repo.reset_keep(from, live).map_err(fail)?;
            }
            if let Some(s) = snapshot {
                repo.stash_apply_sha(s, live).map_err(fail)?;
                let name = format!("refs/braid/undo/{}", &s[..s.len().min(12)]);
                let _ = repo.update_ref(&name, None, None, "braid undo used");
            }
            put_back(repo, refs)?;
        }
        Action::Refs { refs, config } => {
            put_back(repo, refs)?;
            set_back(repo, config)?;
        }
        Action::Repo {
            from, refs, config, ..
        } => {
            // The branch checked out moves last or with its files; the
            // others first, since the one to go back to may be among them.
            let here = Now::new(repo).head.branch;
            let (this, others): (Vec<Moved>, Vec<Moved>) =
                refs.iter().cloned().partition(|(r, ..)| {
                    here.as_ref()
                        .is_some_and(|b| *r == format!("refs/heads/{b}"))
                });
            put_back(repo, &others)?;
            let back = if here.is_some() && here == from.0 {
                repo.reset_keep(&from.1, live)
            } else {
                repo.checkout(from.0.as_deref().unwrap_or(&from.1), None, false, live)
                    .map(|_| ())
            };
            if let Err(e) = back {
                // Local changes are in the way: leave all as it was.
                let again: Vec<Moved> = others
                    .into_iter()
                    .map(|(r, old, new)| (r, new, old))
                    .collect();
                put_back(repo, &again)?;
                return Err(e.to_string());
            }
            if here != from.0 {
                put_back(repo, &this)?;
            }
            set_back(repo, config)?;
        }
        Action::Config { config } => set_back(repo, config)?,
        Action::StashList { before, .. } => {
            repo.stash_set(before, live).map_err(fail)?;
        }
        Action::Work {
            from,
            made,
            took,
            stashes,
            ..
        } => {
            repo.restore_work(from, live).map_err(fail)?;
            if let Some(m) = made {
                repo.remove_files(&m.paths).map_err(fail)?;
            }
            if let Some(t) = took {
                repo.put_files(t).map_err(fail)?;
            }
            if let Some((list, _)) = stashes {
                repo.stash_set(list, live).map_err(fail)?;
            }
        }
        Action::Rename { from, to } => {
            repo.branch_rename(to, from, live).map_err(fail)?;
        }
        Action::Checkout {
            from_branch,
            from_sha,
            made,
            ..
        } => {
            match from_branch {
                Some(b) => repo.checkout(b, None, false, live),
                None => repo.checkout(from_sha, None, false, live),
            }
            .map_err(fail)?;
            if let Some(m) = made {
                let _ = repo.branch_delete(std::slice::from_ref(m), false, live);
            }
        }
        Action::Switch {
            from, made, work, ..
        } => {
            undo(repo, work, live)?;
            repo.point_head(from.0.as_deref(), &from.1).map_err(fail)?;
            if let Some(m) = made {
                let _ = repo.branch_delete(std::slice::from_ref(m), false, live);
            }
        }
        Action::Files { files, links, exec } => files_back(repo, files, links, exec)?,
        Action::Stashes { entries } => {
            for (sha, message) in entries.iter().rev() {
                repo.stash_store(sha, message, live).map_err(fail)?;
            }
        }
    }
    Ok(())
}

fn set_back(repo: &Repo, config: &[Changed]) -> Result<(), String> {
    for (key, was, _) in config {
        repo.set_config(key, was).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn put_back(repo: &Repo, refs: &[Moved]) -> Result<(), String> {
    repo.update_refs(refs, "braid undo")
        .map_err(|e| e.to_string())
}

/// The undo log, per checkout.
pub struct Log {
    dir: PathBuf,
    entries: Mutex<HashMap<PathBuf, Vec<Entry>>>,
}

impl Log {
    pub fn new(home: &Path) -> Self {
        Self {
            dir: home.join("undo"),
            entries: Mutex::new(HashMap::new()),
        }
    }

    fn file(&self, at: &Path) -> PathBuf {
        let key = braid_git::diff::fnv(&at.display().to_string());
        self.dir.join(format!("{key}.json"))
    }

    fn load(&self, at: &Path) -> Vec<Entry> {
        let mut map = lock(&self.entries);
        map.entry(at.to_path_buf())
            .or_insert_with(|| {
                std::fs::read_to_string(self.file(at))
                    .ok()
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default()
            })
            .clone()
    }

    fn save(&self, at: &Path, list: Vec<Entry>) {
        let _ = std::fs::create_dir_all(&self.dir);
        if let Ok(text) = serde_json::to_string(&list) {
            let _ = std::fs::write(self.file(at), text);
        }
        lock(&self.entries).insert(at.to_path_buf(), list);
    }

    pub fn push(&self, at: &Path, title: &str, action: Action) -> String {
        let id = ulid::Ulid::new().to_string();
        let mut list = self.load(at);
        list.insert(
            0,
            Entry {
                id: id.clone(),
                title: title.to_string(),
                time: crate::agents::now_ms(),
                action,
            },
        );
        list.truncate(KEEP);
        self.save(at, list);
        id
    }

    pub fn list(&self, at: &Path) -> Vec<Entry> {
        self.load(at)
    }

    pub fn get(&self, at: &Path, id: &str) -> Option<Entry> {
        self.load(at).into_iter().find(|e| e.id == id)
    }

    pub fn remove(&self, at: &Path, id: &str) {
        let mut list = self.load(at);
        list.retain(|e| e.id != id);
        self.save(at, list);
    }
}
