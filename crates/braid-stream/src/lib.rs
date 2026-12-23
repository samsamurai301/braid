//! Braid's live stream protocol (ADR-007).
//!
//! A client opens `/v1/stream` with the WebSocket subprotocols
//! [`SUBPROTOCOL`] and `braid.token.<token>`, then sends
//! [`ClientMsg::Subscribe`]. The daemon answers with a [`ServerMsg::Snapshot`]
//! (or, when resyncing from a recent version, a [`ServerMsg::Diff`]) and
//! then streams diffs. The top tiers (workspace, groups, repos) are always
//! sent; anything deeper only for containers the client has opened.
//!
//! Server frames are MessagePack maps; client frames are JSON text or
//! MessagePack.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 1;
pub const SUBPROTOCOL: &str = "braid.v1";
pub const TOKEN_PROTOCOL_PREFIX: &str = "braid.token.";

/// One map node as clients see it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WireNode {
    pub id: String,
    /// `workspace`, `group`, `repo`, `package`, `folder` or `file`.
    pub kind: String,
    pub parent: Option<String>,
    pub name: String,
    pub path: String,
    pub lines: u64,
    pub files: u64,
    /// Lines changed in the last 24 hours, summed for containers.
    pub changes: u64,
    pub binary: bool,
    /// Number of children, so a client knows what it hasn't loaded.
    pub kids: u32,
    /// x, y, width, height in world units.
    pub rect: [f32; 4],
    /// Lines written by agents, by agents then changed by a person, and by
    /// people, on evidence; summed for containers. The rest of `lines` is
    /// unknown, never assumed human.
    #[serde(default)]
    pub ai: u64,
    #[serde(default)]
    pub mixed: u64,
    #[serde(default)]
    pub human: u64,
}

impl WireNode {
    /// Workspace, groups and repos are sent to every subscriber.
    pub fn is_top_tier(&self) -> bool {
        matches!(self.kind.as_str(), "workspace" | "group" | "repo")
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireDelta {
    pub upserts: Vec<WireNode>,
    pub removes: Vec<String>,
}

impl WireDelta {
    pub fn is_empty(&self) -> bool {
        self.upserts.is_empty() && self.removes.is_empty()
    }
}

/// What some responses of a model used (ADR-014): as the agent reported it,
/// with an estimate at list price.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireUsage {
    /// Tokens sent, without the cached ones.
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub requests: u64,
    /// Millionths of a US dollar; None when no response has a known price.
    pub cost: Option<u64>,
    /// Responses left out of `cost`: their price isn't known.
    pub unpriced: u64,
}

/// One agent session, as the fleet, the inbox and the map markers show it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireSession {
    /// Braid's session ID.
    pub id: String,
    /// `claude-code` or `codex`.
    pub agent: String,
    /// "Claude Code", "Codex".
    pub name: String,
    /// "CC", "CX".
    pub monogram: String,
    pub model: Option<String>,
    /// `idle`, `working`, `waiting`, `ready` or `ended`.
    pub state: String,
    /// While waiting: `permission` or `input`.
    pub reason: Option<String>,
    /// "Wants to run npm test", "Waiting for your input".
    pub summary: Option<String>,
    /// The state is Braid's guess, not something the agent said.
    pub guessed: bool,
    /// A finished turn the person has looked at.
    pub seen: bool,
    /// It needs the person: waiting, or finished and not seen.
    pub inbox: bool,
    /// The repo node it works in.
    pub repo: Option<String>,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    /// The worktree's folder name, when it isn't the repo's main checkout.
    pub worktree: Option<String>,
    pub cwd: String,
    /// Node IDs from the workspace down to the deepest node that holds the
    /// file it touched last: where its marker goes.
    pub target: Vec<String>,
    /// That file, repo-relative.
    pub file: Option<String>,
    /// Files it edited, newest first, at most five, repo-relative.
    pub files: Vec<String>,
    /// How many files it edited in all.
    pub edited: u32,
    pub added: u64,
    pub removed: u64,
    /// Unix milliseconds.
    pub started: i64,
    pub since: i64,
    pub last: i64,
    /// Braid can bring its terminal forward.
    pub focusable: bool,
    /// None when nothing could be read, which isn't zero.
    #[serde(default)]
    pub usage: Option<WireUsage>,
    /// Overlaps with another agent's work, undismissed.
    #[serde(default)]
    pub overlaps: u32,
}

/// Two checkouts of a repo, or two sessions in one, changing the same code
/// (ADR-014).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireOverlap {
    /// The same for the same two each time.
    pub id: String,
    pub repo: String,
    pub repo_name: String,
    /// The worst of its files: `file` (different places, or the same
    /// change: they merge), `folder` (two sessions write the file in one
    /// checkout), `lines` (the same lines, and Braid couldn't try the
    /// merge) or `conflict` (git can't merge them).
    pub level: String,
    pub a: WireSide,
    pub b: WireSide,
    /// Files both change, worst first, at most 50...
    pub files: Vec<WireOverlapFile>,
    /// ...of this many.
    pub count: u32,
    /// Unix milliseconds: at this level since.
    pub since: i64,
    /// The person has seen it, and it hasn't got worse.
    pub dismissed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireSide {
    pub checkout: String,
    /// The worktree's folder name, or the repo's for its main checkout.
    pub name: String,
    pub branch: Option<String>,
    pub main: bool,
    /// Sessions that wrote one of the files here, most recent first.
    pub sessions: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireOverlapFile {
    pub path: String,
    pub level: String,
    /// Node IDs from the workspace down to the file.
    pub target: Vec<String>,
    /// First and last lines where they meet, as each side has them now.
    pub a: Vec<[u32; 2]>,
    pub b: Vec<[u32; 2]>,
}

/// What agents wrote in a node in the last 24 hours (ADR-014).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireHeat {
    /// A file, or anything that holds one.
    pub id: String,
    /// The last time, Unix milliseconds.
    pub at: i64,
    pub added: u64,
    pub removed: u64,
    /// How many sessions...
    pub sessions: u32,
    /// ...and the most recent of them, at most four.
    pub by: Vec<WireTouch>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireTouch {
    pub session: String,
    /// "Claude Code", "Codex".
    pub name: String,
    /// The folder of the checkout it last wrote in: a worktree's name, or
    /// the repo's.
    #[serde(default)]
    pub place: String,
    pub at: i64,
}

/// One worktree of a workspace repo (not its main checkout), as the
/// worktree panel shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireWorktree {
    /// Braid's ID for it (a ULID), or its path when Braid has no record.
    pub id: String,
    /// The repo node it belongs to.
    pub repo: String,
    pub repo_name: String,
    /// The folder name.
    pub name: String,
    pub path: String,
    /// None when HEAD is detached.
    pub branch: Option<String>,
    /// What it started from, when Braid created it.
    pub base: Option<String>,
    /// On disk but off the map.
    pub parked: bool,
    /// The folder is gone.
    pub missing: bool,
    pub locked: bool,
    /// Braid created it and its branch.
    pub braid: bool,
    /// `running`, `ok` or `failed`; None when no setup ran.
    pub setup: Option<String>,
    pub setup_code: Option<i32>,
    /// Where the last setup run by braidd wrote its output.
    pub setup_log: Option<String>,
    /// Paths with uncommitted changes, untracked files included.
    pub changed: u32,
    /// Commits ahead of and behind `base`.
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    /// Unix seconds; 0 when unknown.
    pub created: i64,
}

/// A git command Braid runs for the git client (ADR-013), as the activity
/// panel shows it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WireActivity {
    /// A ULID.
    pub id: String,
    pub ws: String,
    /// The repo node it runs in.
    pub repo: String,
    /// What it does, in words: "Push main to origin".
    pub title: String,
    /// The commands it ran, one a line, as a person would type them; empty
    /// until the first one starts.
    pub command: String,
    /// Whether cancel stops it: a clone can be, removing a worktree can't.
    #[serde(default)]
    pub can_cancel: bool,
    /// `running`, `ok`, `failed` or `cancelled`.
    pub state: String,
    /// Unix milliseconds.
    pub started: i64,
    pub ended: Option<i64>,
    /// 0 to 1, from git's progress lines.
    pub progress: Option<f32>,
    /// The last 16 KB of output.
    pub output: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ServerMsg {
    /// Everything the client asked for, at `version`.
    Snapshot {
        ws: String,
        version: u64,
        root: String,
        /// World width and height that the root fills.
        world: [f32; 2],
        nodes: Vec<WireNode>,
    },
    /// Changes from version `from` to `to`.
    Diff {
        ws: String,
        from: u64,
        to: u64,
        upserts: Vec<WireNode>,
        removes: Vec<String>,
    },
    /// The children of containers the client just opened.
    Nodes {
        ws: String,
        version: u64,
        nodes: Vec<WireNode>,
    },
    /// Every live and recent session in the workspace, whole, whenever any
    /// of them changes.
    Sessions {
        ws: String,
        sessions: Vec<WireSession>,
    },
    /// Every worktree in the workspace, whole, whenever any of them changes.
    Worktrees {
        ws: String,
        worktrees: Vec<WireWorktree>,
    },
    /// Every overlap in the workspace, whole, whenever any of them changes.
    Overlaps {
        ws: String,
        overlaps: Vec<WireOverlap>,
    },
    /// Where agents wrote in the last 24 hours: every node after a
    /// subscription (`all`), then the ones that changed.
    Heat {
        ws: String,
        all: bool,
        nodes: Vec<WireHeat>,
    },
    /// Something in a repo changed (a write through Braid, or the index,
    /// HEAD or a ref moved): refetch what you show of it.
    Repo {
        ws: String,
        repo: String,
    },
    /// A git command started, printed, or ended.
    Activity {
        ws: String,
        activity: WireActivity,
    },
    Error {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum ClientMsg {
    /// Start (or resume) a stream. `open` lists containers whose children
    /// the client wants; `since` is the last version it has, if any.
    Subscribe {
        ws: String,
        #[serde(default)]
        open: Vec<String>,
        #[serde(default)]
        since: Option<u64>,
    },
    Open {
        ids: Vec<String>,
    },
    Close {
        ids: Vec<String>,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("can't encode a message: {0}")]
    Encode(#[from] rmp_serde::encode::Error),
    #[error("can't read a message: {0}")]
    Decode(String),
}

pub fn encode(msg: &ServerMsg) -> Result<Vec<u8>, Error> {
    Ok(rmp_serde::to_vec_named(msg)?)
}

pub fn decode_server(bytes: &[u8]) -> Result<ServerMsg, Error> {
    rmp_serde::from_slice(bytes).map_err(|e| Error::Decode(e.to_string()))
}

pub fn decode_client_text(text: &str) -> Result<ClientMsg, Error> {
    serde_json::from_str(text).map_err(|e| Error::Decode(e.to_string()))
}

pub fn decode_client_binary(bytes: &[u8]) -> Result<ClientMsg, Error> {
    rmp_serde::from_slice(bytes).map_err(|e| Error::Decode(e.to_string()))
}

/// The last few hundred deltas, so a client that reconnects soon gets only
/// what it missed.
#[derive(Debug)]
pub struct DiffLog {
    version: u64,
    entries: VecDeque<(u64, Arc<WireDelta>)>,
    cap: usize,
}

impl DiffLog {
    pub fn new(cap: usize) -> Self {
        Self {
            version: 0,
            entries: VecDeque::new(),
            cap: cap.max(1),
        }
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// Records a delta and returns its version.
    pub fn push(&mut self, delta: WireDelta) -> (u64, Arc<WireDelta>) {
        self.version += 1;
        let delta = Arc::new(delta);
        self.entries.push_back((self.version, delta.clone()));
        while self.entries.len() > self.cap {
            self.entries.pop_front();
        }
        (self.version, delta)
    }

    /// Everything after version `since`, merged into one delta, or None if
    /// the log no longer reaches back that far.
    pub fn since(&self, since: u64) -> Option<WireDelta> {
        if since > self.version {
            return None;
        }
        if since == self.version {
            return Some(WireDelta::default());
        }
        let oldest = self.entries.front().map(|(v, _)| *v)?;
        if since + 1 < oldest {
            return None;
        }
        let mut upserts: HashMap<String, WireNode> = HashMap::new();
        let mut removes: BTreeSet<String> = BTreeSet::new();
        for (_, d) in self.entries.iter().filter(|(v, _)| *v > since) {
            for n in &d.upserts {
                removes.remove(&n.id);
                upserts.insert(n.id.clone(), n.clone());
            }
            for id in &d.removes {
                upserts.remove(id);
                removes.insert(id.clone());
            }
        }
        let mut upserts: Vec<WireNode> = upserts.into_values().collect();
        upserts.sort_by(|a, b| depth_rank(a).cmp(&depth_rank(b)).then(a.id.cmp(&b.id)));
        Some(WireDelta {
            upserts,
            removes: removes.into_iter().collect(),
        })
    }
}

/// Parents before children when applying upserts.
fn depth_rank(n: &WireNode) -> (u8, usize) {
    let kind = match n.kind.as_str() {
        "workspace" => 0,
        "group" => 1,
        "repo" => 2,
        _ => 3,
    };
    (kind, n.path.matches('/').count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, kind: &str) -> WireNode {
        WireNode {
            id: id.into(),
            kind: kind.into(),
            parent: None,
            name: id.into(),
            path: id.into(),
            lines: 1,
            files: 1,
            changes: 0,
            binary: false,
            kids: 0,
            rect: [0.0, 0.0, 1.0, 1.0],
            ai: 0,
            mixed: 0,
            human: 0,
        }
    }

    #[test]
    fn server_messages_round_trip_through_messagepack() {
        let msg = ServerMsg::Snapshot {
            ws: "W".into(),
            version: 7,
            root: "R".into(),
            world: [1600.0, 1000.0],
            nodes: vec![node("a", "file")],
        };
        let bytes = encode(&msg).unwrap();
        assert_eq!(decode_server(&bytes).unwrap(), msg);
    }

    #[test]
    fn client_messages_parse_from_json() {
        let msg = decode_client_text(r#"{"t":"subscribe","ws":"W","open":["a"]}"#).unwrap();
        assert_eq!(
            msg,
            ClientMsg::Subscribe {
                ws: "W".into(),
                open: vec!["a".into()],
                since: None
            }
        );
        assert!(decode_client_text(r#"{"t":"nope"}"#).is_err());
    }

    #[test]
    fn the_log_merges_what_a_client_missed() {
        let mut log = DiffLog::new(3);
        log.push(WireDelta {
            upserts: vec![node("a", "file")],
            removes: vec![],
        });
        log.push(WireDelta {
            upserts: vec![node("b", "file")],
            removes: vec!["a".into()],
        });
        let mut a2 = node("a", "file");
        a2.lines = 9;
        log.push(WireDelta {
            upserts: vec![a2.clone()],
            removes: vec!["b".into()],
        });
        let merged = log.since(1).unwrap();
        assert_eq!(merged.upserts, vec![a2]);
        assert_eq!(merged.removes, vec!["b".to_string()]);
        assert!(log.since(3).unwrap().is_empty());
        assert!(log.since(9).is_none());

        log.push(WireDelta::default());
        // Version 1 has dropped out of a log of three.
        assert!(log.since(0).is_none());
        assert!(log.since(1).is_some());
    }
}
