//! Sealing: the lines a commit adds, matched by content against the ledger
//! and against the commits it was made from, written as notes.
//!
//! Matching order for each added line, first hit wins:
//! 1. a pending ledger line with the same hash in the same file (newest
//!    first);
//! 2. a source commit's attributed line with the same hash in the same file
//!    (newest source first: "the last session wins");
//! 3. the same, in a file this commit doesn't touch (moved or renamed);
//! 4. a pending or source AI line it closely resembles: mixed;
//! 5. nothing: no claim, the line stays unknown.

use std::collections::{BTreeMap, HashMap, HashSet};

use braid_git::Repo;

use crate::braid_note::{BraidNote, BraidSession};
use crate::gitai::{Author, AuthorshipLog, Entry, HumanRecord, SessionRecord};
use crate::hash::{line_hash, simhash, similar, tokens};
use crate::ledger::{Ledger, Pending};
use crate::ranges::Ranges;
use crate::{AI_REF, AgentId, BRAID_REF, Grade, Kind, Result};

/// What sealing one commit found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SealReport {
    pub commit: String,
    pub ai: u64,
    pub mixed: u64,
    pub human: u64,
    pub unknown: u64,
    /// Files with any attributed line.
    pub files: Vec<String>,
}

impl SealReport {
    pub fn attributed(&self) -> u64 {
        self.ai + self.mixed + self.human
    }
}

/// A line some earlier commit's notes attribute.
#[derive(Clone, Debug)]
pub struct Attributed {
    pub path: String,
    pub hash: i64,
    pub sim: i64,
    pub tokens: usize,
    pub kind: Kind,
    pub grade: Grade,
    /// The attestation key (`s_…::t_…` or `h_…`).
    pub key: String,
    pub agent: Option<AgentId>,
    pub person: Option<String>,
    pub braid_session: Option<String>,
}

/// Reads both notes of a commit, if they parse.
pub fn read_notes(repo: &Repo, commit: &str) -> Result<(Option<AuthorshipLog>, Option<BraidNote>)> {
    let ai = repo
        .note(AI_REF, commit)?
        .and_then(|t| AuthorshipLog::parse(&t).ok());
    let braid = repo
        .note(BRAID_REF, commit)?
        .and_then(|t| BraidNote::parse(&t).ok());
    Ok((ai, braid))
}

/// Every line a commit's notes attribute, with its content hash.
pub fn attributed(repo: &Repo, commit: &str) -> Result<Vec<Attributed>> {
    let (ai, braid) = read_notes(repo, commit)?;
    let braid = braid.unwrap_or_default();
    let mut by_path: BTreeMap<String, Vec<(u32, String, Kind)>> = BTreeMap::new();
    if let Some(log) = &ai {
        for (path, line, key) in log.lines() {
            let kind = if key.starts_with("h_") {
                Kind::Human
            } else {
                Kind::Ai
            };
            by_path
                .entry(path.to_string())
                .or_default()
                .push((line, key.to_string(), kind));
        }
    }
    for (path, line, key) in braid.mixed_lines() {
        by_path
            .entry(path)
            .or_default()
            .push((line, key, Kind::Mixed));
    }
    let mut out = Vec::new();
    for (path, claims) in by_path {
        let Some(bytes) = repo.show_file(commit, &path)? else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        for (line, key, kind) in claims {
            let Some(content) = lines.get(line.saturating_sub(1) as usize) else {
                continue;
            };
            let (agent, person) = match ai.as_ref().and_then(|l| l.author(&key)) {
                Some(Author::Agent(a)) => (Some(a), None),
                Some(Author::Human(p)) => (None, Some(p)),
                None => (braid.session(&key).map(|s| s.agent.clone()), None),
            };
            let grade = braid.grade(&key).unwrap_or(Grade::C);
            out.push(Attributed {
                path: path.clone(),
                hash: line_hash(content),
                sim: simhash(content),
                tokens: tokens(content).len(),
                kind,
                grade,
                braid_session: braid.session(&key).and_then(|s| s.session.clone()),
                key,
                agent,
                person,
            });
        }
    }
    Ok(out)
}

#[derive(Clone, Debug)]
struct Claim {
    kind: Kind,
    grade: Grade,
    key: String,
    agent: Option<AgentId>,
    person: Option<String>,
    braid_session: Option<String>,
}

/// How to treat the source commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sources {
    /// They are what this commit was made from (rebase, amend, cherry-pick).
    Certain,
    /// They might be (a `reset` before the commit): use them only if most
    /// of their attributed lines are in this commit.
    Likely,
}

/// Seals `commit`: matches its added lines and writes (or removes) its
/// notes. `sources` are commits it was made from, oldest first.
pub fn seal(
    ledger: Option<&Ledger>,
    repo: &Repo,
    commit: &str,
    sources: &[String],
    how: Sources,
) -> Result<SealReport> {
    let meta = repo.commit_meta(commit)?;
    let added = repo.added_lines(meta.parents.first().map(String::as_str), &meta.sha)?;
    let worktree = repo.root().to_path_buf();

    let mut pending: Vec<Pending> = match ledger {
        Some(l) => l.pending(&worktree, None)?,
        None => Vec::new(),
    };
    let mut source_lines: Vec<Attributed> = Vec::new();
    for s in sources.iter().rev() {
        source_lines.extend(attributed(repo, s)?);
    }

    let mut result = match_lines(&added, &mut pending, &source_lines, ledger);
    if how == Sources::Likely && !source_lines.is_empty() {
        let ai_sources = source_lines
            .iter()
            .filter(|a| a.kind != Kind::Human)
            .count();
        if result.from_sources * 2 < ai_sources {
            // Mostly not here: an unrelated reset. Don't borrow from it.
            let mut fresh = match ledger {
                Some(l) => l.pending(&worktree, None)?,
                None => Vec::new(),
            };
            result = match_lines(&added, &mut fresh, &[], ledger);
        }
    }

    let report = write_notes(repo, &meta.sha, &result.claims, ledger)?;
    if let Some(l) = ledger {
        l.consume(&result.consumed)?;
        let touched: HashSet<&str> = added.iter().map(|a| a.path.as_str()).collect();
        for path in touched {
            let present = present_hashes(&worktree.join(path));
            l.prune(&worktree, path, &present)?;
        }
    }
    Ok(SealReport {
        commit: meta.sha,
        unknown: result.unknown,
        ..report
    })
}

/// Line hash → count of the file as it is on disk now.
pub fn present_hashes(path: &std::path::Path) -> HashMap<i64, usize> {
    let mut out = HashMap::new();
    if let Ok(bytes) = std::fs::read(path) {
        for l in String::from_utf8_lossy(&bytes).lines() {
            *out.entry(line_hash(l)).or_default() += 1;
        }
    }
    out
}

struct Matched {
    /// path → line → claim
    claims: BTreeMap<String, BTreeMap<u32, Claim>>,
    consumed: Vec<i64>,
    from_sources: usize,
    unknown: u64,
}

fn match_lines(
    added: &[braid_git::AddedLines],
    pending: &mut [Pending],
    sources: &[Attributed],
    ledger: Option<&Ledger>,
) -> Matched {
    let mut pending_by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, p) in pending.iter().enumerate() {
        pending_by_path.entry(p.path.as_str()).or_default().push(i);
    }
    let mut source_by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut source_by_hash: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, a) in sources.iter().enumerate() {
        source_by_path.entry(a.path.as_str()).or_default().push(i);
        source_by_hash.entry(a.hash).or_default().push(i);
    }
    let mut used_pending = vec![false; pending.len()];
    let mut used_source = vec![false; sources.len()];
    let touched: HashSet<&str> = added.iter().map(|a| a.path.as_str()).collect();
    let mut claims: BTreeMap<String, BTreeMap<u32, Claim>> = BTreeMap::new();
    let mut from_sources = 0;
    let mut unknown = 0;
    let mut sessions: HashMap<String, Option<AgentId>> = HashMap::new();
    let mut agent_of = |session: &str| -> Option<AgentId> {
        if let Some(a) = sessions.get(session) {
            return a.clone();
        }
        let a = ledger
            .and_then(|l| l.session(session).ok().flatten())
            .map(|s| s.agent);
        sessions.insert(session.to_string(), a.clone());
        a
    };
    let source_claim = |a: &Attributed, kind: Kind| Claim {
        kind,
        grade: a.grade,
        key: a.key.clone(),
        agent: a.agent.clone(),
        person: a.person.clone(),
        braid_session: a.braid_session.clone(),
    };
    let empty: Vec<usize> = Vec::new();

    for file in added {
        let paths: Vec<&str> = std::iter::once(file.path.as_str())
            .chain(file.old_path.as_deref())
            .collect();
        let pend: Vec<usize> = paths
            .iter()
            .flat_map(|p| pending_by_path.get(p).unwrap_or(&empty).iter().copied())
            .collect();
        let src: Vec<usize> = {
            let mut v: Vec<usize> = paths
                .iter()
                .flat_map(|p| source_by_path.get(p).unwrap_or(&empty).iter().copied())
                .collect();
            // Newest source first, across both paths.
            v.sort_unstable();
            v
        };
        for (line_no, text) in &file.lines {
            let h = line_hash(text);
            let mut claim: Option<Claim> = None;
            // 1. The ledger, same file.
            if let Some(&i) = pend
                .iter()
                .find(|&&i| !used_pending[i] && pending[i].hash == h)
            {
                used_pending[i] = true;
                let p = &pending[i];
                claim = Some(Claim {
                    kind: p.kind,
                    grade: p.grade,
                    key: p.key(),
                    agent: agent_of(&p.session),
                    person: None,
                    braid_session: None,
                });
            }
            // 2. Sources, same file; 3. sources, a file this commit doesn't touch.
            if claim.is_none() {
                let hit = src
                    .iter()
                    .copied()
                    .find(|&i| !used_source[i] && sources[i].hash == h)
                    .or_else(|| {
                        source_by_hash.get(&h).and_then(|v| {
                            v.iter().copied().find(|&i| {
                                !used_source[i] && !touched.contains(sources[i].path.as_str())
                            })
                        })
                    });
                if let Some(i) = hit {
                    used_source[i] = true;
                    from_sources += 1;
                    claim = Some(source_claim(&sources[i], sources[i].kind));
                }
            }
            // 4. Close to an AI line nothing else matched: an agent wrote it,
            // a person changed it.
            if claim.is_none()
                && let Some(&i) = pend.iter().find(|&&i| {
                    !used_pending[i]
                        && pending[i].kind != Kind::Human
                        && similar(text, pending[i].sim, pending[i].tokens)
                })
            {
                used_pending[i] = true;
                let p = &pending[i];
                claim = Some(Claim {
                    kind: Kind::Mixed,
                    grade: p.grade,
                    key: p.key(),
                    agent: agent_of(&p.session),
                    person: None,
                    braid_session: None,
                });
            }
            if claim.is_none()
                && let Some(&i) = src.iter().find(|&&i| {
                    !used_source[i]
                        && sources[i].kind != Kind::Human
                        && similar(text, sources[i].sim, sources[i].tokens)
                })
            {
                used_source[i] = true;
                from_sources += 1;
                claim = Some(source_claim(&sources[i], Kind::Mixed));
            }
            match claim {
                Some(c) => {
                    claims
                        .entry(file.path.clone())
                        .or_default()
                        .insert(*line_no, c);
                }
                None => unknown += 1,
            }
        }
    }
    let consumed = pending
        .iter()
        .enumerate()
        .filter(|(i, _)| used_pending[*i])
        .map(|(_, p)| p.id)
        .collect();
    Matched {
        claims,
        consumed,
        from_sources,
        unknown,
    }
}

fn write_notes(
    repo: &Repo,
    sha: &str,
    claims: &BTreeMap<String, BTreeMap<u32, Claim>>,
    ledger: Option<&Ledger>,
) -> Result<SealReport> {
    let mut log = AuthorshipLog::new(sha);
    let mut braid = BraidNote::default();
    let mut report = SealReport::default();
    for (path, lines) in claims {
        let mut ai: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        let mut mixed: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        for (line, c) in lines {
            match c.kind {
                Kind::Ai | Kind::Human => ai.entry(c.key.as_str()).or_default().push(*line),
                Kind::Mixed => mixed.entry(c.key.as_str()).or_default().push(*line),
                Kind::Unknown => {}
            }
            match c.kind {
                Kind::Ai => report.ai += 1,
                Kind::Mixed => report.mixed += 1,
                Kind::Human => report.human += 1,
                Kind::Unknown => {}
            }
            let session = c.key.split("::").next().unwrap_or(&c.key).to_string();
            match (c.kind, &c.agent, &c.person) {
                (Kind::Human, _, Some(person)) => {
                    log.meta.humans.insert(
                        c.key.clone(),
                        HumanRecord {
                            author: person.clone(),
                            extra: Default::default(),
                        },
                    );
                }
                (Kind::Ai | Kind::Mixed, Some(agent), _) => {
                    if c.kind == Kind::Ai && c.key.starts_with("s_") {
                        log.meta
                            .sessions
                            .entry(session.clone())
                            .or_insert_with(|| SessionRecord {
                                agent_id: agent.clone(),
                                human_author: None,
                                custom_attributes: None,
                                extra: Default::default(),
                            });
                    }
                    // Only grades Braid itself vouches for go in its note;
                    // another tool's sessions stay grade C when read back.
                    if c.grade != Grade::C {
                        let braid_session = c.braid_session.clone().or_else(|| {
                            ledger
                                .and_then(|l| l.session(&session).ok().flatten())
                                .and_then(|s| s.braid_session)
                        });
                        braid.sessions.entry(session).or_insert(BraidSession {
                            grade: c.grade,
                            agent: agent.clone(),
                            session: braid_session,
                        });
                    }
                }
                _ => {}
            }
        }
        if !ai.is_empty() {
            log.files.push((
                path.clone(),
                ai.into_iter()
                    .map(|(k, l)| Entry {
                        key: k.to_string(),
                        ranges: Ranges::from_lines(l),
                    })
                    .collect(),
            ));
        }
        for (k, l) in mixed {
            braid
                .mixed
                .entry(path.clone())
                .or_default()
                .insert(k.to_string(), Ranges::from_lines(l).to_string());
        }
        if !lines.is_empty() {
            report.files.push(path.clone());
        }
    }
    if log.files.is_empty() {
        repo.remove_note(AI_REF, sha)?;
    } else {
        repo.set_note(AI_REF, sha, &log.to_text())?;
    }
    if braid.is_empty() {
        repo.remove_note(BRAID_REF, sha)?;
    } else {
        repo.set_note(BRAID_REF, sha, &braid.to_text())?;
    }
    Ok(report)
}
