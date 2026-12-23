//! Which sessions wrote which commits, both ways, from the sealed notes
//! alone (ADR-014). The notes are the record: they follow a commit through
//! amend, rebase, squash and cherry-pick, so the links do too.

use std::collections::{BTreeMap, HashMap};

use braid_git::Repo;

use crate::braid_note::BraidNote;
use crate::gitai::{AgentId, Author, AuthorshipLog, session_of};
use crate::ranges::Ranges;
use crate::seal::read_notes;
use crate::{AI_REF, BRAID_REF, Grade, Result};

/// One session's part in one commit.
#[derive(Clone, Debug, PartialEq)]
pub struct Share {
    /// The session's key (`s_…`), or another tool's own key.
    pub key: String,
    pub agent: AgentId,
    /// Braid's session ID, when Braid saw the session live.
    pub session: Option<String>,
    pub grade: Grade,
    /// Lines as the agent wrote them.
    pub lines: u64,
    /// Lines a person then changed.
    pub mixed: u64,
}

/// The sessions with lines in `commit`, the largest part first.
pub fn in_commit(repo: &Repo, commit: &str) -> Result<Vec<Share>> {
    let (ai, braid) = read_notes(repo, commit)?;
    let braid = braid.unwrap_or_default();
    let mut out: Vec<Share> = counted(ai.as_ref(), &braid)
        .into_iter()
        .filter_map(|(key, (lines, mixed))| {
            let known = braid.session(&key);
            let agent = match ai.as_ref().and_then(|l| l.author(&key)) {
                Some(Author::Agent(a)) => a,
                _ => known?.agent.clone(),
            };
            Some(Share {
                grade: known.map_or(Grade::C, |s| s.grade),
                session: known.and_then(|s| s.session.clone()),
                agent,
                lines,
                mixed,
                key,
            })
        })
        .collect();
    out.sort_by(|a, b| {
        (b.lines + b.mixed)
            .cmp(&(a.lines + a.mixed))
            .then_with(|| a.key.cmp(&b.key))
    });
    Ok(out)
}

/// Session → (its lines, its lines a person changed). People are left out.
fn counted(ai: Option<&AuthorshipLog>, braid: &BraidNote) -> BTreeMap<String, (u64, u64)> {
    let mut out: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let session = |key: &str| (!key.starts_with("h_")).then(|| session_of(key).to_string());
    for (_, entries) in ai.iter().flat_map(|l| &l.files) {
        for e in entries {
            if let Some(s) = session(&e.key) {
                out.entry(s).or_default().0 += e.ranges.len();
            }
        }
    }
    for by_key in braid.mixed.values() {
        for (key, ranges) in by_key {
            if let (Some(s), Ok(r)) = (session(key), ranges.parse::<Ranges>()) {
                out.entry(s).or_default().1 += r.len();
            }
        }
    }
    out
}

/// A commit that holds a session's lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    pub commit: String,
    pub lines: u64,
    pub mixed: u64,
}

/// A repo's notes, read once and kept: later reads take only the notes
/// that changed.
#[derive(Debug, Default)]
pub struct Links {
    tips: [Option<String>; 2],
    notes: HashMap<String, Noted>,
}

#[derive(Debug, Default)]
struct Noted {
    blobs: [Option<String>; 2],
    sessions: BTreeMap<String, (u64, u64)>,
}

impl Links {
    /// Catches up with the repo's notes.
    pub fn refresh(&mut self, repo: &Repo) -> Result<()> {
        let refs = [AI_REF, BRAID_REF];
        let tips = [repo.ref_target(refs[0])?, repo.ref_target(refs[1])?];
        if tips == self.tips {
            return Ok(());
        }
        let mut now: HashMap<String, [Option<String>; 2]> = HashMap::new();
        for (i, r) in refs.iter().enumerate() {
            for (blob, commit) in repo.note_list(r)? {
                now.entry(commit).or_default()[i] = Some(blob);
            }
        }
        self.notes.retain(|commit, _| now.contains_key(commit));
        let stale: Vec<(String, [Option<String>; 2])> = now
            .into_iter()
            .filter(|(commit, blobs)| self.notes.get(commit).is_none_or(|n| n.blobs != *blobs))
            .collect();
        // In parts, so a first read of a long history doesn't hold every
        // note's text at once.
        for part in stale.chunks(500) {
            let specs: Vec<String> = part
                .iter()
                .flat_map(|(_, b)| b.iter().flatten().cloned())
                .collect();
            let mut texts = repo.blobs(&specs)?.into_iter();
            for (commit, blobs) in part {
                let mut next = |b: &Option<String>| b.as_ref().and_then(|_| texts.next().flatten());
                let ai = next(&blobs[0]).and_then(|t| AuthorshipLog::parse(&t).ok());
                let braid = next(&blobs[1])
                    .and_then(|t| BraidNote::parse(&t).ok())
                    .unwrap_or_default();
                self.notes.insert(
                    commit.clone(),
                    Noted {
                        blobs: blobs.clone(),
                        sessions: counted(ai.as_ref(), &braid),
                    },
                );
            }
        }
        self.tips = tips;
        Ok(())
    }

    /// Every noted commit with an agent's lines, replaced ones too.
    pub fn all(&self) -> Vec<Written> {
        self.notes
            .iter()
            .filter(|(_, n)| !n.sessions.is_empty())
            .map(|(commit, n)| Written {
                commit: commit.clone(),
                lines: n.sessions.values().map(|s| s.0).sum(),
                mixed: n.sessions.values().map(|s| s.1).sum(),
            })
            .collect()
    }

    /// Every noted commit with lines of the session, replaced ones too:
    /// ask [`Repo::live_commits`] which still count.
    pub fn of_session(&self, key: &str) -> Vec<Written> {
        self.notes
            .iter()
            .filter_map(|(commit, n)| {
                let (lines, mixed) = *n.sessions.get(key)?;
                Some(Written {
                    commit: commit.clone(),
                    lines,
                    mixed,
                })
            })
            .collect()
    }
}
