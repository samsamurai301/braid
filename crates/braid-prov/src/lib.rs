//! Braid's provenance (ADR-002, ADR-012).
//!
//! Agents' edits are recorded as they happen in a ledger of line hashes
//! ([`Ledger`]). At commit, the lines a commit adds are matched against the
//! ledger and sealed into a Git AI Standard v3 note under `refs/notes/ai`,
//! with Braid's own facts (evidence grades, mixed lines) under
//! `refs/notes/braid` ([`seal()`]). Rewrites (amend, rebase, squash,
//! cherry-pick) seal the new commits again from the old ones, by content
//! ([`carry`]). [`blame()`] answers who or what wrote each line.
//!
//! Unknown authorship stays unknown: nothing here ever claims a line is a
//! person's unless a note says so.

pub mod blame;
pub mod braid_note;
pub mod carry;
pub mod gitai;
pub mod hash;
pub mod ledger;
pub mod links;
pub mod ranges;
pub mod seal;

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub use blame::{Blamer, CommitShare, Counts, LineAuthor, blame, commit_share, counts};
pub use braid_note::BraidNote;
pub use gitai::{AgentId, AuthorshipLog};
pub use hash::{inserted_lines, line_hash, session_key};
pub use ledger::{Capture, Ledger, SessionInfo};
pub use ranges::Ranges;
pub use seal::{SealReport, seal};

/// Where sealed authorship lives (Git AI Standard v3).
pub const AI_REF: &str = "refs/notes/ai";
/// Braid's own facts about a commit's authorship.
pub const BRAID_REF: &str = "refs/notes/braid";

/// Who or what wrote a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Written by an agent.
    Ai,
    /// Written by an agent, then changed by a person.
    Mixed,
    /// Written by a person, on evidence (never assumed).
    Human,
    /// No evidence either way.
    Unknown,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Ai => "ai",
            Kind::Mixed => "mixed",
            Kind::Human => "human",
            Kind::Unknown => "unknown",
        }
    }
}

/// How sure Braid is of an authorship claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Grade {
    /// Captured from an agent's hook.
    A,
    /// Observed during a live session.
    B,
    /// Imported from another tool.
    C,
    /// A weak signal, such as a commit trailer.
    D,
    /// Unknown.
    U,
}

impl Grade {
    pub fn letter(self) -> char {
        match self {
            Grade::A => 'A',
            Grade::B => 'B',
            Grade::C => 'C',
            Grade::D => 'D',
            Grade::U => 'U',
        }
    }

    pub fn from_letter(c: &str) -> Option<Grade> {
        Some(match c {
            "A" => Grade::A,
            "B" => Grade::B,
            "C" => Grade::C,
            "D" => Grade::D,
            "U" => Grade::U,
            _ => return None,
        })
    }

    pub fn meaning(self) -> &'static str {
        match self {
            Grade::A => "captured from the agent's hook",
            Grade::B => "observed during a live session",
            Grade::C => "imported from another tool",
            Grade::D => "a weak signal",
            Grade::U => "unknown",
        }
    }
}

impl fmt::Display for Grade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.letter())
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("ledger: {0}")]
    Store(#[from] rusqlite::Error),
    #[error(transparent)]
    Git(#[from] braid_git::Error),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("can't read the note: {0}")]
    Note(String),
}

pub type Result<T> = std::result::Result<T, Error>;
