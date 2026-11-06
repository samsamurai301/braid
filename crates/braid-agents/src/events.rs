//! `~/.braid/events.db`: an append-only log of hook events, redacted, and
//! the last known state of each session so a restarted daemon still shows
//! its fleet. Prompts, file contents and tool output are never stored.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::session::Session;
use crate::{Error, HookEvent, Result};

/// Events older than this are dropped.
pub const KEEP_EVENTS: Duration = Duration::from_secs(30 * 24 * 3600);
/// Sessions not heard from for this long aren't loaded at start.
pub const KEEP_SESSIONS: Duration = Duration::from_secs(7 * 24 * 3600);

/// What the log keeps of an event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Logged {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Relative to the session's cwd where possible.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub inserted: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub removed: usize,
    /// Already redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Logged {
    pub fn from_event(e: &HookEvent) -> Logged {
        let rel = |p: &PathBuf| p.strip_prefix(&e.cwd).unwrap_or(p).display().to_string();
        Logged {
            kind: e.kind.as_str().to_string(),
            tool: e.tool.clone(),
            files: e.files.iter().map(rel).collect(),
            inserted: e.edits.iter().map(|x| x.inserted.len()).sum(),
            removed: e.edits.iter().map(|x| x.removed.len()).sum(),
            summary: e.summary.clone(),
        }
    }
}

pub struct EventLog {
    conn: Connection,
}

impl EventLog {
    pub fn open_in(home: &Path) -> Result<EventLog> {
        let path = home.join("events.db");
        std::fs::create_dir_all(home).map_err(|source| Error::Io {
            path: home.to_path_buf(),
            source,
        })?;
        let conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_secs(3))?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS events (
                 id INTEGER PRIMARY KEY,
                 at INTEGER NOT NULL,
                 agent TEXT NOT NULL,
                 session TEXT NOT NULL,
                 data TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS events_at ON events (at);
             CREATE TABLE IF NOT EXISTS sessions (
                 id TEXT PRIMARY KEY,
                 updated INTEGER NOT NULL,
                 data TEXT NOT NULL
             );",
        )?;
        Ok(EventLog { conn })
    }

    /// Appends an event. Returns its row ID.
    pub fn append(&self, e: &HookEvent, at: i64) -> Result<i64> {
        let data = serde_json::to_string(&Logged::from_event(e)).unwrap_or_else(|_| "{}".into());
        self.conn.execute(
            "INSERT INTO events (at, agent, session, data) VALUES (?1, ?2, ?3, ?4)",
            params![at, e.agent.slug(), e.session_id, data],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// The most recent events, newest first: (time, agent, session, what).
    pub fn recent(&self, limit: usize) -> Result<Vec<(i64, String, String, Logged)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT at, agent, session, data FROM events ORDER BY id DESC LIMIT ?1")?;
        let rows = stmt.query_map([limit as i64], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (at, agent, session, data) = row?;
            if let Ok(logged) = serde_json::from_str(&data) {
                out.push((at, agent, session, logged));
            }
        }
        Ok(out)
    }

    pub fn save_session(&self, s: &Session) -> Result<()> {
        let data = serde_json::to_string(s).unwrap_or_else(|_| "{}".into());
        self.conn.execute(
            "INSERT OR REPLACE INTO sessions (id, updated, data) VALUES (?1, ?2, ?3)",
            params![s.id, s.last_event, data],
        )?;
        Ok(())
    }

    /// Sessions heard from since `since` (unix ms).
    pub fn load_sessions(&self, since: i64) -> Result<Vec<Session>> {
        let mut stmt = self
            .conn
            .prepare("SELECT data FROM sessions WHERE updated >= ?1 ORDER BY updated")?;
        let rows = stmt.query_map([since], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            if let Ok(s) = serde_json::from_str(&row?) {
                out.push(s);
            }
        }
        Ok(out)
    }

    /// Drops old events and sessions.
    pub fn prune(&self, now: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM events WHERE at < ?1",
            [now - KEEP_EVENTS.as_millis() as i64],
        )?;
        self.conn.execute(
            "DELETE FROM sessions WHERE updated < ?1",
            [now - KEEP_SESSIONS.as_millis() as i64],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Agent, EditBase, EventKind, FileEdit};

    #[test]
    fn keeps_counts_and_paths_never_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let log = EventLog::open_in(tmp.path()).unwrap();
        let e = HookEvent {
            agent: Agent::Codex,
            session_id: "thr_1".into(),
            cwd: "/w".into(),
            kind: EventKind::ToolEnd,
            model: Some("m".into()),
            transcript: None,
            tool: Some("apply_patch".into()),
            call: None,
            files: vec!["/w/src/a.ts".into()],
            edits: vec![FileEdit {
                path: "/w/src/a.ts".into(),
                inserted: vec!["const secret = 'hunter2';".into()],
                removed: vec![],
                base: EditBase::Exact,
            }],
            summary: None,
        };
        log.append(&e, 5).unwrap();
        let got = log.recent(10).unwrap();
        assert_eq!(got[0].3.files, vec!["src/a.ts"]);
        assert_eq!(got[0].3.inserted, 1);
        let raw: String = log
            .conn
            .query_row("SELECT data FROM events", [], |r| r.get(0))
            .unwrap();
        assert!(!raw.contains("hunter2"));

        let s = crate::Session::new(&e, 5);
        log.save_session(&s).unwrap();
        assert_eq!(log.load_sessions(0).unwrap(), vec![s.clone()]);
        assert!(log.load_sessions(6).unwrap().is_empty());
        log.prune(i64::MAX / 2).unwrap();
        assert!(log.recent(10).unwrap().is_empty());
    }
}
