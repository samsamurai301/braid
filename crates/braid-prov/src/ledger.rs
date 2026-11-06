//! The ledger: lines agents wrote that aren't sealed into a commit yet, per
//! worktree and file, as hashes only. braidd writes it as hooks arrive; the
//! `braid` CLI writes it when braidd isn't running. SQLite in WAL mode lets
//! both open it at once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};

use crate::gitai::AgentId;
use crate::hash::{line_hash, simhash, tokens, trace_id};
use crate::{Error, Grade, Kind, Result};

const SCHEMA_VERSION: i64 = 1;
/// Pending lines older than this are forgotten.
pub const PENDING_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
/// Pre-write snapshots older than this are forgotten.
const SNAPSHOT_TTL: Duration = Duration::from_secs(3600);

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// An agent session as provenance needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    /// The Git AI session key, `s_…`.
    pub key: String,
    pub agent: AgentId,
    /// Braid's own session ID (a ULID).
    pub braid_session: Option<String>,
}

/// A line waiting in the ledger.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub id: i64,
    pub path: String,
    pub hash: i64,
    pub sim: i64,
    pub tokens: usize,
    pub kind: Kind,
    pub grade: Grade,
    /// `s_…`
    pub session: String,
    /// `t_…`
    pub trace: String,
    pub at: i64,
}

impl Pending {
    /// The Git AI attestation key.
    pub fn key(&self) -> String {
        format!("{}::{}", self.session, self.trace)
    }
}

/// What one tool call wrote to one file.
#[derive(Clone, Debug)]
pub struct Capture {
    pub session: SessionInfo,
    /// The worktree's top level, absolute.
    pub worktree: PathBuf,
    /// Relative to the worktree, with `/`.
    pub path: String,
    pub inserted: Vec<String>,
    /// Lines the tool took out; pending lines with these hashes are dropped.
    pub removed: Vec<String>,
}

pub struct Ledger {
    conn: Connection,
}

fn kind_code(k: Kind) -> &'static str {
    k.as_str()
}

fn kind_from(s: &str) -> Kind {
    match s {
        "mixed" => Kind::Mixed,
        "human" => Kind::Human,
        "unknown" => Kind::Unknown,
        _ => Kind::Ai,
    }
}

pub fn worktree_key(worktree: &Path) -> String {
    worktree
        .canonicalize()
        .unwrap_or_else(|_| worktree.to_path_buf())
        .display()
        .to_string()
}

impl Ledger {
    /// Opens (creating) `home/ledger.db`.
    pub fn open_in(home: &Path) -> Result<Ledger> {
        Self::open(&home.join("ledger.db"))
    }

    pub fn open(path: &Path) -> Result<Ledger> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS pending (
                 id INTEGER PRIMARY KEY,
                 worktree TEXT NOT NULL,
                 path TEXT NOT NULL,
                 hash INTEGER NOT NULL,
                 sim INTEGER NOT NULL,
                 tokens INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 grade TEXT NOT NULL,
                 session TEXT NOT NULL,
                 trace TEXT NOT NULL,
                 at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS pending_file ON pending (worktree, path);
             CREATE TABLE IF NOT EXISTS sessions (
                 key TEXT PRIMARY KEY,
                 tool TEXT NOT NULL,
                 id TEXT NOT NULL,
                 model TEXT NOT NULL,
                 braid_session TEXT,
                 at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS snapshots (
                 key TEXT PRIMARY KEY,
                 hashes BLOB NOT NULL,
                 at INTEGER NOT NULL
             );",
        )?;
        let version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .optional()?;
        match version {
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema', ?1)",
                    [SCHEMA_VERSION.to_string()],
                )?;
            }
            Some(v) if v == SCHEMA_VERSION.to_string() => {}
            Some(v) => {
                return Err(Error::Note(format!(
                    "ledger schema {v}, expected {SCHEMA_VERSION}"
                )));
            }
        }
        Ok(Ledger { conn })
    }

    /// Records or updates a session's agent details.
    pub fn record_session(&self, s: &SessionInfo) -> Result<()> {
        self.conn.execute(
            "INSERT INTO sessions (key, tool, id, model, braid_session, at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(key) DO UPDATE SET
               model = CASE WHEN excluded.model = 'unknown' THEN sessions.model ELSE excluded.model END,
               braid_session = COALESCE(excluded.braid_session, sessions.braid_session),
               at = excluded.at",
            params![
                s.key,
                s.agent.tool,
                s.agent.id,
                s.agent.model,
                s.braid_session,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn session(&self, key: &str) -> Result<Option<SessionInfo>> {
        Ok(self
            .conn
            .query_row(
                "SELECT key, tool, id, model, braid_session FROM sessions WHERE key = ?1",
                [key],
                |r| {
                    Ok(SessionInfo {
                        key: r.get(0)?,
                        agent: AgentId::new(
                            &r.get::<_, String>(1)?,
                            &r.get::<_, String>(2)?,
                            &r.get::<_, String>(3)?,
                        ),
                        braid_session: r.get(4)?,
                    })
                },
            )
            .optional()?)
    }

    /// Records what a tool call wrote. Returns how many lines were added.
    pub fn record(&self, c: &Capture) -> Result<usize> {
        self.record_session(&c.session)?;
        let wt = worktree_key(&c.worktree);
        let tx = self.conn.unchecked_transaction()?;
        for line in &c.removed {
            // The agent took this line out again: forget one pending copy.
            tx.execute(
                "DELETE FROM pending WHERE id = (
                   SELECT id FROM pending WHERE worktree = ?1 AND path = ?2 AND hash = ?3
                   ORDER BY at DESC LIMIT 1)",
                params![wt, c.path, line_hash(line)],
            )?;
        }
        let trace = trace_id();
        let at = now_ms();
        for line in &c.inserted {
            tx.execute(
                "INSERT INTO pending (worktree, path, hash, sim, tokens, kind, grade, session, trace, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'ai', 'A', ?6, ?7, ?8)",
                params![
                    wt,
                    c.path,
                    line_hash(line),
                    simhash(line),
                    tokens(line).len() as i64,
                    c.session.key,
                    trace,
                    at
                ],
            )?;
        }
        tx.commit()?;
        Ok(c.inserted.len())
    }

    /// Puts already-attributed lines back into the working state (after
    /// `merge --squash`), keeping their kind, grade, session and trace.
    pub fn restore(&self, worktree: &Path, lines: &[RestoredLine]) -> Result<()> {
        let wt = worktree_key(worktree);
        let tx = self.conn.unchecked_transaction()?;
        let at = now_ms();
        for l in lines {
            tx.execute(
                "INSERT INTO pending (worktree, path, hash, sim, tokens, kind, grade, session, trace, at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    wt,
                    l.path,
                    l.hash,
                    l.sim,
                    l.tokens as i64,
                    kind_code(l.kind),
                    l.grade.letter().to_string(),
                    l.session,
                    l.trace,
                    at
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Pending lines in one worktree, newest first; one file, or all.
    pub fn pending(&self, worktree: &Path, path: Option<&str>) -> Result<Vec<Pending>> {
        let wt = worktree_key(worktree);
        let cutoff = now_ms() - PENDING_TTL.as_millis() as i64;
        let mut stmt = self.conn.prepare(
            "SELECT id, path, hash, sim, tokens, kind, grade, session, trace, at FROM pending
             WHERE worktree = ?1 AND (?2 IS NULL OR path = ?2) AND at >= ?3
             ORDER BY at DESC, id DESC",
        )?;
        let rows = stmt.query_map(params![wt, path, cutoff], |r| {
            Ok(Pending {
                id: r.get(0)?,
                path: r.get(1)?,
                hash: r.get(2)?,
                sim: r.get(3)?,
                tokens: r.get::<_, i64>(4)? as usize,
                kind: kind_from(&r.get::<_, String>(5)?),
                grade: Grade::from_letter(&r.get::<_, String>(6)?).unwrap_or(Grade::A),
                session: r.get(7)?,
                trace: r.get(8)?,
                at: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Files in a worktree with pending lines.
    pub fn pending_files(&self, worktree: &Path) -> Result<Vec<String>> {
        let wt = worktree_key(worktree);
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT path FROM pending WHERE worktree = ?1 ORDER BY path")?;
        let rows = stmt.query_map([wt], |r| r.get(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Every worktree with pending lines.
    pub fn worktrees(&self) -> Result<Vec<PathBuf>> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT worktree FROM pending ORDER BY worktree")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .map(PathBuf::from)
            .collect())
    }

    /// Removes lines a commit sealed.
    pub fn consume(&self, ids: &[i64]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            tx.execute("DELETE FROM pending WHERE id = ?1", [id])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops pending lines of a file that no longer appear in it (with
    /// multiplicity), and anything past its time to live.
    pub fn prune(&self, worktree: &Path, path: &str, present: &HashMap<i64, usize>) -> Result<()> {
        let mut left = present.clone();
        let mut stale = Vec::new();
        for p in self.pending(worktree, Some(path))? {
            match left.get_mut(&p.hash) {
                Some(n) if *n > 0 => *n -= 1,
                _ => stale.push(p.id),
            }
        }
        self.consume(&stale)?;
        let cutoff = now_ms() - PENDING_TTL.as_millis() as i64;
        self.conn
            .execute("DELETE FROM pending WHERE at < ?1", [cutoff])?;
        Ok(())
    }

    /// Keeps the hashes of a file's lines before a tool overwrites it.
    pub fn put_snapshot(&self, key: &str, text: &str) -> Result<()> {
        let mut blob = Vec::new();
        for l in text.lines() {
            blob.extend_from_slice(&line_hash(l).to_le_bytes());
        }
        let at = now_ms();
        self.conn.execute(
            "INSERT OR REPLACE INTO snapshots (key, hashes, at) VALUES (?1, ?2, ?3)",
            params![key, blob, at],
        )?;
        self.conn.execute(
            "DELETE FROM snapshots WHERE at < ?1",
            [at - SNAPSHOT_TTL.as_millis() as i64],
        )?;
        Ok(())
    }

    /// Takes (and forgets) a snapshot: line hash → count.
    pub fn take_snapshot(&self, key: &str) -> Result<Option<HashMap<i64, usize>>> {
        let blob: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT hashes FROM snapshots WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(blob) = blob else { return Ok(None) };
        self.conn
            .execute("DELETE FROM snapshots WHERE key = ?1", [key])?;
        let mut counts = HashMap::new();
        for chunk in blob.chunks_exact(8) {
            let mut b = [0u8; 8];
            b.copy_from_slice(chunk);
            *counts.entry(i64::from_le_bytes(b)).or_default() += 1;
        }
        Ok(Some(counts))
    }
}

/// An attributed line moved back into the working state.
#[derive(Clone, Debug)]
pub struct RestoredLine {
    pub path: String,
    pub hash: i64,
    pub sim: i64,
    pub tokens: usize,
    pub kind: Kind,
    pub grade: Grade,
    pub session: String,
    pub trace: String,
}

/// Lines of `after` not in the snapshot, with multiplicity.
pub fn inserted_since(snapshot: &HashMap<i64, usize>, after: &str) -> Vec<String> {
    let mut left = snapshot.clone();
    let mut out = Vec::new();
    for l in after.lines() {
        match left.get_mut(&line_hash(l)) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(l.to_string()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::session_key;

    fn session() -> SessionInfo {
        SessionInfo {
            key: session_key("claude", "abc"),
            agent: AgentId::new("claude", "abc", "claude-opus-5"),
            braid_session: None,
        }
    }

    #[test]
    fn records_takes_back_and_prunes() {
        let tmp = tempfile::tempdir().unwrap();
        let ledger = Ledger::open_in(tmp.path()).unwrap();
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let cap = |ins: &[&str], rem: &[&str]| Capture {
            session: session(),
            worktree: wt.clone(),
            path: "src/a.ts".into(),
            inserted: ins.iter().map(|s| s.to_string()).collect(),
            removed: rem.iter().map(|s| s.to_string()).collect(),
        };
        ledger.record(&cap(&["one", "two", "}"], &[])).unwrap();
        ledger.record(&cap(&["three"], &["two"])).unwrap();
        let p = ledger.pending(&wt, Some("src/a.ts")).unwrap();
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].hash, line_hash("three"));
        assert!(p.iter().all(|l| l.kind == Kind::Ai && l.grade == Grade::A));
        assert_eq!(ledger.pending_files(&wt).unwrap(), vec!["src/a.ts"]);
        let present: HashMap<i64, usize> = [(line_hash("one"), 1)].into_iter().collect();
        ledger.prune(&wt, "src/a.ts", &present).unwrap();
        let p = ledger.pending(&wt, None).unwrap();
        assert_eq!(p.len(), 1);
        ledger.consume(&[p[0].id]).unwrap();
        assert!(ledger.pending(&wt, None).unwrap().is_empty());
        let s = ledger.session(&session().key).unwrap().unwrap();
        assert_eq!(s.agent.model, "claude-opus-5");
        // An unknown model never overwrites a known one.
        let mut later = session();
        later.agent.model = "unknown".into();
        ledger.record_session(&later).unwrap();
        assert_eq!(
            ledger.session(&later.key).unwrap().unwrap().agent.model,
            "claude-opus-5"
        );
    }

    #[test]
    fn snapshots_count_lines_once() {
        let tmp = tempfile::tempdir().unwrap();
        let ledger = Ledger::open_in(tmp.path()).unwrap();
        ledger.put_snapshot("toolu_1", "a\nb\nb\n").unwrap();
        let snap = ledger.take_snapshot("toolu_1").unwrap().unwrap();
        assert_eq!(snap.get(&line_hash("b")), Some(&2));
        assert!(ledger.take_snapshot("toolu_1").unwrap().is_none());
        assert_eq!(inserted_since(&snap, "a\nb\nc\nb\nb\n"), vec!["c", "b"]);
    }
}
