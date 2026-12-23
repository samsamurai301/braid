//! Hook events kept while braidd is down (ADR-012), in
//! `~/.braid/spool/hooks.jsonl`, for braidd to replay when it starts.
//!
//! A spooled event keeps only what the event log may keep: kinds, paths,
//! line counts, the model and the already-redacted permission summary.
//! Never a prompt, a file's contents or a tool's output: the shim has put
//! the agent's lines in the ledger (as hashes) before spooling.

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::session::Terminal;
use crate::{Agent, EditBase, EventKind, FileEdit, HookEvent, ToolCall};

/// The spool stops growing here; later events are dropped until braidd
/// replays it. About 25,000 events.
pub const MAX_SPOOL: u64 = 8 << 20;

/// Counts above this in a spooled edit are treated as corrupt.
const MAX_LINES: usize = 100_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spooled {
    pub agent: String,
    /// Unix milliseconds, when the shim saw it.
    pub at: i64,
    pub session_id: String,
    pub cwd: PathBuf,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    /// Which tool call it is (its input only as a hash), so a replayed
    /// permission wait clears with its own call.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<ToolCall>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PathBuf>,
    /// Per file, how many lines it wrote and removed: counts only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edits: Vec<SpooledEdit>,
    /// Already redacted by the adapter, like `summary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default)]
    pub terminal: Terminal,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpooledEdit {
    pub path: PathBuf,
    pub inserted: usize,
    pub removed: usize,
}

impl Spooled {
    pub fn new(e: &HookEvent, at: i64, terminal: Terminal) -> Spooled {
        Spooled {
            agent: e.agent.slug().to_string(),
            at,
            session_id: e.session_id.clone(),
            cwd: e.cwd.clone(),
            kind: e.kind.as_str().to_string(),
            model: e.model.clone(),
            transcript: e.transcript.clone(),
            tool: e.tool.clone(),
            call: e.call.clone(),
            files: e.files.clone(),
            edits: e
                .edits
                .iter()
                .map(|x| SpooledEdit {
                    path: x.path.clone(),
                    inserted: x.inserted.len(),
                    removed: x.removed.len(),
                })
                .collect(),
            detail: e.detail.clone(),
            summary: e.summary.clone(),
            terminal,
        }
    }

    /// The event again, for the session it belongs to. Its edits carry the
    /// right counts but no text: they are already in the ledger, so they
    /// must not be recorded again.
    pub fn event(&self) -> Option<HookEvent> {
        let agent = Agent::from_slug(&self.agent)?;
        let edits = self
            .edits
            .iter()
            .map(|x| FileEdit {
                path: x.path.clone(),
                inserted: vec![String::new(); x.inserted.min(MAX_LINES)],
                removed: vec![String::new(); x.removed.min(MAX_LINES)],
                base: EditBase::Exact,
            })
            .collect();
        Some(HookEvent {
            agent,
            session_id: self.session_id.clone(),
            cwd: self.cwd.clone(),
            kind: kind_from(&self.kind),
            model: self.model.clone(),
            transcript: self.transcript.clone(),
            tool: self.tool.clone(),
            call: self.call.clone(),
            files: self.files.clone(),
            edits,
            detail: self.detail.clone(),
            summary: self.summary.clone(),
        })
    }
}

fn kind_from(s: &str) -> EventKind {
    match s {
        "session_start" => EventKind::SessionStart,
        "prompt" => EventKind::Prompt,
        "tool_start" => EventKind::ToolStart,
        "tool_end" => EventKind::ToolEnd,
        "tool_failed" => EventKind::ToolFailed,
        "permission_request" => EventKind::PermissionRequest,
        "permission_denied" => EventKind::PermissionDenied,
        "needs_input" => EventKind::NeedsInput,
        "turn_end" => EventKind::TurnEnd,
        "session_end" => EventKind::SessionEnd,
        other => EventKind::Other(other.to_string()),
    }
}

fn spool_path(home: &Path) -> PathBuf {
    home.join("spool").join("hooks.jsonl")
}

/// Appends one event. Each line goes out in a single write on a file
/// opened for appending, so hooks running at once never interleave.
pub fn append(home: &Path, s: &Spooled) -> std::io::Result<()> {
    let path = spool_path(home);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_SPOOL) {
        return Ok(());
    }
    let mut line = serde_json::to_vec(s).map_err(std::io::Error::other)?;
    line.push(b'\n');
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(&path)?.write_all(&line)
}

/// Takes every spooled event, oldest first, and empties the spool. A
/// replay that braidd didn't finish (it died halfway) is taken first, so
/// nothing is overwritten or left behind.
pub fn take(home: &Path) -> Vec<Spooled> {
    let path = spool_path(home);
    let taken = path.with_extension("jsonl.replaying");
    let mut out = Vec::new();
    for round in 0..2 {
        if round == 1 && std::fs::rename(&path, &taken).is_err() {
            break;
        }
        let Ok(f) = std::fs::File::open(&taken) else {
            continue;
        };
        for line in BufReader::new(f).lines().map_while(Result::ok) {
            // Lines in any other shape (an older spool kept whole payloads)
            // are dropped with the file.
            if let Ok(s) = serde_json::from_str::<Spooled>(&line) {
                out.push(s);
            }
        }
        let _ = std::fs::remove_file(&taken);
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn event() -> HookEvent {
        HookEvent {
            agent: Agent::ClaudeCode,
            session_id: "s1".into(),
            cwd: "/w".into(),
            kind: EventKind::ToolEnd,
            model: Some("m".into()),
            transcript: None,
            tool: Some("Write".into()),
            call: Some(ToolCall {
                id: Some("toolu_1".into()),
                tool: "Write".into(),
                input: Some(7),
            }),
            files: vec!["/w/a.ts".into()],
            edits: vec![FileEdit {
                path: "/w/a.ts".into(),
                inserted: vec!["const secret = 'hunter2';".into(), "b".into()],
                removed: vec!["old".into()],
                base: EditBase::Exact,
            }],
            detail: None,
            summary: None,
        }
    }

    #[test]
    fn keeps_counts_never_text_and_round_trips() {
        let tmp = tempfile::tempdir().unwrap();
        let s = Spooled::new(&event(), 5, Terminal::default());
        append(tmp.path(), &s).unwrap();
        let text = std::fs::read_to_string(spool_path(tmp.path())).unwrap();
        assert!(!text.contains("hunter2") && !text.contains("old"));
        let back = take(tmp.path());
        assert_eq!(back, vec![s]);
        let e = back[0].event().unwrap();
        assert_eq!(e.kind, EventKind::ToolEnd);
        assert_eq!(
            (e.edits[0].inserted.len(), e.edits[0].removed.len()),
            (2, 1)
        );
        assert!(take(tmp.path()).is_empty());
    }

    #[test]
    fn every_event_kind_comes_back_as_itself() {
        for k in [
            EventKind::SessionStart,
            EventKind::Prompt,
            EventKind::ToolStart,
            EventKind::ToolEnd,
            EventKind::ToolFailed,
            EventKind::PermissionRequest,
            EventKind::PermissionDenied,
            EventKind::NeedsInput,
            EventKind::TurnEnd,
            EventKind::SessionEnd,
            EventKind::Other("Elicitation".into()),
        ] {
            assert_eq!(kind_from(k.as_str()), k);
        }
    }

    #[test]
    fn a_replay_left_halfway_is_taken_before_new_events() {
        let tmp = tempfile::tempdir().unwrap();
        let mut first = Spooled::new(&event(), 1, Terminal::default());
        first.session_id = "left".into();
        append(tmp.path(), &first).unwrap();
        let path = spool_path(tmp.path());
        std::fs::rename(&path, path.with_extension("jsonl.replaying")).unwrap();
        let second = Spooled::new(&event(), 2, Terminal::default());
        append(tmp.path(), &second).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"{\"payload\":{\"prompt\":\"old format\"}}\n")
            .unwrap();
        let got: Vec<String> = take(tmp.path()).into_iter().map(|s| s.session_id).collect();
        assert_eq!(got, ["left", "s1"]);
        assert!(!path.exists() && !path.with_extension("jsonl.replaying").exists());
    }
}
