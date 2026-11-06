//! Coding agents as Braid sees them (ADR-012): what their hooks send
//! ([`parse`]), the sessions those events add up to ([`Session`]), and the
//! redacted event log in `~/.braid/events.db` ([`EventLog`]).
//!
//! Braid only listens. Nothing here produces an answer to an agent: no
//! approval, no denial, no input.

pub mod capture;
mod claude_code;
mod codex;
pub mod events;
pub mod patch;
pub mod redact;
pub mod session;
pub mod spool;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use events::EventLog;
pub use session::{Session, State, WaitReason, Waiting};

/// Hook payloads larger than this are refused.
pub const MAX_PAYLOAD: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Agent {
    ClaudeCode,
    Codex,
}

impl Agent {
    /// The URL and CLI name: `claude-code`, `codex`.
    pub fn slug(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude-code",
            Agent::Codex => "codex",
        }
    }

    pub fn from_slug(s: &str) -> Option<Agent> {
        match s {
            "claude-code" => Some(Agent::ClaudeCode),
            "codex" => Some(Agent::Codex),
            _ => None,
        }
    }

    /// The Git AI `agent_id.tool`.
    pub fn tool(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "claude",
            Agent::Codex => "codex",
        }
    }

    /// The product's own spelling.
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
        }
    }

    /// The two letters on its map marker (04-design.md, "Iconography").
    pub fn monogram(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "CC",
            Agent::Codex => "CX",
        }
    }
}

/// What a hook event means.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    SessionStart,
    /// The person sent a prompt. Its text is never kept.
    Prompt,
    ToolStart,
    ToolEnd,
    ToolFailed,
    /// The agent is about to ask the person for permission.
    PermissionRequest,
    /// The agent says it is waiting for the person's input.
    NeedsInput,
    /// The agent finished its turn.
    TurnEnd,
    SessionEnd,
    /// Anything else, by its hook name.
    Other(String),
}

impl EventKind {
    pub fn as_str(&self) -> &str {
        match self {
            EventKind::SessionStart => "session_start",
            EventKind::Prompt => "prompt",
            EventKind::ToolStart => "tool_start",
            EventKind::ToolEnd => "tool_end",
            EventKind::ToolFailed => "tool_failed",
            EventKind::PermissionRequest => "permission_request",
            EventKind::NeedsInput => "needs_input",
            EventKind::TurnEnd => "turn_end",
            EventKind::SessionEnd => "session_end",
            EventKind::Other(s) => s,
        }
    }
}

/// How the lines a tool inserted were worked out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditBase {
    /// From the payload itself.
    Exact,
    /// The payload had no "before": compare with the file at HEAD.
    AgainstHead,
}

/// What one tool call wrote to one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEdit {
    /// Absolute.
    pub path: PathBuf,
    pub inserted: Vec<String>,
    pub removed: Vec<String>,
    pub base: EditBase,
}

/// One hook event, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookEvent {
    pub agent: Agent,
    pub session_id: String,
    pub cwd: PathBuf,
    pub kind: EventKind,
    pub model: Option<String>,
    pub transcript: Option<PathBuf>,
    pub tool: Option<String>,
    /// Files the tool reads or writes, absolute, for the map marker.
    pub files: Vec<PathBuf>,
    /// What it wrote (PostToolUse only).
    pub edits: Vec<FileEdit>,
    /// For a permission request: what the agent wants, in plain words.
    pub summary: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("hook payload is not valid: {0}")]
    Payload(String),
    #[error("hook payload is larger than {MAX_PAYLOAD} bytes")]
    TooLarge,
    #[error("event log: {0}")]
    Store(#[from] rusqlite::Error),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

/// Parses one hook payload from `agent`.
pub fn parse(agent: Agent, bytes: &[u8]) -> Result<HookEvent> {
    if bytes.len() > MAX_PAYLOAD {
        return Err(Error::TooLarge);
    }
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| Error::Payload(e.to_string()))?;
    match agent {
        Agent::ClaudeCode => claude_code::parse(&value),
        Agent::Codex => codex::parse(&value),
    }
}

/// `path` made absolute against `cwd`.
pub(crate) fn absolute(cwd: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

pub(crate) fn str_field<'a>(v: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(|x| x.as_str())
}

pub(crate) fn required<'a>(v: &'a serde_json::Value, key: &str) -> Result<&'a str> {
    str_field(v, key).ok_or_else(|| Error::Payload(format!("no `{key}`")))
}

/// Lines added and removed, minus pairs that only differ in whitespace.
pub(crate) fn net_lines(plus: Vec<String>, minus: Vec<String>) -> (Vec<String>, Vec<String>) {
    let before = minus.join("\n");
    let after = plus.join("\n");
    braid_prov::inserted_lines(&before, &after)
}

/// The model a Claude Code session uses, from the tail of its transcript.
/// Only the model name is read; nothing else from the transcript is kept.
pub fn model_from_transcript(path: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    if path.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(256 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = Vec::new();
    f.take(256 * 1024).read_to_end(&mut tail).ok()?;
    let text = String::from_utf8_lossy(&tail);
    let marker = "\"model\":\"";
    let at = text.rfind(marker)?;
    let rest = &text[at + marker.len()..];
    let end = rest.find('"')?;
    let model = &rest[..end];
    let ok = !model.is_empty()
        && model.len() <= 80
        && model
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/".contains(c));
    ok.then(|| model.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_the_model_from_a_transcript() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("t.jsonl");
        std::fs::write(
            &p,
            "{\"message\":{\"model\":\"claude-opus-5\",\"content\":\"x\"}}\n{\"type\":\"user\"}\n",
        )
        .unwrap();
        assert_eq!(model_from_transcript(&p).as_deref(), Some("claude-opus-5"));
        let bad = tmp.path().join("t.txt");
        std::fs::write(&bad, "\"model\":\"x\"").unwrap();
        assert_eq!(model_from_transcript(&bad), None);
    }
}
