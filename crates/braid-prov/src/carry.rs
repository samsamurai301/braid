//! What each git hook means for provenance (ADR-012).
//!
//! - `post-commit`: seal the new commit from the ledger. A cherry-pick also
//!   takes its source commit (`CHERRY_PICK_HEAD`, else the `-x` line, else
//!   a noted commit with the same author and date), including one finished
//!   after a conflict; a commit after `reset` may take the commits the
//!   reset dropped. During a rebase nothing happens here.
//! - `post-rewrite`: seal every rewritten commit again from the commits it
//!   replaced, by content. An `amend` inside a rebase is skipped: the
//!   rebase's own mapping, at its end, covers it. A rebase also seals the
//!   commits made at its stops, which the mapping leaves out.
//! - `post-merge` after `merge --squash`: the squashed commits' attributions
//!   go back into the ledger, so the commit that follows picks them up.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use braid_git::Repo;
use serde::{Deserialize, Serialize};

use crate::gitai::AuthorshipLog;
use crate::ledger::{Ledger, RestoredLine};
use crate::seal::{SealReport, Sources, attributed, seal, seal_commit};
use crate::{AI_REF, BRAID_REF, Kind, Result};

/// A git hook, as `braid git-hook` passes it on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "hook", rename_all = "kebab-case")]
pub enum GitHook {
    PostCommit,
    /// `kind` is `amend` or `rebase`; `mapping` is git's stdin.
    PostRewrite {
        kind: String,
        mapping: String,
    },
    /// `squash` is git's flag.
    PostMerge {
        squash: bool,
    },
}

impl GitHook {
    /// Builds the event from a hook's name, arguments and stdin.
    pub fn from_args(name: &str, args: &[String], stdin: &str) -> Option<GitHook> {
        Some(match name {
            "post-commit" => GitHook::PostCommit,
            "post-rewrite" => GitHook::PostRewrite {
                kind: args.first().cloned().unwrap_or_default(),
                mapping: stdin.to_string(),
            },
            "post-merge" => GitHook::PostMerge {
                squash: args.first().is_some_and(|a| a == "1"),
            },
            _ => return None,
        })
    }
}

/// Runs a hook's provenance work. Returns what was sealed.
pub fn handle(ledger: Option<&Ledger>, repo: &Repo, hook: &GitHook) -> Result<Vec<SealReport>> {
    match hook {
        GitHook::PostCommit => Ok(post_commit(ledger, repo)?.into_iter().collect()),
        GitHook::PostRewrite { kind, mapping } => post_rewrite(ledger, repo, kind, mapping),
        GitHook::PostMerge { squash } => {
            if *squash {
                post_squash_merge(ledger, repo)?;
            }
            Ok(Vec::new())
        }
    }
}

pub fn rebase_in_progress(repo: &Repo) -> Result<bool> {
    Ok(rebasing(&repo.git_dir()?))
}

fn rebasing(git_dir: &Path) -> bool {
    git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists()
}

pub fn post_commit(ledger: Option<&Ledger>, repo: &Repo) -> Result<Option<SealReport>> {
    let git_dir = repo.git_dir()?;
    if rebasing(&git_dir) {
        return Ok(None);
    }
    // One call for HEAD and its facts; only a failure asks whether there
    // is a HEAD at all.
    let meta = match repo.commit_meta("HEAD") {
        Ok(meta) => meta,
        Err(e) => {
            return match repo.resolve("HEAD")? {
                None => Ok(None),
                Some(_) => Err(e.into()),
            };
        }
    };
    let head = meta.sha.clone();
    let reflog = repo.reflog(24)?;
    let subject = reflog
        .first()
        .filter(|(sha, _)| *sha == head)
        .map(|(_, s)| s.as_str())
        .unwrap_or("");
    if subject.starts_with("commit (amend)") {
        // post-rewrite follows with the old commit; it seals there.
        return Ok(None);
    }
    let parent = meta.parents.first().cloned();

    // Already sealed (braidd sealed it and then the shim did, or a hook ran
    // twice): its own notes are the answer, so sealing again changes
    // nothing. The ledger's lines for it were spent the first time.
    if repo.note(BRAID_REF, &head)?.is_some() {
        return Ok(Some(seal_commit(
            ledger,
            repo,
            &meta,
            std::slice::from_ref(&head),
            Sources::Certain,
        )?));
    }

    // A cherry-pick that went through has `CHERRY_PICK_HEAD` and a
    // `cherry-pick: …` reflog entry. One that stopped on a conflict is
    // finished by `git commit` or `cherry-pick --continue`, which remove
    // `CHERRY_PICK_HEAD` before post-commit runs and log `commit
    // (cherry-pick): …`.
    let mut picked = std::fs::read_to_string(git_dir.join("CHERRY_PICK_HEAD"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    // A `-x` line may name a commit this clone never had.
    if picked.is_none()
        && let Some(sha) = picked_from(&meta.message)
        && repo.resolve(&sha)?.is_some()
    {
        picked = Some(sha);
    }
    if subject.starts_with("cherry-pick")
        || subject.starts_with("commit (cherry-pick)")
        || picked.is_some()
    {
        let sources = match picked {
            Some(p) => vec![p],
            None => same_author_and_date(repo, &meta, parent.as_deref())?,
        };
        return Ok(Some(seal_commit(
            ledger,
            repo,
            &meta,
            &sources,
            Sources::Certain,
        )?));
    }

    // A reset before this commit (`reset --soft HEAD~3`, then commit) may
    // have dropped commits whose lines this one now holds.
    let mut tips = Vec::new();
    for (i, (_, s)) in reflog.iter().enumerate().skip(1) {
        if !s.starts_with("reset: moving to") {
            break;
        }
        if let Some((tip, _)) = reflog.get(i + 1) {
            tips.push(tip.clone());
        }
    }
    let mut sources = Vec::new();
    if !tips.is_empty() {
        let noted = noted(repo)?;
        let include: Vec<&str> = tips.iter().map(String::as_str).collect();
        let exclude: Vec<&str> = parent.iter().map(String::as_str).collect();
        let mut dropped = repo.rev_list(&include, &exclude, 500)?;
        dropped.retain(|c| noted.contains(c) && *c != head);
        dropped.reverse();
        sources = dropped;
    }
    Ok(Some(seal_commit(
        ledger,
        repo,
        &meta,
        &sources,
        Sources::Likely,
    )?))
}

/// The source `cherry-pick -x` names in the message: the last
/// `(cherry picked from commit <sha>)` line.
fn picked_from(message: &str) -> Option<String> {
    message.lines().rev().find_map(|l| {
        let sha = l
            .trim()
            .strip_prefix("(cherry picked from commit ")?
            .strip_suffix(')')?;
        (sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())).then(|| sha.to_string())
    })
}

/// Noted commits with this commit's author and author date that aren't
/// already in its history: where a cherry-pick without `CHERRY_PICK_HEAD`
/// came from.
fn same_author_and_date(
    repo: &Repo,
    meta: &braid_git::CommitMeta,
    parent: Option<&str>,
) -> Result<Vec<String>> {
    let noted: Vec<String> = noted(repo)?.into_iter().collect();
    let mut out = Vec::new();
    for (sha, author, at) in repo.author_idents(&noted)? {
        if sha == meta.sha || author != meta.author || at != meta.author_time {
            continue;
        }
        if let Some(p) = parent
            && repo.is_ancestor(&sha, p)?
        {
            continue;
        }
        out.push(sha);
    }
    Ok(out)
}

fn noted(repo: &Repo) -> Result<HashSet<String>> {
    let mut all: HashSet<String> = repo.noted_commits(AI_REF)?.into_iter().collect();
    all.extend(repo.noted_commits(BRAID_REF)?);
    Ok(all)
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A commit to seal and the commits it was made from, oldest first.
type ToSeal = (String, Vec<String>);

/// Every commit a rebase made, oldest first, with the commits to seal each
/// from. git's mapping names only the commit HEAD was on when each pick
/// ended: commits made at a stop (`edit`, `break`, a conflict), such as
/// the halves of a split commit, aren't in it, and the original maps to
/// the last of them. A commit the mapping leaves out takes the sources of
/// the next one it names, which is the pick it was made during; one after
/// the last named commit has none but the ledger. None when the rebase's
/// state can't be read: then only the mapping is sealed.
fn rebase_order(repo: &Repo, groups: &[ToSeal]) -> Result<Option<Vec<ToSeal>>> {
    let git_dir = repo.git_dir()?;
    let Some(state) = ["rebase-merge", "rebase-apply"]
        .iter()
        .map(|d| git_dir.join(d))
        .find(|d| d.is_dir())
    else {
        return Ok(None);
    };
    let read = |name: &str| {
        std::fs::read_to_string(state.join(name))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| is_sha(s))
    };
    let (Some(onto), Some(orig)) = (read("onto"), read("orig-head")) else {
        return Ok(None);
    };
    // What HEAD has that neither the base nor the branch before the rebase
    // had: what this rebase made.
    let mut made = repo.rev_list_topo(&["HEAD"], &[&onto, &orig], 10_000)?;
    made.reverse();
    let mapped: HashMap<&str, &Vec<String>> = groups.iter().map(|(n, o)| (n.as_str(), o)).collect();
    let mut out: Vec<ToSeal> = Vec::new();
    for (i, commit) in made.iter().enumerate() {
        let sources = match mapped.get(commit.as_str()) {
            Some(olds) => olds.to_vec(),
            None => made[i + 1..]
                .iter()
                .find_map(|n| mapped.get(n.as_str()))
                .map(|olds| olds.to_vec())
                .unwrap_or_default(),
        };
        out.push((commit.clone(), sources));
    }
    // Anything the mapping names that HEAD doesn't have, as before.
    let made: HashSet<&String> = made.iter().collect();
    for (new, olds) in groups {
        if !made.contains(new) && repo.resolve(new)?.is_some() {
            out.push((new.clone(), olds.clone()));
        }
    }
    Ok(Some(out))
}

pub fn post_rewrite(
    ledger: Option<&Ledger>,
    repo: &Repo,
    kind: &str,
    mapping: &str,
) -> Result<Vec<SealReport>> {
    if kind == "amend" && rebase_in_progress(repo)? {
        return Ok(Vec::new());
    }
    // old → new, grouped by new in the order git gave them (a squash maps
    // several old commits to one new one).
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for line in mapping.lines() {
        let mut parts = line.split_whitespace();
        let (Some(old), Some(new)) = (parts.next(), parts.next()) else {
            continue;
        };
        match groups.iter_mut().find(|(n, _)| n == new) {
            Some((_, olds)) => olds.push(old.to_string()),
            None => groups.push((new.to_string(), vec![old.to_string()])),
        }
    }
    let mut out = Vec::new();
    let order = match kind {
        "rebase" => rebase_order(repo, &groups)?,
        _ => None,
    };
    match order {
        Some(order) => {
            for (commit, sources) in order {
                out.push(seal(ledger, repo, &commit, &sources, Sources::Replaced)?);
            }
        }
        None => {
            for (new, olds) in &groups {
                if repo.resolve(new)?.is_none() {
                    continue;
                }
                out.push(seal(ledger, repo, new, olds, Sources::Replaced)?);
            }
        }
    }
    if kind == "amend" {
        // The standard: the old commit's note goes, now that the new one
        // carries it. One Braid couldn't read (so couldn't carry) stays.
        for (new, olds) in &groups {
            for old in olds.iter().filter(|o| *o != new) {
                let mut notes = repo.notes_of(&[AI_REF, BRAID_REF], old)?.into_iter();
                let (ai, braid) = (notes.next().flatten(), notes.next().flatten());
                if ai.is_some_and(|t| AuthorshipLog::parse(&t).is_ok()) {
                    repo.remove_note(AI_REF, old)?;
                }
                if braid.is_some() {
                    repo.remove_note(BRAID_REF, old)?;
                }
            }
        }
    }
    Ok(out)
}

/// `merge --squash`: the squashed commits' attributed lines become pending
/// again in this worktree. Returns how many lines.
pub fn post_squash_merge(ledger: Option<&Ledger>, repo: &Repo) -> Result<usize> {
    let Some(ledger) = ledger else { return Ok(0) };
    let msg = std::fs::read_to_string(repo.git_dir()?.join("SQUASH_MSG")).unwrap_or_default();
    let mut commits: Vec<String> = msg
        .lines()
        .filter_map(|l| l.strip_prefix("commit "))
        .map(str::trim)
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string)
        .collect();
    // SQUASH_MSG lists the newest first; restore the oldest first so the
    // newest is matched first.
    commits.reverse();
    let mut total = 0;
    for c in commits {
        let lines: Vec<RestoredLine> = attributed(repo, &c)?
            .into_iter()
            .filter(|a| a.kind != Kind::Human && a.key.starts_with("s_"))
            .map(|a| {
                if let Some(agent) = &a.agent {
                    let session = a.key.split("::").next().unwrap_or(&a.key).to_string();
                    let _ = ledger.record_session(&crate::SessionInfo {
                        key: session,
                        agent: agent.clone(),
                        braid_session: a.braid_session.clone(),
                    });
                }
                let (session, trace) = a
                    .key
                    .split_once("::")
                    .map(|(s, t)| (s.to_string(), t.to_string()))
                    .unwrap_or_else(|| (a.key.clone(), String::new()));
                RestoredLine {
                    path: a.path,
                    hash: a.hash,
                    sim: a.sim,
                    tokens: a.tokens,
                    kind: a.kind,
                    grade: a.grade,
                    session,
                    trace,
                }
            })
            .collect();
        total += lines.len();
        ledger.restore(repo.root(), &lines)?;
    }
    Ok(total)
}
