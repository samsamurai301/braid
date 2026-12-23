//! Who or what wrote each line of a file: `git blame -w`, then the notes of
//! the commit each line came from, then the ledger for lines not committed
//! yet. Every answer carries an evidence grade, and a line without evidence
//! is unknown, never human.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use braid_git::{NOT_COMMITTED, Repo};
use serde::Serialize;

use crate::braid_note::BraidNote;
use crate::gitai::{Author, AuthorshipLog};
use crate::hash::{ByHash, Fingerprint, FuzzyIndex, line_hash};
use crate::ledger::{Ledger, Pending};
use crate::ranges::Ranges;
use crate::seal::read_notes;
use crate::{AI_REF, AgentId, BRAID_REF, Grade, Kind, Result};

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

/// Who wrote the lines one commit added, from its notes.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct CommitShare {
    #[serde(flatten)]
    pub lines: Counts,
    /// Agents and people the notes name, most lines first.
    pub agents: Vec<String>,
    pub people: Vec<String>,
    pub sessions: usize,
    /// The weakest evidence behind a claim here; None without a claim.
    pub grade: Option<Grade>,
}

/// Counts the lines `commit` added over `parent` by who wrote them. None
/// when no note claims one of them: they are all unknown.
pub fn commit_share(
    repo: &Repo,
    commit: &str,
    parent: Option<&str>,
) -> Result<Option<CommitShare>> {
    let noted = Noted::load(repo, commit)?;
    if noted.index.is_empty() {
        return Ok(None);
    }
    let mut out = CommitShare::default();
    let mut agents: HashMap<String, u64> = HashMap::new();
    let mut people: HashMap<String, u64> = HashMap::new();
    let mut sessions: HashSet<&str> = HashSet::new();
    for file in repo.added_lines(parent, commit)? {
        for (line, _) in &file.lines {
            let Some((key, kind)) = noted.claim(&file.path, *line) else {
                out.lines.unknown += 1;
                continue;
            };
            match kind {
                Kind::Ai => out.lines.ai += 1,
                Kind::Mixed => out.lines.mixed += 1,
                Kind::Human => out.lines.human += 1,
                Kind::Unknown => out.lines.unknown += 1,
            }
            let (grade, author) = noted.who(key);
            out.grade = out.grade.max(Some(grade));
            match author {
                Some(Author::Agent(a)) => *agents.entry(a.tool_name()).or_default() += 1,
                Some(Author::Human(p)) => *people.entry(p).or_default() += 1,
                None => {}
            }
            if kind != Kind::Human {
                sessions.insert(crate::gitai::session_of(key));
            }
        }
    }
    if out.grade.is_none() {
        return Ok(None);
    }
    let by_lines = |m: HashMap<String, u64>| {
        let mut v: Vec<(String, u64)> = m.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.into_iter().map(|(name, _)| name).collect()
    };
    out.sessions = sessions.len();
    out.agents = by_lines(agents);
    out.people = by_lines(people);
    Ok(Some(out))
}

struct Noted {
    ai: Option<AuthorshipLog>,
    braid: BraidNote,
    /// path → (lines, key, kind), in order of precedence: the last that
    /// holds a line wins, and Git AI lines come after mixed ones. Kept as
    /// runs, so a note's line count costs nothing.
    index: HashMap<String, Vec<(Ranges, String, Kind)>>,
}

impl Noted {
    fn load(repo: &Repo, commit: &str) -> Result<Noted> {
        let (ai, braid) = read_notes(repo, commit)?;
        Ok(Noted::new(ai, braid))
    }

    fn new(ai: Option<AuthorshipLog>, braid: Option<BraidNote>) -> Noted {
        let braid = braid.unwrap_or_default();
        let mut index: HashMap<String, Vec<(Ranges, String, Kind)>> = HashMap::new();
        for (path, by_key) in &braid.mixed {
            for (key, ranges) in by_key {
                if let Ok(r) = ranges.parse::<Ranges>()
                    && !r.is_empty()
                {
                    index
                        .entry(path.clone())
                        .or_default()
                        .push((r, key.clone(), Kind::Mixed));
                }
            }
        }
        if let Some(log) = &ai {
            for (path, entries) in &log.files {
                for e in entries.iter().filter(|e| !e.ranges.is_empty()) {
                    let kind = if e.key.starts_with("h_") {
                        Kind::Human
                    } else {
                        Kind::Ai
                    };
                    index.entry(path.clone()).or_default().push((
                        e.ranges.clone(),
                        e.key.clone(),
                        kind,
                    ));
                }
            }
        }
        Noted { ai, braid, index }
    }

    /// The evidence grade of a key's claims, and who the key stands for.
    fn who(&self, key: &str) -> (Grade, Option<Author>) {
        let author = self.ai.as_ref().and_then(|l| l.author(key)).or_else(|| {
            let session = self.braid.session(key)?;
            Some(Author::Agent(session.agent.clone()))
        });
        (self.braid.grade(key).unwrap_or(Grade::C), author)
    }

    /// Who the notes say wrote `line` of `path`.
    fn claim(&self, path: &str, line: u32) -> Option<(&str, Kind)> {
        self.index
            .get(path)?
            .iter()
            .rev()
            .find(|(r, _, _)| r.contains(line))
            .map(|(_, key, kind)| (key.as_str(), *kind))
    }
}

/// Blames `path` (repo-relative) at `rev`, or the working-tree file when
/// `rev` is None. Reads only the notes of the commits the file's lines come
/// from; to blame many files, use a [`Blamer`].
pub fn blame(
    ledger: Option<&Ledger>,
    repo: &Repo,
    path: &str,
    rev: Option<&str>,
) -> Result<Vec<LineAuthor>> {
    Blamer::lazy(repo.clone()).blame_at(ledger, path, rev)
}

/// Blames many files of one repo. An eager blamer reads every note and the
/// HEAD tree once up front, so each file then costs one `git blame`; a lazy
/// one reads notes per commit as lines need them. Either can be shared
/// across threads.
pub struct Blamer {
    repo: Repo,
    /// Every path in HEAD, or None to ask git per file. `Some(None)` means
    /// there is no HEAD yet.
    head: Option<Option<HashSet<String>>>,
    /// True when `notes` holds every noted commit, so a miss means none.
    complete: bool,
    notes: Mutex<HashMap<String, Arc<Noted>>>,
}

impl Blamer {
    pub fn lazy(repo: Repo) -> Blamer {
        Blamer {
            repo,
            head: None,
            complete: false,
            notes: Mutex::new(HashMap::new()),
        }
    }

    /// Reads both notes refs and the HEAD tree now.
    pub fn eager(repo: Repo) -> Result<Blamer> {
        let head = repo.tree_paths("HEAD")?;
        let mut ai: HashMap<String, String> = repo.all_notes(AI_REF)?.into_iter().collect();
        let braid: HashMap<String, String> = repo.all_notes(BRAID_REF)?.into_iter().collect();
        let commits: HashSet<String> = ai.keys().chain(braid.keys()).cloned().collect();
        let mut notes = HashMap::with_capacity(commits.len());
        for c in commits {
            let log = ai.remove(&c).and_then(|t| AuthorshipLog::parse(&t).ok());
            let note = braid.get(&c).and_then(|t| BraidNote::parse(t).ok());
            notes.insert(c, Arc::new(Noted::new(log, note)));
        }
        Ok(Blamer {
            repo,
            head: Some(head),
            complete: true,
            notes: Mutex::new(notes),
        })
    }

    pub fn repo(&self) -> &Repo {
        &self.repo
    }

    /// Files named by the notes of commits reachable from HEAD. Only an
    /// eager blamer knows them all; a lazy one returns none.
    pub fn noted_paths(&self) -> Result<HashSet<String>> {
        let mut out = HashSet::new();
        if !self.complete {
            return Ok(out);
        }
        let notes = self.notes.lock().unwrap_or_else(PoisonError::into_inner);
        if notes.is_empty() {
            return Ok(out);
        }
        let history: HashSet<String> = self
            .repo
            .rev_list(&["HEAD"], &[], 2_000_000)
            .unwrap_or_default()
            .into_iter()
            .collect();
        for (commit, noted) in notes.iter() {
            if history.contains(commit) {
                out.extend(noted.index.keys().cloned());
            }
        }
        Ok(out)
    }

    /// The working-tree file at `path`.
    pub fn blame(&self, ledger: Option<&Ledger>, path: &str) -> Result<Vec<LineAuthor>> {
        self.blame_at(ledger, path, None)
    }

    fn noted(&self, commit: &str) -> Result<Option<Arc<Noted>>> {
        if let Some(n) = self
            .notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(commit)
        {
            return Ok(Some(n.clone()));
        }
        if self.complete {
            return Ok(None);
        }
        // Read outside the lock, so other threads keep going.
        let n = Arc::new(Noted::load(&self.repo, commit)?);
        self.notes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(commit.to_string(), n.clone());
        Ok(Some(n))
    }

    fn in_head(&self, path: &str) -> Result<bool> {
        match &self.head {
            Some(paths) => Ok(paths.as_ref().is_some_and(|p| p.contains(path))),
            None => Ok(self.repo.exists_at("HEAD", path)?),
        }
    }

    pub fn blame_at(
        &self,
        ledger: Option<&Ledger>,
        path: &str,
        rev: Option<&str>,
    ) -> Result<Vec<LineAuthor>> {
        let repo = &self.repo;
        let in_history = match rev {
            Some(_) => true,
            None => self.in_head(path)?,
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
        let mut notes: HashMap<String, Option<Arc<Noted>>> = HashMap::new();
        let mut out = Vec::with_capacity(blamed.len());
        // Lines not committed yet, matched against the ledger below.
        let mut uncommitted: Vec<usize> = Vec::new();

        for b in blamed {
            let mut author = LineAuthor {
                line: b.final_line,
                text: b.text,
                kind: Kind::Unknown,
                grade: Grade::U,
                agent: None,
                person: None,
                commit: None,
            };
            if b.commit == NOT_COMMITTED {
                uncommitted.push(out.len());
                out.push(author);
                continue;
            }
            let noted = match notes.get(&b.commit) {
                Some(n) => n.clone(),
                None => {
                    let n = self.noted(&b.commit)?;
                    notes.insert(b.commit.clone(), n.clone());
                    n
                }
            };
            author.commit = Some(b.commit);
            let Some(noted) = noted else {
                out.push(author);
                continue;
            };
            if let Some((key, kind)) = noted.claim(&b.orig_path, b.orig_line) {
                let (grade, who) = noted.who(key);
                author.kind = kind;
                author.grade = grade;
                match who {
                    Some(Author::Agent(a)) => author.agent = Some(a),
                    Some(Author::Human(p)) => author.person = Some(p),
                    None => {}
                }
            }
            out.push(author);
        }
        if !pending.is_empty() {
            match_pending(ledger, &pending, &mut out, &uncommitted);
        }
        Ok(out)
    }
}

/// Matches lines not committed yet against the ledger, as sealing does:
/// every exact match first, then lines close to a pending AI line nothing
/// matched (mixed), closest first.
fn match_pending(
    ledger: Option<&Ledger>,
    pending: &[Pending],
    out: &mut [LineAuthor],
    uncommitted: &[usize],
) {
    let mut used = vec![false; pending.len()];
    let mut hits: Vec<(usize, usize, Kind)> = Vec::new();
    let mut unmatched: Vec<usize> = Vec::new();
    let mut exact = ByHash::new(pending.iter().enumerate().map(|(i, p)| (p.hash, i)));
    for &o in uncommitted {
        match exact.take(line_hash(&out[o].text), &used) {
            Some(i) => {
                used[i] = true;
                hits.push((o, i, pending[i].kind));
            }
            None => unmatched.push(o),
        }
    }
    let fuzzy = FuzzyIndex::new(
        pending
            .iter()
            .enumerate()
            .filter(|(i, p)| !used[*i] && p.kind != Kind::Human)
            .map(|(i, p)| (i, p.fingerprint())),
    );
    for o in unmatched {
        if let Some(i) = fuzzy.closest(Fingerprint::of(&out[o].text), |i| !used[i]) {
            used[i] = true;
            hits.push((o, i, Kind::Mixed));
        }
    }
    let mut sessions: HashMap<String, Option<AgentId>> = HashMap::new();
    for (o, i, kind) in hits {
        let p = &pending[i];
        let author = &mut out[o];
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
}
