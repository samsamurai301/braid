//! `graph.db`: node IDs and file stats, so IDs survive restarts and
//! unchanged files aren't read again. Everything here can be rebuilt.

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, params};

use crate::model::{Delta, Node, NodeId, NodeKind};
use crate::{Error, Result};

const SCHEMA_VERSION: i64 = 1;

pub(crate) struct Store {
    conn: Connection,
}

/// A node as stored, with the file stats used to skip unchanged files.
pub(crate) struct Stored {
    pub nodes: Vec<Node>,
    pub stats: HashMap<NodeId, (u64, i64)>,
    pub heads: HashMap<NodeId, String>,
}

impl Store {
    pub fn open(path: &Path) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|source| Error::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS nodes (
                 id TEXT PRIMARY KEY,
                 kind INTEGER NOT NULL,
                 parent TEXT,
                 repo TEXT,
                 name TEXT NOT NULL,
                 path TEXT NOT NULL,
                 lines INTEGER NOT NULL,
                 binary INTEGER NOT NULL,
                 package TEXT,
                 size INTEGER NOT NULL,
                 mtime INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS heads (repo TEXT PRIMARY KEY, sha TEXT NOT NULL);",
        )?;
        let version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| {
                r.get(0)
            })
            .ok();
        match version {
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema', ?1)",
                    [SCHEMA_VERSION.to_string()],
                )?;
            }
            Some(v) if v == SCHEMA_VERSION.to_string() => {}
            Some(v) => {
                return Err(Error::Corrupt(format!(
                    "schema version {v}, expected {SCHEMA_VERSION}"
                )));
            }
        }
        Ok(Store { conn })
    }

    pub fn load(&self) -> Result<Stored> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, parent, repo, name, path, lines, binary, package, size, mtime FROM nodes",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, bool>(7)?,
                r.get::<_, Option<String>>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, i64>(10)?,
            ))
        })?;
        let id = |s: &str| {
            s.parse::<NodeId>()
                .map_err(|_| Error::Corrupt(format!("bad node id `{s}`")))
        };
        let mut nodes = Vec::new();
        let mut stats = HashMap::new();
        for row in rows {
            let (nid, kind, parent, repo, name, path, lines, binary, package, size, mtime) = row?;
            let node_id = id(&nid)?;
            let kind = NodeKind::from_code(kind)
                .ok_or_else(|| Error::Corrupt(format!("bad node kind {kind}")))?;
            if kind == NodeKind::File {
                stats.insert(node_id, (size.max(0) as u64, mtime));
            }
            nodes.push(Node {
                id: node_id,
                kind,
                parent: parent.as_deref().map(id).transpose()?,
                repo: repo.as_deref().map(id).transpose()?,
                name,
                path,
                lines: lines.max(0) as u64,
                files: u64::from(kind == NodeKind::File),
                changes: 0,
                binary,
                package,
            });
        }
        let mut heads = HashMap::new();
        let mut stmt = self.conn.prepare("SELECT repo, sha FROM heads")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (repo, sha) = row?;
            heads.insert(id(&repo)?, sha);
        }
        Ok(Stored {
            nodes,
            stats,
            heads,
        })
    }

    /// Writes a delta in one transaction. Aggregated fields (files, changes,
    /// container lines) aren't stored: they are recomputed on load.
    pub fn apply(
        &mut self,
        delta: &Delta,
        stats: &HashMap<NodeId, (u64, i64)>,
        heads: &[(NodeId, Option<String>)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut upsert = tx.prepare(
                "INSERT INTO nodes (id, kind, parent, repo, name, path, lines, binary, package, size, mtime)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(id) DO UPDATE SET kind = ?2, parent = ?3, repo = ?4, name = ?5,
                     path = ?6, lines = ?7, binary = ?8, package = ?9, size = ?10, mtime = ?11",
            )?;
            for n in &delta.upserts {
                let (size, mtime) = stats.get(&n.id).copied().unwrap_or((0, 0));
                let lines = if n.kind == NodeKind::File { n.lines } else { 0 };
                upsert.execute(params![
                    n.id.to_string(),
                    n.kind.code(),
                    n.parent.map(|p| p.to_string()),
                    n.repo.map(|r| r.to_string()),
                    n.name,
                    n.path,
                    lines as i64,
                    n.binary,
                    n.package,
                    size as i64,
                    mtime,
                ])?;
            }
            let mut remove = tx.prepare("DELETE FROM nodes WHERE id = ?1")?;
            for id in &delta.removes {
                remove.execute([id.to_string()])?;
            }
            for (repo, sha) in heads {
                match sha {
                    Some(sha) => tx.execute(
                        "INSERT INTO heads (repo, sha) VALUES (?1, ?2)
                         ON CONFLICT(repo) DO UPDATE SET sha = ?2",
                        params![repo.to_string(), sha],
                    )?,
                    None => tx.execute("DELETE FROM heads WHERE repo = ?1", [repo.to_string()])?,
                };
            }
        }
        tx.commit()?;
        Ok(())
    }
}
