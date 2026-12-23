//! Braid's own note per commit, under `refs/notes/braid` (ADR-012): the
//! evidence grade and Braid session behind each Git AI session key, and the
//! lines an agent wrote that a person then changed (mixed), which the Git
//! AI standard has no place for.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::gitai::AgentId;
use crate::ranges::Ranges;
use crate::{Error, Grade, Result};

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BraidSession {
    pub grade: Grade,
    pub agent: AgentId,
    /// Braid's session ID (a ULID), when Braid saw the session live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BraidNote {
    pub braid: u32,
    /// Git AI session key (`s_…`, without the trace) → what Braid knows.
    #[serde(default)]
    pub sessions: BTreeMap<String, BraidSession>,
    /// Path → attestation key → mixed lines, written as Git AI ranges.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mixed: BTreeMap<String, BTreeMap<String, String>>,
    /// Commits a rebase or an amend made this one from, and the ones those
    /// were made from. A remote branch can still have them, and their lines
    /// aren't written twice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for BraidNote {
    fn default() -> Self {
        BraidNote {
            braid: FORMAT,
            sessions: BTreeMap::new(),
            mixed: BTreeMap::new(),
            replaces: Vec::new(),
            extra: Map::new(),
        }
    }
}

impl BraidNote {
    pub fn parse(text: &str) -> Result<BraidNote> {
        serde_json::from_str(text).map_err(|e| Error::Note(format!("braid note: {e}")))
    }

    pub fn to_text(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into());
        s.push('\n');
        s
    }

    pub fn is_empty(&self) -> bool {
        self.sessions.is_empty() && self.mixed.is_empty() && self.replaces.is_empty()
    }

    /// The grade Braid recorded for a Git AI key (`s_…::t_…` or `s_…`).
    pub fn grade(&self, key: &str) -> Option<Grade> {
        let session = key.split("::").next()?;
        self.sessions.get(session).map(|s| s.grade)
    }

    pub fn session(&self, key: &str) -> Option<&BraidSession> {
        self.sessions.get(key.split("::").next()?)
    }

    /// Every (path, line, key) recorded as mixed.
    pub fn mixed_lines(&self) -> Vec<(String, u32, String)> {
        let mut out = Vec::new();
        for (path, by_key) in &self.mixed {
            for (key, ranges) in by_key {
                if let Ok(r) = ranges.parse::<Ranges>() {
                    out.extend(r.lines().map(|l| (path.clone(), l, key.clone())));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_answers_by_key() {
        let mut note = BraidNote::default();
        note.sessions.insert(
            "s_abc".into(),
            BraidSession {
                grade: Grade::A,
                agent: AgentId::new("codex", "thr_1", "gpt-5.5-codex"),
                session: Some("01JBRAID".into()),
            },
        );
        note.mixed
            .entry("src/a.ts".into())
            .or_default()
            .insert("s_abc::t_1".into(), "4,7-8".into());
        let text = note.to_text();
        let back = BraidNote::parse(&text).unwrap();
        assert_eq!(back, note);
        assert_eq!(back.grade("s_abc::t_9"), Some(Grade::A));
        assert_eq!(back.grade("s_other::t_9"), None);
        assert_eq!(back.mixed_lines().len(), 3);
        assert!(text.contains("\"grade\": \"A\""));
    }
}
