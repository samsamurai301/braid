//! Who or what wrote each line of a file: `git blame -w`, then the notes of
//! the commit each line came from, then the ledger for lines not committed
//! yet. Every answer carries an evidence grade, and a line without evidence
//! is unknown, never human.

use std::collections::HashMap;

use braid_git::{NOT_COMMITTED, Repo};
use serde::Serialize;

use crate::braid_note::BraidNote;
use crate::gitai::{Author, AuthorshipLog};
use crate::hash::{line_hash, similar};
use crate::ledger::{Ledger, Pending};
use crate::seal::read_notes;
use crate::{AgentId, Grade, Kind, Result};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LineAuthor {
    pub line: u32,
    pub text: String,
    pub kind: Kind,
    pub grade: Grade,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
    /// A person, when a note names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// None for lines not committed yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
}

/// Line counts by kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub ai: u64,
    pub mixed: u64,
    pub human: u64,
    pub unknown: u64,
}

impl Counts {
    pub fn total(&self) -> u64 {
        self.ai + self.mixed + self.human + self.unknown
    }

    pub fn add(&mut self, other: &Counts) {
        self.ai += other.ai;
        self.mixed += other.mixed;
        self.human += other.human;
        self.unknown += other.unknown;
    }
}

pub fn counts(lines: &[LineAuthor]) -> Counts {
    let mut c = Counts::default();
    for l in lines {
        match l.kind {
            Kind::Ai => c.ai += 1,
            Kind::Mixed => c.mixed += 1,
            Kind::Human => c.human += 1,
            Kind::Unknown => c.unknown += 1,
        }
    }
    c
}

struct Noted {
    ai: Option<AuthorshipLog>,
    braid: BraidNote,
    /// (path, line) → (key, kind)
    index: HashMap<(String, u32), (String, Kind)>,
}

impl Noted {
    fn load(repo: &Repo, commit: &str) -> Result<Noted> {
        let (ai, braid) = read_notes(repo, commit)?;
        let braid = braid.unwrap_or_default();
        let mut index = HashMap::new();
        for (path, line, key) in braid.mixed_lines() {
            index.insert((path, line), (key, Kind::Mixed));
        }
        if let Some(log) = &ai {
            for (path, line, key) in log.lines() {
                let kind = if key.starts_with("h_") {
                    Kind::Human
                } else {
                    Kind::Ai
                };
                index.insert((path.to_string(), line), (key.to_string(), kind));
            }
        }
        Ok(Noted { ai, braid, index })
    }
}

/// Blames `path` (repo-relative) at `rev`, or the working-tree file when
/// `rev` is None.
pub fn blame(
    ledger: Option<&Ledger>,
    repo: &Repo,
    path: &str,
    rev: Option<&str>,
) -> Result<Vec<LineAuthor>> {
    let in_history = match rev {
        Some(_) => true,
        None => repo.resolve("HEAD")?.is_some() && repo.show_file("HEAD", path)?.is_some(),
    };
    let blamed: Vec<braid_git::BlameLine> = if in_history {
        repo.blame(rev, path)?
    } else {
        // New file: every line is uncommitted.
        let full = repo.root().join(path);
        let bytes = std::fs::read(&full).map_err(|source| crate::Error::Io {
            path: full.clone(),
            source,
        })?;
        String::from_utf8_lossy(&bytes)
            .lines()
            .enumerate()
            .map(|(i, l)| braid_git::BlameLine {
                commit: NOT_COMMITTED.to_string(),
                orig_path: path.to_string(),
                orig_line: i as u32 + 1,
                final_line: i as u32 + 1,
                text: l.to_string(),
            })
            .collect()
    };

    let pending: Vec<Pending> = match (ledger, rev) {
        (Some(l), None) => l.pending(repo.root(), Some(path))?,
        _ => Vec::new(),
    };
    let mut used = vec![false; pending.len()];
    let mut notes: HashMap<String, Noted> = HashMap::new();
    let mut sessions: HashMap<String, Option<AgentId>> = HashMap::new();
    let mut out = Vec::with_capacity(blamed.len());

    for b in blamed {
        let mut author = LineAuthor {
            line: b.final_line,
            text: b.text.clone(),
            kind: Kind::Unknown,
            grade: Grade::U,
            agent: None,
            person: None,
            commit: None,
        };
        if b.commit == NOT_COMMITTED {
            let h = line_hash(&b.text);
            let hit = pending
                .iter()
                .enumerate()
                .find(|(i, p)| !used[*i] && p.hash == h)
                .map(|(i, p)| (i, p.kind))
                .or_else(|| {
                    pending
                        .iter()
                        .enumerate()
                        .find(|(i, p)| {
                            !used[*i] && p.kind != Kind::Human && similar(&b.text, p.sim, p.tokens)
                        })
                        .map(|(i, _)| (i, Kind::Mixed))
                });
            if let Some((i, kind)) = hit {
                used[i] = true;
                let p = &pending[i];
                author.kind = kind;
                author.grade = p.grade;
                author.agent = sessions
                    .entry(p.session.clone())
                    .or_insert_with(|| {
                        ledger
                            .and_then(|l| l.session(&p.session).ok().flatten())
                            .map(|s| s.agent)
                    })
                    .clone();
            }
            out.push(author);
            continue;
        }
        author.commit = Some(b.commit.clone());
        if !notes.contains_key(&b.commit) {
            notes.insert(b.commit.clone(), Noted::load(repo, &b.commit)?);
        }
        let Some(noted) = notes.get(&b.commit) else {
            out.push(author);
            continue;
        };
        if let Some((key, kind)) = noted.index.get(&(b.orig_path.clone(), b.orig_line)) {
            author.kind = *kind;
            author.grade = noted.braid.grade(key).unwrap_or(Grade::C);
            match noted.ai.as_ref().and_then(|l| l.author(key)) {
                Some(Author::Agent(a)) => author.agent = Some(a),
                Some(Author::Human(p)) => author.person = Some(p),
                None => author.agent = noted.braid.session(key).map(|s| s.agent.clone()),
            }
        }
        out.push(author);
    }
    Ok(out)
}
