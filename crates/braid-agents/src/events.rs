//! `~/.braid/events.db`: an append-only log of hook events, redacted, the
//! last known state of each session so a restarted daemon still shows its
//! fleet, and what each response of a model used (ADR-014). Prompts, file
//! contents and tool output are never stored.

use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};

use crate::prices::{Prices, Served};
use crate::session::Session;
use crate::usage::{Place, Response, Tokens, Total};
use crate::{Agent, Error, HookEvent, Result, ToolCall};

/// Events older than this are dropped.
pub const KEEP_EVENTS: Duration = Duration::from_secs(30 * 24 * 3600);
/// Sessions not heard from for this long aren't loaded at start.
pub const KEEP_SESSIONS: Duration = Duration::from_secs(7 * 24 * 3600);
/// How long usage, and the sessions it belongs to, can be looked up.
pub const KEEP_USAGE: Duration = Duration::from_secs(180 * 24 * 3600);

/// What the ID of an overlap between two sessions in one folder starts
/// with. It comes and goes with their turns, so a dismissal of one isn't
/// dropped when it goes, but once its sessions are long over.
pub const SAME_FOLDER: &str = "ovs_";

/// What the log keeps of an event.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Logged {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Which call it is (its input only as a hash), to pair a call's start
    /// with its end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<ToolCall>,
    /// What the tool ran, fetched or called, redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Relative to `cwd` where possible.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Where the agent was then, when there are files: it can move on, and
    /// their names stay behind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub inserted: usize,
    #[serde(skip_serializing_if = "is_zero")]
    pub removed: usize,
    /// Lines per file, when one call wrote several.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub each: Vec<LoggedEdit>,
    /// Already redacted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggedEdit {
    pub path: String,
    pub inserted: usize,
    pub removed: usize,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Logged {
    /// What it wrote to each file: (path, inserted, removed).
    pub fn edits(&self) -> Vec<(&str, usize, usize)> {
        if !self.each.is_empty() {
            return self
                .each
                .iter()
                .map(|e| (e.path.as_str(), e.inserted, e.removed))
                .collect();
        }
        match self.files.first() {
            Some(f) if self.inserted + self.removed > 0 => {
                vec![(f, self.inserted, self.removed)]
            }
            _ => Vec::new(),
        }
    }

    /// The whole path of a file this event names. `cwd` is where the
    /// session is now, for events logged without theirs.
    pub fn full(&self, path: &str, cwd: &Path) -> PathBuf {
        let mut out = self.cwd.as_ref().map_or(cwd, Path::new).to_path_buf();
        for c in Path::new(path).components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    out.pop();
                }
                // An absolute path's root replaces all of it.
                c => out.push(c),
            }
        }
        out
    }

    pub fn from_event(e: &HookEvent) -> Logged {
        let rel = |p: &PathBuf| p.strip_prefix(&e.cwd).unwrap_or(p).display().to_string();
        Logged {
            kind: e.kind.as_str().to_string(),
            tool: e.tool.clone(),
            call: e.call.clone(),
            detail: e.detail.clone(),
            files: e.files.iter().map(rel).collect(),
            cwd: (!e.files.is_empty() || !e.edits.is_empty()).then(|| e.cwd.display().to_string()),
            inserted: e.edits.iter().map(|x| x.inserted.len()).sum(),
            removed: e.edits.iter().map(|x| x.removed.len()).sum(),
            each: match e.edits.as_slice() {
                [] | [_] => Vec::new(),
                many => many
                    .iter()
                    .map(|x| LoggedEdit {
                        path: rel(&x.path),
                        inserted: x.inserted.len(),
                        removed: x.removed.len(),
                    })
                    .collect(),
            },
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
             CREATE INDEX IF NOT EXISTS events_session ON events (session, id);
             CREATE TABLE IF NOT EXISTS sessions (
                 id TEXT PRIMARY KEY,
                 updated INTEGER NOT NULL,
                 data TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS usage (
                 key TEXT PRIMARY KEY,
                 session TEXT NOT NULL,
                 agent TEXT NOT NULL,
                 repo TEXT,
                 at INTEGER NOT NULL,
                 model TEXT NOT NULL,
                 input INTEGER NOT NULL,
                 output INTEGER NOT NULL,
                 cache_read INTEGER NOT NULL,
                 cache_write INTEGER NOT NULL,
                 cache_write_long INTEGER NOT NULL,
                 searches INTEGER NOT NULL,
                 fast INTEGER NOT NULL,
                 us INTEGER NOT NULL,
                 cost INTEGER
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS usage_session ON usage (session, at);
             CREATE INDEX IF NOT EXISTS usage_at ON usage (at);
             CREATE TABLE IF NOT EXISTS usage_files (
                 path TEXT PRIMARY KEY,
                 at INTEGER NOT NULL,
                 place TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS dismissed (
                 id TEXT PRIMARY KEY,
                 at INTEGER NOT NULL,
                 files TEXT NOT NULL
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
            [now - KEEP_USAGE.as_millis() as i64],
        )?;
        self.conn.execute(
            "DELETE FROM dismissed WHERE at < ?1 AND substr(id, 1, 4) = ?2",
            params![now - KEEP_EVENTS.as_millis() as i64, SAME_FOLDER],
        )?;
        for table in ["usage", "usage_files"] {
            self.conn.execute(
                &format!("DELETE FROM {table} WHERE at < ?1"),
                [now - KEEP_USAGE.as_millis() as i64],
            )?;
        }
        Ok(())
    }

    /// A session by Braid's ID, however long it has been over.
    pub fn session(&self, id: &str) -> Result<Option<Session>> {
        let data: Option<String> = self
            .conn
            .query_row("SELECT data FROM sessions WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(data.and_then(|d| serde_json::from_str(&d).ok()))
    }

    /// Every session the log still has, by its key.
    pub fn sessions_by_key(&self) -> Result<HashMap<String, Session>> {
        Ok(self
            .load_sessions(0)?
            .into_iter()
            .map(|s| (s.key.clone(), s))
            .collect())
    }

    /// The newest session with a key, by Braid's ID.
    pub fn session_id(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM sessions WHERE json_extract(data, '$.key') = ?1
                 ORDER BY updated DESC LIMIT 1",
                [key],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// When an event happened.
    pub fn time_of(&self, event: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT at FROM events WHERE id = ?1", [event], |r| r.get(0))
            .optional()?)
    }

    /// A session's events, oldest first: the last `turns` turns before
    /// event `before`, and whether there are older ones. A turn starts with
    /// a prompt.
    pub fn last_turns(
        &self,
        agent: Agent,
        session: &str,
        before: Option<i64>,
        turns: usize,
    ) -> Result<(Vec<LoggedRow>, bool)> {
        let mut stmt = self.conn.prepare(
            "SELECT id, at, data FROM events
             WHERE session = ?1 AND agent = ?2 AND id < ?3 ORDER BY id DESC",
        )?;
        let mut rows = stmt.query(params![session, agent.slug(), before.unwrap_or(i64::MAX)])?;
        let mut out = Vec::new();
        let mut seen = 0;
        let mut more = false;
        while let Some(r) = rows.next()? {
            if seen == turns {
                more = true;
                break;
            }
            let Ok(what) = serde_json::from_str::<Logged>(&r.get::<_, String>(2)?) else {
                continue;
            };
            if what.kind == "prompt" {
                seen += 1;
            }
            out.push(LoggedRow {
                id: r.get(0)?,
                at: r.get(1)?,
                what,
            });
        }
        out.reverse();
        Ok((out, more))
    }

    /// Edits since `since`, oldest first: (time, agent, session, what).
    pub fn edits_since(&self, since: i64) -> Result<Vec<(i64, String, String, Logged)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT at, agent, session, data FROM events WHERE at >= ?1 ORDER BY id")?;
        let mut rows = stmt.query([since])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            if let Ok(l) = serde_json::from_str::<Logged>(&r.get::<_, String>(3)?)
                && l.kind == "tool_end"
                && l.inserted + l.removed > 0
            {
                out.push((r.get(0)?, r.get(1)?, r.get(2)?, l));
            }
        }
        Ok(out)
    }

    /// Overlaps the person has put aside: ID → each file's level then.
    pub fn dismissed(&self) -> Result<HashMap<String, BTreeMap<String, String>>> {
        let mut stmt = self.conn.prepare("SELECT id, files FROM dismissed")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, files) = row?;
            out.insert(id, serde_json::from_str(&files).unwrap_or_default());
        }
        Ok(out)
    }

    pub fn dismiss(&self, id: &str, files: &BTreeMap<String, String>, at: i64) -> Result<()> {
        let files = serde_json::to_string(files).unwrap_or_else(|_| "{}".into());
        self.conn.execute(
            "INSERT OR REPLACE INTO dismissed (id, at, files) VALUES (?1, ?2, ?3)",
            params![id, at, files],
        )?;
        Ok(())
    }

    pub fn undismiss(&self, id: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM dismissed WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Where reading stopped in every session file.
    pub fn places(&self) -> Result<HashMap<PathBuf, Place>> {
        let mut stmt = self.conn.prepare("SELECT path, place FROM usage_files")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (path, place) = row?;
            if let Ok(p) = serde_json::from_str(&place) {
                out.insert(PathBuf::from(path), p);
            }
        }
        Ok(out)
    }

    /// Adds responses to a session, each once however often it comes, and
    /// keeps where reading stopped. `repo` is the git folder of the repo it
    /// was working in. Returns whether anything was new.
    pub fn add_usage(
        &self,
        agent: Agent,
        session_key: &str,
        repo: Option<&str>,
        responses: &[Response],
        places: &[(PathBuf, Place)],
        now: i64,
    ) -> Result<bool> {
        let tx = self.conn.unchecked_transaction()?;
        let mut new = 0;
        {
            // A response's first copy keeps its session: a resumed session
            // starts with a copy of the old one. A copy can also be from
            // halfway through the response, so the larger count wins.
            let mut add = tx.prepare_cached(
                "INSERT INTO usage (key, session, agent, repo, at, model, input, output,
                   cache_read, cache_write, cache_write_long, searches, fast, us, cost)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(key) DO UPDATE SET
                   input = excluded.input, output = excluded.output,
                   cache_read = excluded.cache_read, cache_write = excluded.cache_write,
                   cache_write_long = excluded.cache_write_long,
                   searches = excluded.searches, cost = excluded.cost
                 WHERE excluded.output > usage.output",
            )?;
            for r in responses {
                let t = &r.tokens;
                new += add.execute(params![
                    r.key,
                    session_key,
                    agent.slug(),
                    repo,
                    r.at,
                    r.model,
                    t.input,
                    t.output,
                    t.cache_read,
                    t.cache_write,
                    t.cache_write_long,
                    t.searches,
                    r.served.fast,
                    r.served.us,
                    r.cost,
                ])?;
            }
            let mut keep = tx.prepare_cached(
                "INSERT OR REPLACE INTO usage_files (path, at, place) VALUES (?1, ?2, ?3)",
            )?;
            for (path, place) in places {
                let place = serde_json::to_string(place).unwrap_or_else(|_| "{}".into());
                keep.execute(params![path.display().to_string(), now, place])?;
            }
        }
        tx.commit()?;
        Ok(new > 0)
    }

    /// Prices responses that had no known price when they were read, now
    /// that Braid or the person may have added one.
    pub fn price_unpriced(&self, prices: &Prices) -> Result<usize> {
        let mut stmt = self.conn.prepare(
            "SELECT key, model, fast, us, input, output, cache_read, cache_write,
                        cache_write_long, searches FROM usage WHERE cost IS NULL",
        )?;
        let priced: Vec<(String, u64)> = stmt
            .query_map([], |r| {
                let served = Served {
                    fast: r.get(2)?,
                    us: r.get(3)?,
                };
                Ok((
                    r.get::<_, String>(0)?,
                    prices.cost(&r.get::<_, String>(1)?, &tokens(r, 4)?, served),
                ))
            })?
            .filter_map(|x| x.ok().and_then(|(k, c)| Some((k, c?))))
            .collect();
        let tx = self.conn.unchecked_transaction()?;
        for (key, cost) in &priced {
            tx.execute(
                "UPDATE usage SET cost = ?2 WHERE key = ?1",
                params![key, cost],
            )?;
        }
        tx.commit()?;
        Ok(priced.len())
    }

    /// When the first response still on record came.
    pub fn first_usage(&self) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT MIN(at) FROM usage", [], |r| r.get(0))?)
    }

    /// What a session used, per model, the most expensive first.
    pub fn usage_by_model(&self, session_key: &str) -> Result<Vec<(String, Total)>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SUMS}, model FROM usage WHERE session = ?1
             GROUP BY model ORDER BY SUM(cost) DESC, SUM(output) DESC, model"
        ))?;
        let rows = stmt.query_map([session_key], |r| Ok((r.get(9)?, total(r)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// What a session used in all, or None when nothing was read.
    pub fn usage_of(&self, session_key: &str) -> Result<Option<Total>> {
        let mut sum = Total::default();
        for (_, t) in self.usage_by_model(session_key)? {
            sum.add(&t);
        }
        Ok((sum.requests > 0).then_some(sum))
    }

    /// Every response of a session since `since`, by time.
    pub fn usage_since(&self, session_key: &str, since: i64) -> Result<Vec<(i64, Total)>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SUMS}, at FROM usage WHERE session = ?1 AND at >= ?2
             GROUP BY key ORDER BY at"
        ))?;
        let rows = stmt.query_map(params![session_key, since], |r| Ok((r.get(9)?, total(r)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// What was used from `from` up to `to`, by session, model and repo.
    pub fn usage_between(&self, from: i64, to: i64) -> Result<Vec<Slice>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SUMS}, session, agent, model, repo FROM usage
             WHERE at >= ?1 AND at < ?2 GROUP BY session, agent, model, repo"
        ))?;
        let rows = stmt.query_map(params![from, to], |r| {
            Ok(Slice {
                total: total(r)?,
                session: r.get(9)?,
                agent: r.get(10)?,
                model: r.get(11)?,
                repo: r.get(12)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

/// One event as the log has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoggedRow {
    pub id: i64,
    pub at: i64,
    pub what: Logged,
}

/// Usage of one session with one model in one repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slice {
    pub session: String,
    pub agent: String,
    pub model: String,
    /// The repo's git folder.
    pub repo: Option<String>,
    pub total: Total,
}

/// The columns [`total`] reads.
const SUMS: &str = "SUM(input), SUM(output), SUM(cache_read), SUM(cache_write),
     SUM(cache_write_long), SUM(searches), COUNT(*), SUM(cost), SUM(cost IS NULL)";

fn tokens(r: &Row<'_>, at: usize) -> rusqlite::Result<Tokens> {
    Ok(Tokens {
        input: r.get(at)?,
        output: r.get(at + 1)?,
        cache_read: r.get(at + 2)?,
        cache_write: r.get(at + 3)?,
        cache_write_long: r.get(at + 4)?,
        searches: r.get(at + 5)?,
    })
}

fn total(r: &Row<'_>) -> rusqlite::Result<Total> {
    Ok(Total {
        tokens: tokens(r, 0)?,
        requests: r.get(6)?,
        cost: r.get(7)?,
        unpriced: r.get(8)?,
    })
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
            detail: None,
            summary: None,
        };
        log.append(&e, 5).unwrap();
        let got = log.recent(10).unwrap();
        assert_eq!(got[0].3.files, vec!["src/a.ts"]);
        // Wherever the session is by now, it is still the same file.
        let full = |path: &str| got[0].3.full(path, Path::new("/w/packages/ui"));
        assert_eq!(full("src/a.ts"), Path::new("/w/src/a.ts"));
        assert_eq!(full("../b.ts"), Path::new("/b.ts"));
        assert_eq!(full("/etc/hosts"), Path::new("/etc/hosts"));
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
        assert_eq!(log.session(&s.id).unwrap(), Some(s.clone()));
        assert_eq!(log.session_id(&s.key).unwrap(), Some(s.id.clone()));
        assert_eq!(log.session("no such").unwrap(), None);
        log.prune(i64::MAX / 2).unwrap();
        assert!(log.recent(10).unwrap().is_empty());
        assert_eq!(log.session(&s.id).unwrap(), None);
    }

    fn response(key: &str, at: i64, model: &str, output: u64, cost: Option<u64>) -> Response {
        Response {
            key: key.into(),
            at,
            model: model.into(),
            tokens: Tokens {
                input: 10,
                output,
                ..Tokens::default()
            },
            served: Served::default(),
            cost,
        }
    }

    #[test]
    fn usage_counts_a_response_once_and_keeps_its_first_session() {
        let tmp = tempfile::tempdir().unwrap();
        let log = EventLog::open_in(tmp.path()).unwrap();
        let place: Place = serde_json::from_str(r#"{"offset":9}"#).unwrap();
        let places = [(PathBuf::from("/t/a.jsonl"), place.clone())];
        let add = |s: &str, list: &[Response]| {
            log.add_usage(Agent::ClaudeCode, s, Some("/w/.git"), list, &places, 1)
                .unwrap()
        };
        assert_eq!(log.usage_of("s_a").unwrap(), None);
        assert!(add("s_a", &[response("k1", 1, "m", 5, Some(100))]));
        // Seen again, whole, and as a copy in a resumed session.
        assert!(!add("s_a", &[response("k1", 1, "m", 5, Some(100))]));
        assert!(!add("s_b", &[response("k1", 1, "m", 5, Some(100))]));
        // The first copy was from halfway through.
        assert!(add("s_a", &[response("k1", 1, "m", 50, Some(900))]));
        assert!(add("s_a", &[response("k2", 9, "x", 1, None)]));
        assert_eq!(log.usage_of("s_b").unwrap(), None);
        let sum = log.usage_of("s_a").unwrap().unwrap();
        assert_eq!((sum.requests, sum.tokens.output), (2, 51));
        assert_eq!((sum.cost, sum.unpriced), (Some(900), 1));
        let by = log.usage_by_model("s_a").unwrap();
        assert_eq!(
            by.iter().map(|b| b.0.as_str()).collect::<Vec<_>>(),
            ["m", "x"]
        );
        assert_eq!(by[1].1.cost, None);
        assert_eq!(log.usage_since("s_a", 2).unwrap().len(), 1);
        let day = log.usage_between(0, 9).unwrap();
        assert_eq!(day.len(), 1);
        assert_eq!(day[0].repo.as_deref(), Some("/w/.git"));
        // Reading goes on where it stopped after a restart.
        let kept = EventLog::open_in(tmp.path()).unwrap().places().unwrap();
        assert_eq!(kept[Path::new("/t/a.jsonl")], place);
    }

    #[test]
    fn only_dismissals_that_come_and_go_with_turns_get_old() {
        let tmp = tempfile::tempdir().unwrap();
        let log = EventLog::open_in(tmp.path()).unwrap();
        let day = 24 * 3600 * 1000;
        for (id, at) in [("ovs_old", 0), ("ovs_new", 30 * day), ("ovl_old", 0)] {
            log.dismiss(id, &BTreeMap::new(), at).unwrap();
        }
        log.prune(31 * day).unwrap();
        let mut left: Vec<String> = log.dismissed().unwrap().into_keys().collect();
        left.sort();
        assert_eq!(left, ["ovl_old", "ovs_new"]);
    }

    #[test]
    fn a_price_added_later_prices_what_had_none() {
        let tmp = tempfile::tempdir().unwrap();
        let log = EventLog::open_in(tmp.path()).unwrap();
        let list = [
            response("k1", 1, "claude-opus-5-6", 5, None),
            response("k2", 1, "local", 5, None),
        ];
        log.add_usage(Agent::Codex, "s", None, &list, &[], 1)
            .unwrap();
        assert_eq!(log.price_unpriced(&Prices::built_in()).unwrap(), 1);
        let sum = log.usage_of("s").unwrap().unwrap();
        assert_eq!((sum.cost, sum.unpriced), (Some(140), 1));
    }
}
