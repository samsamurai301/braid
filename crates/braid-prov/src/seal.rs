//! Sealing: the lines a commit adds, matched by content against the ledger
//! and against the commits it was made from, written as notes.
//!
//! Matching order for each added line, first hit wins:
//! 1. a source commit's attributed line with the same hash in the same file
//!    (newest source first: "the last session wins");
//! 2. the same, in a file this commit doesn't touch (moved or renamed);
//! 3. a pending ledger line with the same hash in the same file (newest
//!    first), else in a file this commit doesn't touch whose pending lines
//!    are gone from it and mostly here (moved or renamed); unless the
//!    newest source already had the line: then it came from the source,
//!    and stays unknown if the source claimed nothing;
//! 4. a pending or source AI line it closely resembles: mixed;
//! 5. nothing: no claim, the line stays unknown.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use braid_git::{AddedLines, CommitMeta, Repo};
use serde_json::{Map, Value};

use crate::braid_note::{BraidNote, BraidSession};
use crate::gitai::{
    Author, AuthorshipLog, HumanRecord, KeyRecord, Metadata, SessionRecord, session_of,
};
use crate::hash::{ByHash, Fingerprint, FuzzyIndex, line_hash};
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
    /// The note's whole metadata record for `key`, carried as it is.
    pub record: Option<KeyRecord>,
}

impl Attributed {
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint {
            sim: self.sim,
            tokens: self.tokens,
        }
    }
}

/// Both notes of a commit as text, in one git call.
fn note_texts(repo: &Repo, commit: &str) -> Result<(Option<String>, Option<String>)> {
    let mut notes = repo.notes_of(&[AI_REF, BRAID_REF], commit)?.into_iter();
    Ok((notes.next().flatten(), notes.next().flatten()))
}

/// Reads both notes of a commit, if they parse.
pub fn read_notes(repo: &Repo, commit: &str) -> Result<(Option<AuthorshipLog>, Option<BraidNote>)> {
    let (ai, braid) = note_texts(repo, commit)?;
    Ok((
        ai.and_then(|t| AuthorshipLog::parse(&t).ok()),
        braid.and_then(|t| BraidNote::parse(&t).ok()),
    ))
}

/// Every line a commit's notes attribute, with its content hash.
pub fn attributed(repo: &Repo, commit: &str) -> Result<Vec<Attributed>> {
    Ok(read_source(repo, commit)?.0)
}

/// What a note says about itself rather than about lines, carried to the
/// commits a rewrite makes from it.
#[derive(Clone, Debug, Default)]
struct Carried {
    git_ai_version: Option<String>,
    extra: Map<String, Value>,
    /// The commits the rewrite replaced, the last one first.
    replaces: Vec<String>,
}

impl Carried {
    /// Adds an older source's metadata: what a newer one said wins.
    fn add(&mut self, meta: &Metadata) {
        if self.git_ai_version.is_none() {
            self.git_ai_version = meta.git_ai_version.clone();
        }
        for (k, v) in &meta.extra {
            self.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }
}

/// A source commit's attributed lines, its Git AI note's metadata, and the
/// commits it replaced itself.
fn read_source(
    repo: &Repo,
    commit: &str,
) -> Result<(Vec<Attributed>, Option<Metadata>, Vec<String>)> {
    let (ai, braid) = read_notes(repo, commit)?;
    let braid = braid.unwrap_or_default();
    // Path → (lines, key, kind), as runs: a note's ranges are only walked
    // as far as the file has lines.
    let mut by_path: BTreeMap<String, Vec<(Ranges, String, Kind)>> = BTreeMap::new();
    if let Some(log) = &ai {
        for (path, entries) in &log.files {
            for e in entries {
                let kind = if e.key.starts_with("h_") {
                    Kind::Human
                } else {
                    Kind::Ai
                };
                by_path.entry(path.clone()).or_default().push((
                    e.ranges.clone(),
                    e.key.clone(),
                    kind,
                ));
            }
        }
    }
    for (path, by_key) in &braid.mixed {
        for (key, ranges) in by_key {
            if let Ok(r) = ranges.parse::<Ranges>() {
                by_path
                    .entry(path.clone())
                    .or_default()
                    .push((r, key.clone(), Kind::Mixed));
            }
        }
    }
    let specs: Vec<String> = by_path.keys().map(|p| format!("{commit}:{p}")).collect();
    let texts = repo.blobs(&specs)?;
    let mut out = Vec::new();
    for ((path, claims), text) in by_path.into_iter().zip(texts) {
        let Some(text) = text else { continue };
        let lines: Vec<&str> = text.lines().collect();
        let last = u32::try_from(lines.len()).unwrap_or(u32::MAX);
        for (ranges, key, kind) in claims {
            let (agent, person) = match ai.as_ref().and_then(|l| l.author(&key)) {
                Some(Author::Agent(a)) => (Some(a), None),
                Some(Author::Human(p)) => (None, Some(p)),
                None => (braid.session(&key).map(|s| s.agent.clone()), None),
            };
            let grade = braid.grade(&key).unwrap_or(Grade::C);
            let braid_session = braid.session(&key).and_then(|s| s.session.clone());
            let record = ai.as_ref().and_then(|l| l.record(&key));
            for line in ranges.lines_upto(last) {
                let Some(content) = lines.get(line.saturating_sub(1) as usize) else {
                    continue;
                };
                let fp = Fingerprint::of(content);
                out.push(Attributed {
                    path: path.clone(),
                    hash: line_hash(content),
                    sim: fp.sim,
                    tokens: fp.tokens,
                    kind,
                    grade,
                    braid_session: braid_session.clone(),
                    record: record.clone(),
                    key: key.clone(),
                    agent: agent.clone(),
                    person: person.clone(),
                });
            }
        }
    }
    Ok((out, ai.map(|l| l.meta), braid.replaces))
}

#[derive(Clone, Debug)]
struct Claim {
    kind: Kind,
    grade: Grade,
    key: String,
    agent: Option<AgentId>,
    person: Option<String>,
    braid_session: Option<String>,
    /// The source note's metadata record for `key`, for a carried line.
    record: Option<KeyRecord>,
    /// Carried from a source commit rather than taken from the ledger.
    carried: bool,
}

/// A branch rebased daily for months is still one line per commit in its
/// note; the oldest ones go first.
const MAX_REPLACED: usize = 64;

/// How to treat the source commits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sources {
    /// They are what this commit was made from, and stay (cherry-pick).
    Certain,
    /// This commit takes their place (rebase, amend).
    Replaced,
    /// They might be (a `reset` before the commit): use them only if this
    /// commit holds at least half of their AI lines that the newest of them
    /// still had.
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
    seal_commit(ledger, repo, &meta, sources, how)
}

/// [`seal`] for a commit whose facts the caller has read already.
pub(crate) fn seal_commit(
    ledger: Option<&Ledger>,
    repo: &Repo,
    meta: &CommitMeta,
    sources: &[String],
    how: Sources,
) -> Result<SealReport> {
    let added = repo.added_lines(meta.parents.first().map(String::as_str), &meta.sha)?;
    let worktree = repo.root().to_path_buf();

    let pending: Vec<Pending> = match ledger {
        Some(l) => l.pending(&worktree, None)?,
        None => Vec::new(),
    };
    let mut source_lines: Vec<Attributed> = Vec::new();
    let mut carried = Carried::default();
    for s in sources.iter().rev() {
        let (lines, note, before) = read_source(repo, s)?;
        if how == Sources::Replaced && *s != meta.sha {
            carried.replaces.push(s.clone());
            carried.replaces.extend(before);
        }
        source_lines.extend(lines);
        if let Some(note) = note {
            carried.add(&note);
        }
    }
    let beyond = match sources.last() {
        // A source git can't diff (one this clone lacks) gates nothing.
        Some(newest) => beyond_source(repo, newest, &meta.sha).ok(),
        None => None,
    };

    let mut result = match_lines(&added, &pending, &source_lines, beyond, &worktree, ledger);
    if how == Sources::Likely
        && !source_lines.is_empty()
        && let Some(newest) = sources.last()
    {
        let live = live_lines(repo, newest, &source_lines)?;
        if live == 0 || result.from_sources * 2 < live {
            // Mostly not here: an unrelated reset. Don't borrow from it.
            result = match_lines(&added, &pending, &[], None, &worktree, ledger);
            carried = Carried::default();
        }
    }

    let report = write_notes(repo, &meta.sha, &added, &result.claims, &carried, ledger)?;
    if let Some(l) = ledger {
        l.consume(&result.consumed)?;
        prune_touched(l, repo, &added)?;
    }
    Ok(report)
}

/// How many of the sources' AI lines are still there at the newest source:
/// what a commit made from them could hold. A line a later source replaced
/// (an agent iterating on a function) doesn't count. `lines` are newest
/// source first, so each surviving copy goes to its newest claim.
fn live_lines(repo: &Repo, newest: &str, lines: &[Attributed]) -> Result<usize> {
    let paths: BTreeSet<&str> = lines.iter().map(|a| a.path.as_str()).collect();
    let specs: Vec<String> = paths.iter().map(|p| format!("{newest}:{p}")).collect();
    let mut have: HashMap<(&str, i64), usize> = HashMap::new();
    for (path, text) in paths.iter().zip(repo.blobs(&specs)?) {
        for line in text.unwrap_or_default().lines() {
            *have.entry((path, line_hash(line))).or_default() += 1;
        }
    }
    Ok(lines
        .iter()
        .filter(|a| {
            let n = have.entry((a.path.as_str(), a.hash)).or_default();
            let live = *n > 0;
            *n = n.saturating_sub(1);
            live && a.kind != Kind::Human
        })
        .count())
}

/// At most this many stash entries are read when pruning.
const MAX_STASHES: usize = 50;

/// Drops the pending lines of the files a commit touched that are gone from
/// them. Gone from the disk isn't enough: `git stash`, and the autostash of
/// `rebase --autostash` and `merge --autostash`, take uncommitted work off
/// the disk for a while, and a commit made meanwhile would forget it. A
/// line still in a stash's version of the file (its working tree, index or
/// untracked files) stays pending until the stash is popped or dropped and
/// a later commit to the file finds it gone for good. Stashes are read only
/// when the disk alone would drop something.
fn prune_touched(l: &Ledger, repo: &Repo, added: &[AddedLines]) -> Result<()> {
    let worktree = repo.root();
    let touched: BTreeSet<&str> = added.iter().map(|a| a.path.as_str()).collect();
    let mut present: Vec<(&str, HashMap<i64, usize>)> = touched
        .iter()
        .map(|p| (*p, present_hashes(&worktree.join(p))))
        .collect();
    let mut short: Vec<&str> = Vec::new();
    for (path, have) in &present {
        if !covered(&l.pending(worktree, Some(path))?, have) {
            short.push(path);
        }
    }
    if !short.is_empty() {
        let stashed = stashed_versions(repo, &short)?;
        for (path, have) in &mut present {
            for version in stashed.get(*path).into_iter().flatten() {
                for (h, n) in version {
                    let c = have.entry(*h).or_default();
                    *c = (*c).max(*n);
                }
            }
        }
    }
    for (path, have) in &present {
        l.prune(worktree, path, have)?;
    }
    Ok(())
}

/// Whether every pending line has a copy in `present`, with multiplicity.
fn covered(pending: &[Pending], present: &HashMap<i64, usize>) -> bool {
    let mut left = present.clone();
    pending.iter().all(|p| match left.get_mut(&p.hash) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    })
}

/// Path → line hash counts of each stashed version of it.
fn stashed_versions(
    repo: &Repo,
    paths: &[&str],
) -> Result<HashMap<String, Vec<HashMap<i64, usize>>>> {
    let mut stashes = repo.stashes(MAX_STASHES)?;
    let git_dir = repo.git_dir()?;
    for f in [
        "rebase-merge/autostash",
        "rebase-apply/autostash",
        "MERGE_AUTOSTASH",
    ] {
        if let Ok(s) = std::fs::read_to_string(git_dir.join(f)) {
            let s = s.trim();
            if s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
                stashes.push(s.to_string());
            }
        }
    }
    let mut out: HashMap<String, Vec<HashMap<i64, usize>>> = HashMap::new();
    if stashes.is_empty() {
        return Ok(out);
    }
    let mut specs = Vec::new();
    let mut whose = Vec::new();
    for s in &stashes {
        // The working tree, the index, the untracked files.
        for rev in [s.clone(), format!("{s}^2"), format!("{s}^3")] {
            for p in paths {
                specs.push(format!("{rev}:{p}"));
                whose.push(*p);
            }
        }
    }
    for (text, path) in repo.blobs(&specs)?.into_iter().zip(whose) {
        let Some(text) = text else { continue };
        let mut counts: HashMap<i64, usize> = HashMap::new();
        for line in text.lines() {
            *counts.entry(line_hash(line)).or_default() += 1;
        }
        out.entry(path.to_string()).or_default().push(counts);
    }
    Ok(out)
}

/// Path → line hash → how many of the lines a commit adds its newest
/// source didn't have. Only these can be the ledger's: a line the source
/// already had came from the source, attributed or not, even when an
/// agent has an identical line (a `}`) pending elsewhere.
type Beyond = HashMap<String, HashMap<i64, usize>>;

fn beyond_source(repo: &Repo, source: &str, commit: &str) -> Result<Beyond> {
    let mut out = Beyond::new();
    for file in repo.added_lines(Some(source), commit)? {
        let counts = out.entry(file.path).or_default();
        for (_, text) in &file.lines {
            *counts.entry(line_hash(text)).or_default() += 1;
        }
    }
    Ok(out)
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
}

/// For each file outside `own`, its pending lines that are gone from it on
/// disk (with multiplicity: the newest copies are the ones still there). A
/// line still in its own file is that file's; one that's gone may have
/// moved with its file, renamed before it was committed or by a squashed
/// branch.
fn gone_by_path(
    worktree: &Path,
    pending: &[Pending],
    by_path: &HashMap<&str, Vec<usize>>,
    own: &HashSet<&str>,
) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    for (path, ids) in by_path {
        if own.contains(path) {
            continue;
        }
        let mut have = present_hashes(&worktree.join(path));
        let gone: Vec<usize> = ids
            .iter()
            .copied()
            .filter(|&i| match have.get_mut(&pending[i].hash) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    false
                }
                _ => true,
            })
            .collect();
        if !gone.is_empty() {
            out.push(gone);
        }
    }
    out
}

/// The gone pending lines `file` may take: those of a file whose gone
/// lines at least half reappear in it, one of them long enough to tell
/// lines apart. That is a file moved or renamed whole, not a stray `}` or
/// blank line of a file someone deleted.
fn moved_into(file: &AddedLines, gone: &[Vec<usize>], pending: &[Pending]) -> ByHash {
    let mut lines: HashMap<i64, usize> = HashMap::new();
    for (_, text) in &file.lines {
        *lines.entry(line_hash(text)).or_default() += 1;
    }
    let mut take = Vec::new();
    for ids in gone {
        let mut left = lines.clone();
        let (mut overlap, mut telling) = (0, false);
        for &i in ids {
            if let Some(n) = left.get_mut(&pending[i].hash)
                && *n > 0
            {
                *n -= 1;
                overlap += 1;
                telling |= pending[i].fingerprint().eligible();
            }
        }
        if telling && overlap * 2 >= ids.len() {
            take.extend(ids.iter().copied());
        }
    }
    take.sort_unstable();
    ByHash::new(take.into_iter().map(|i| (pending[i].hash, i)))
}

fn match_lines(
    added: &[AddedLines],
    pending: &[Pending],
    sources: &[Attributed],
    mut beyond: Option<Beyond>,
    worktree: &Path,
    ledger: Option<&Ledger>,
) -> Matched {
    let mut pending_by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, p) in pending.iter().enumerate() {
        pending_by_path.entry(p.path.as_str()).or_default().push(i);
    }
    let mut source_by_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, a) in sources.iter().enumerate() {
        source_by_path.entry(a.path.as_str()).or_default().push(i);
    }
    let mut used_pending = vec![false; pending.len()];
    let mut used_source = vec![false; sources.len()];
    let touched: HashSet<&str> = added.iter().map(|a| a.path.as_str()).collect();
    let mut claims: BTreeMap<String, BTreeMap<u32, Claim>> = BTreeMap::new();
    let mut from_sources = 0;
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
        record: a.record.clone(),
        carried: true,
    };
    let empty: Vec<usize> = Vec::new();

    // Sources' lines in files this commit doesn't touch (moved or renamed).
    let mut source_elsewhere = ByHash::new(
        sources
            .iter()
            .enumerate()
            .filter(|(_, a)| !touched.contains(a.path.as_str()))
            .map(|(i, a)| (a.hash, i)),
    );
    // Pending lines of the files this commit doesn't touch, as a fallback;
    // read from disk only once a line needs them.
    let own: HashSet<&str> = added
        .iter()
        .flat_map(|a| std::iter::once(a.path.as_str()).chain(a.old_path.as_deref()))
        .collect();
    let mut gone: Option<Vec<Vec<usize>>> = None;
    // Each file's candidates: pending and source lines, newest first,
    // across its path and the path it was renamed from.
    let candidates: Vec<(Vec<usize>, Vec<usize>)> = added
        .iter()
        .map(|file| {
            let paths: Vec<&str> = std::iter::once(file.path.as_str())
                .chain(file.old_path.as_deref())
                .collect();
            let mut pend: Vec<usize> = paths
                .iter()
                .flat_map(|p| pending_by_path.get(p).unwrap_or(&empty).iter().copied())
                .collect();
            pend.sort_unstable();
            pend.dedup();
            let mut src: Vec<usize> = paths
                .iter()
                .flat_map(|p| source_by_path.get(p).unwrap_or(&empty).iter().copied())
                .collect();
            src.sort_unstable();
            src.dedup();
            (pend, src)
        })
        .collect();

    // Exact matches first, across every file, so a close match for one
    // line can never take the candidate another line is identical to.
    let mut unmatched: Vec<Vec<(u32, &str)>> = vec![Vec::new(); added.len()];
    for (f, file) in added.iter().enumerate() {
        let (pend, src) = &candidates[f];
        let mut pend_exact = ByHash::new(pend.iter().map(|&i| (pending[i].hash, i)));
        let mut src_exact = ByHash::new(src.iter().map(|&i| (sources[i].hash, i)));
        let mut moved: Option<ByHash> = None;
        for (line_no, text) in &file.lines {
            let h = line_hash(text);
            // 1. Sources, same file; 2. sources, a file this commit doesn't
            // touch. A line the commit was made from is the source's.
            let hit = src_exact
                .take(h, &used_source)
                .or_else(|| source_elsewhere.take(h, &used_source));
            if let Some(i) = hit {
                used_source[i] = true;
                from_sources += 1;
                let c = source_claim(&sources[i], sources[i].kind);
                claims
                    .entry(file.path.clone())
                    .or_default()
                    .insert(*line_no, c);
                continue;
            }
            // The source had this line but claimed nothing for it: it stays
            // unknown, whatever is pending.
            let had = beyond.as_mut().is_some_and(|b| {
                match b.get_mut(&file.path).and_then(|m| m.get_mut(&h)) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        false
                    }
                    _ => true,
                }
            });
            if had {
                continue;
            }
            // 3. The ledger, same file; then a file this commit doesn't
            // touch whose lines moved here.
            let hit = pend_exact.take(h, &used_pending).or_else(|| {
                moved
                    .get_or_insert_with(|| {
                        let gone = gone.get_or_insert_with(|| {
                            gone_by_path(worktree, pending, &pending_by_path, &own)
                        });
                        moved_into(file, gone, pending)
                    })
                    .take(h, &used_pending)
            });
            if let Some(i) = hit {
                used_pending[i] = true;
                let p = &pending[i];
                let c = Claim {
                    kind: p.kind,
                    grade: p.grade,
                    key: p.key(),
                    agent: agent_of(&p.session),
                    person: None,
                    braid_session: None,
                    record: None,
                    carried: false,
                };
                claims
                    .entry(file.path.clone())
                    .or_default()
                    .insert(*line_no, c);
                continue;
            }
            unmatched[f].push((*line_no, text.as_str()));
        }
    }

    // 4. Then lines close to an AI line nothing matched exactly: an agent
    // wrote it, a person changed it. The closest candidate wins.
    for (f, file) in added.iter().enumerate() {
        if unmatched[f].is_empty() {
            continue;
        }
        let (pend, src) = &candidates[f];
        let pend_fuzzy = FuzzyIndex::new(
            pend.iter()
                .filter(|&&i| !used_pending[i] && pending[i].kind != Kind::Human)
                .map(|&i| (i, pending[i].fingerprint())),
        );
        let src_fuzzy = FuzzyIndex::new(
            src.iter()
                .filter(|&&i| !used_source[i] && sources[i].kind != Kind::Human)
                .map(|&i| (i, sources[i].fingerprint())),
        );
        for (line_no, text) in &unmatched[f] {
            let fp = Fingerprint::of(text);
            let claim = if let Some(i) = pend_fuzzy.closest(fp, |i| !used_pending[i]) {
                used_pending[i] = true;
                let p = &pending[i];
                Claim {
                    kind: Kind::Mixed,
                    grade: p.grade,
                    key: p.key(),
                    agent: agent_of(&p.session),
                    person: None,
                    braid_session: None,
                    record: None,
                    carried: false,
                }
            } else if let Some(i) = src_fuzzy.closest(fp, |i| !used_source[i]) {
                used_source[i] = true;
                from_sources += 1;
                source_claim(&sources[i], Kind::Mixed)
            } else {
                continue;
            };
            claims
                .entry(file.path.clone())
                .or_default()
                .insert(*line_no, claim);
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
    }
}

/// Which kind of line another tool's entry claims, if one does.
fn claimed_by(log: &AuthorshipLog, path: &str, line: u32) -> Option<Kind> {
    let (_, entries) = log.files.iter().find(|(p, _)| p == path)?;
    entries
        .iter()
        .rev()
        .find(|e| e.ranges.contains(line))
        .map(|e| {
            if e.key.starts_with("h_") {
                Kind::Human
            } else {
                Kind::Ai
            }
        })
}

/// Writes Braid's claims into the commit's notes. The Git AI note is
/// merged, never rebuilt: what Braid wrote there before (the sessions its
/// own note vouches for) is replaced, and everything else stays: other
/// tools' lines, keys and metadata. A line another tool already claims
/// stays theirs. A note Braid can't read is left alone, and one Braid
/// didn't write is never removed.
fn write_notes(
    repo: &Repo,
    sha: &str,
    added: &[AddedLines],
    claims: &BTreeMap<String, BTreeMap<u32, Claim>>,
    carried: &Carried,
    ledger: Option<&Ledger>,
) -> Result<SealReport> {
    let (ai_text, braid_text) = note_texts(repo, sha)?;
    let old_braid = braid_text.as_deref().and_then(|t| BraidNote::parse(t).ok());
    // The sessions Braid vouched for on this commit: what it wrote before.
    let owned: HashSet<String> = old_braid
        .as_ref()
        .map(|b| b.sessions.keys().cloned().collect())
        .unwrap_or_default();
    let (old_log, writable) = match ai_text.as_deref().map(AuthorshipLog::parse) {
        None => (None, true),
        Some(Ok(l)) => (Some(l), true),
        // Another tool's note in a form Braid doesn't read: leave it be.
        Some(Err(_)) => (None, false),
    };
    let mut log = old_log.clone().unwrap_or_else(|| AuthorshipLog::new(sha));
    for (_, entries) in &mut log.files {
        entries.retain(|e| !owned.contains(session_of(&e.key)));
    }
    log.files.retain(|(_, entries)| !entries.is_empty());
    log.meta.sessions.retain(|k, _| !owned.contains(k));
    let had_braid_lines = old_log.as_ref().is_some_and(|old| *old != log);
    // What's left is other tools'; those lines stay theirs.
    let others = log.clone();

    let old_braid = old_braid.unwrap_or_default();
    let mut braid = BraidNote {
        extra: old_braid.extra,
        ..BraidNote::default()
    };
    let mut report = SealReport {
        commit: sha.to_string(),
        ..SealReport::default()
    };
    let mut any_carried = false;
    for file in added {
        let path = &file.path;
        let claimed = claims.get(path);
        let mut ai: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        let mut mixed: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
        let mut attributed = false;
        for (line, _) in &file.lines {
            if let Some(kind) = claimed_by(&others, path, *line) {
                attributed = true;
                match kind {
                    Kind::Human => report.human += 1,
                    _ => report.ai += 1,
                }
                continue;
            }
            let Some(c) = claimed.and_then(|m| m.get(line)) else {
                report.unknown += 1;
                continue;
            };
            if c.kind != Kind::Mixed && !writable {
                report.unknown += 1;
                continue;
            }
            attributed = true;
            any_carried |= c.carried;
            match c.kind {
                Kind::Ai => report.ai += 1,
                Kind::Mixed => report.mixed += 1,
                Kind::Human => report.human += 1,
                Kind::Unknown => {}
            }
            match c.kind {
                Kind::Ai | Kind::Human => ai.entry(c.key.as_str()).or_default().push(*line),
                Kind::Mixed => mixed.entry(c.key.as_str()).or_default().push(*line),
                Kind::Unknown => {}
            }
            match (c.kind, &c.record) {
                (Kind::Ai | Kind::Human, Some(record)) => log.keep_record(&c.key, record.clone()),
                (Kind::Human, None) => {
                    if let Some(person) = &c.person {
                        log.keep_record(
                            &c.key,
                            KeyRecord::Human(HumanRecord {
                                author: person.clone(),
                                extra: Default::default(),
                            }),
                        );
                    }
                }
                (Kind::Ai, None) => {
                    if let Some(agent) = &c.agent
                        && c.key.starts_with("s_")
                    {
                        log.keep_record(
                            &c.key,
                            KeyRecord::Session(Box::new(SessionRecord {
                                agent_id: agent.clone(),
                                human_author: None,
                                custom_attributes: None,
                                extra: Default::default(),
                            })),
                        );
                    }
                }
                _ => {}
            }
            // Only grades Braid itself vouches for go in its note; another
            // tool's sessions stay grade C when read back.
            if let (Kind::Ai | Kind::Mixed, Some(agent)) = (c.kind, &c.agent)
                && c.grade != Grade::C
            {
                let session = session_of(&c.key).to_string();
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
        for (k, l) in ai {
            log.add_lines(path, k, l);
        }
        for (k, l) in mixed {
            braid
                .mixed
                .entry(path.clone())
                .or_default()
                .insert(k.to_string(), Ranges::from_lines(l).to_string());
        }
        if attributed {
            report.files.push(path.clone());
        }
    }
    if any_carried {
        if log.meta.git_ai_version.is_none() {
            log.meta.git_ai_version = carried.git_ai_version.clone();
        }
        for (k, v) in &carried.extra {
            log.meta.extra.entry(k.clone()).or_insert_with(|| v.clone());
        }
    }

    // Only worth saying of a commit that has lines to count.
    if !log.files.is_empty() || !braid.is_empty() {
        for old in old_braid
            .replaces
            .into_iter()
            .chain(carried.replaces.iter().cloned())
        {
            if old != sha && !braid.replaces.contains(&old) && braid.replaces.len() < MAX_REPLACED {
                braid.replaces.push(old);
            }
        }
    }

    if writable {
        let says_nothing = log.files.is_empty() && !log.has_metadata();
        match &old_log {
            // Only Braid's own lines were in it, and they're gone.
            Some(_) if says_nothing && had_braid_lines => repo.remove_note(AI_REF, sha)?,
            Some(old) if *old == log => {}
            None if says_nothing => {}
            _ => repo.set_note(AI_REF, sha, &log.to_text())?,
        }
    }
    if braid.is_empty() {
        if braid_text.is_some() {
            repo.remove_note(BRAID_REF, sha)?;
        }
    } else {
        let text = braid.to_text();
        if braid_text.as_deref() != Some(text.as_str()) {
            repo.set_note(BRAID_REF, sha, &text)?;
        }
    }
    Ok(report)
}
