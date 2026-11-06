//! The Git AI Standard v3.0.0 authorship log: an attestation section that
//! maps files to the sessions (or people) that wrote their lines, a `---`
//! divider, then JSON metadata.
//!
//! Other tools' notes are read and written back without losing fields
//! Braid doesn't know.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ranges::Ranges;
use crate::{Error, Result};

pub const SCHEMA_VERSION: &str = "authorship/3.0.0";

/// The most lines one note may claim across its files; a note claiming
/// more is refused as unreadable rather than expanded.
pub const MAX_NOTE_LINES: u64 = 4_000_000;

/// The agent behind a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentId {
    /// `claude`, `codex`, `cursor`, …
    pub tool: String,
    /// The session or conversation ID in the tool's own terms.
    pub id: String,
    pub model: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl AgentId {
    pub fn new(tool: &str, id: &str, model: &str) -> AgentId {
        AgentId {
            tool: tool.to_string(),
            id: id.to_string(),
            model: model.to_string(),
            extra: Map::new(),
        }
    }

    /// The product name, as Braid's copy spells it.
    pub fn tool_name(&self) -> String {
        match self.tool.as_str() {
            "claude" | "claude-code" => "Claude Code".into(),
            "codex" => "Codex".into(),
            "cursor" => "Cursor".into(),
            "copilot" | "github-copilot" => "Copilot".into(),
            "opencode" => "OpenCode".into(),
            other => other.to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionRecord {
    pub agent_id: AgentId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub human_author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_attributes: Option<Map<String, Value>>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HumanRecord {
    pub author: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    pub schema_version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_ai_version: Option<String>,
    pub base_commit_sha: String,
    #[serde(default)]
    pub prompts: Map<String, Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sessions: BTreeMap<String, SessionRecord>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub humans: BTreeMap<String, HumanRecord>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One attestation line: a key (`s_…::t_…`, `h_…` or a legacy prompt hash)
/// and the lines it wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: String,
    pub ranges: Ranges,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthorshipLog {
    /// Repo-relative path → entries, in the order written.
    pub files: Vec<(String, Vec<Entry>)>,
    pub meta: Metadata,
}

/// Who a key points at.
#[derive(Clone, Debug, PartialEq)]
pub enum Author {
    Agent(AgentId),
    Human(String),
}

/// The metadata a note keeps for one attestation key, whole, so a rewrite
/// can carry it to the new commit's note without losing fields.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyRecord {
    /// `sessions[s_…]`, for `s_…::t_…` keys.
    Session(Box<SessionRecord>),
    /// `humans[h_…]`.
    Human(HumanRecord),
    /// `prompts[key]`, for a legacy prompt hash.
    Prompt(Value),
}

/// The session part of an attestation key: `s_…` of `s_…::t_…`.
pub fn session_of(key: &str) -> &str {
    key.split("::").next().unwrap_or(key)
}

impl AuthorshipLog {
    pub fn new(base_commit_sha: &str) -> AuthorshipLog {
        AuthorshipLog {
            files: Vec::new(),
            meta: Metadata {
                schema_version: SCHEMA_VERSION.to_string(),
                git_ai_version: None,
                base_commit_sha: base_commit_sha.to_string(),
                prompts: Map::new(),
                sessions: BTreeMap::new(),
                humans: BTreeMap::new(),
                extra: Map::new(),
            },
        }
    }

    pub fn parse(text: &str) -> Result<AuthorshipLog> {
        let mut attest = Vec::new();
        let mut json = String::new();
        let mut in_meta = false;
        for line in text.lines() {
            if !in_meta && line == "---" {
                in_meta = true;
                continue;
            }
            if in_meta {
                json.push_str(line);
                json.push('\n');
            } else {
                attest.push(line);
            }
        }
        if !in_meta {
            return Err(Error::Note("no `---` divider".into()));
        }
        let meta: Metadata =
            serde_json::from_str(&json).map_err(|e| Error::Note(format!("metadata: {e}")))?;
        if !meta.schema_version.starts_with("authorship/3.") {
            return Err(Error::Note(format!(
                "schema {} is not Git AI v3",
                meta.schema_version
            )));
        }
        let mut files: Vec<(String, Vec<Entry>)> = Vec::new();
        let mut total: u64 = 0;
        for line in attest {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(entry) = line.strip_prefix("  ") {
                let Some((key, ranges)) = entry.split_once(' ') else {
                    return Err(Error::Note(format!("entry `{entry}`")));
                };
                let ranges: Ranges = ranges.trim().parse().map_err(Error::Note)?;
                total += ranges.len();
                if total > MAX_NOTE_LINES {
                    return Err(Error::Note(format!(
                        "the note claims over {MAX_NOTE_LINES} lines"
                    )));
                }
                let Some((_, entries)) = files.last_mut() else {
                    return Err(Error::Note("entry before any file".into()));
                };
                entries.push(Entry {
                    key: key.to_string(),
                    ranges,
                });
            } else {
                files.push((unquote_path(line), Vec::new()));
            }
        }
        Ok(AuthorshipLog { files, meta })
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for (path, entries) in &self.files {
            let entries: Vec<&Entry> = entries.iter().filter(|e| !e.ranges.is_empty()).collect();
            if entries.is_empty() {
                continue;
            }
            out.push_str(&quote_path(path));
            out.push('\n');
            for e in entries {
                out.push_str("  ");
                out.push_str(&e.key);
                out.push(' ');
                out.push_str(&e.ranges.to_string());
                out.push('\n');
            }
        }
        out.push_str("---\n");
        // Serializing plain maps and strings can't fail.
        out.push_str(&serde_json::to_string_pretty(&self.meta).unwrap_or_else(|_| "{}".into()));
        out.push('\n');
        out
    }

    /// Who wrote the lines under `key`, if the metadata says.
    pub fn author(&self, key: &str) -> Option<Author> {
        if key.starts_with("h_") {
            return self
                .meta
                .humans
                .get(key)
                .map(|r| Author::Human(r.author.clone()));
        }
        if key.starts_with("s_") {
            let session = key.split("::").next()?;
            return self
                .meta
                .sessions
                .get(session)
                .map(|s| Author::Agent(s.agent_id.clone()));
        }
        // A legacy prompt hash.
        let rec = self.meta.prompts.get(key)?;
        let agent: AgentId = serde_json::from_value(rec.get("agent_id")?.clone()).ok()?;
        Some(Author::Agent(agent))
    }

    /// The metadata record behind `key`, if the note has one.
    pub fn record(&self, key: &str) -> Option<KeyRecord> {
        if key.starts_with("h_") {
            return self.meta.humans.get(key).cloned().map(KeyRecord::Human);
        }
        if key.starts_with("s_") {
            return self
                .meta
                .sessions
                .get(session_of(key))
                .cloned()
                .map(|s| KeyRecord::Session(Box::new(s)));
        }
        self.meta.prompts.get(key).cloned().map(KeyRecord::Prompt)
    }

    /// Adds the metadata record for `key` unless the note has one already.
    pub fn keep_record(&mut self, key: &str, record: KeyRecord) {
        match record {
            KeyRecord::Session(s) => {
                self.meta
                    .sessions
                    .entry(session_of(key).to_string())
                    .or_insert(*s);
            }
            KeyRecord::Human(h) => {
                self.meta.humans.entry(key.to_string()).or_insert(h);
            }
            KeyRecord::Prompt(p) => {
                self.meta.prompts.entry(key.to_string()).or_insert(p);
            }
        }
    }

    /// Adds `lines` of `path` under `key`, merging with an entry the file
    /// already has for that key.
    pub fn add_lines(&mut self, path: &str, key: &str, lines: impl IntoIterator<Item = u32>) {
        let idx = match self.files.iter().position(|(p, _)| p == path) {
            Some(i) => i,
            None => {
                self.files.push((path.to_string(), Vec::new()));
                self.files.len() - 1
            }
        };
        let entries = &mut self.files[idx].1;
        match entries.iter_mut().find(|e| e.key == key) {
            Some(e) => e.ranges = e.ranges.union(&Ranges::from_lines(lines)),
            None => entries.push(Entry {
                key: key.to_string(),
                ranges: Ranges::from_lines(lines),
            }),
        }
    }

    /// Whether the metadata holds anything beyond the schema and base
    /// commit: a version, prompts, sessions, people or unknown fields.
    pub fn has_metadata(&self) -> bool {
        self.meta.git_ai_version.is_some()
            || !self.meta.prompts.is_empty()
            || !self.meta.sessions.is_empty()
            || !self.meta.humans.is_empty()
            || !self.meta.extra.is_empty()
    }

    /// Legacy prompt records with an agent, by key.
    pub fn legacy_agents(&self) -> Vec<(String, AgentId)> {
        self.meta
            .prompts
            .iter()
            .filter_map(|(k, v)| {
                let agent: AgentId = serde_json::from_value(v.get("agent_id")?.clone()).ok()?;
                Some((k.clone(), agent))
            })
            .collect()
    }

    /// Every (path, line, key) the attestation section claims.
    pub fn lines(&self) -> impl Iterator<Item = (&str, u32, &str)> {
        self.files.iter().flat_map(|(path, entries)| {
            entries.iter().flat_map(move |e| {
                e.ranges
                    .lines()
                    .map(move |l| (path.as_str(), l, e.key.as_str()))
            })
        })
    }
}

/// Paths with spaces, tabs, line breaks or quotes are wrapped in double
/// quotes, as the standard says, and so is a path that would read as the
/// divider. Inside the quotes a backslash, newline or carriage return is
/// escaped (`\\`, `\n`, `\r`), so a path is always one line; Git AI writes
/// other paths the same way.
fn quote_path(path: &str) -> String {
    if !path.contains([' ', '\t', '\n', '\r', '"']) && path != "---" {
        return path.to_string();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('"');
    for c in path.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn unquote_path(line: &str) -> String {
    let Some(inner) = line.strip_prefix('"').and_then(|l| l.strip_suffix('"')) else {
        return line.to_string();
    };
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            // Not an escape Braid writes: keep it as it is.
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_LIKE: &str = r#"src/main.rs
  s_c9883b05a2487d::t_9f8e7d6c5b4a32 1-10,15-20
  h_0123456789abcd 11
"src/my file.rs"
  9f86d081884c7d65 3
---
{
  "schema_version": "authorship/3.0.0",
  "git_ai_version": "1.4.5",
  "base_commit_sha": "7734793b756b3921c88db5375a8c156e9532447b",
  "prompts": {
    "9f86d081884c7d65": {
      "agent_id": { "tool": "cursor", "id": "c-1", "model": "gpt-5" },
      "total_additions": 3,
      "total_deletions": 0,
      "accepted_lines": 1,
      "overriden_lines": 0
    }
  },
  "sessions": {
    "s_c9883b05a2487d": {
      "agent_id": { "tool": "claude", "id": "abc123", "model": "claude-opus-5" },
      "custom_attributes": { "team": "web" }
    }
  },
  "humans": { "h_0123456789abcd": { "author": "Ana <ana@example.com>" } },
  "future_field": [1, 2]
}
"#;

    #[test]
    fn reads_every_key_kind_and_keeps_unknown_fields() {
        let log = AuthorshipLog::parse(SPEC_LIKE).unwrap();
        assert_eq!(log.files.len(), 2);
        assert_eq!(log.files[1].0, "src/my file.rs");
        assert_eq!(log.files[0].1[0].ranges.len(), 16);
        match log.author("s_c9883b05a2487d::t_9f8e7d6c5b4a32") {
            Some(Author::Agent(a)) => assert_eq!(a.model, "claude-opus-5"),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            log.author("h_0123456789abcd"),
            Some(Author::Human("Ana <ana@example.com>".into()))
        );
        assert_eq!(log.legacy_agents()[0].1.tool, "cursor");
        assert!(
            matches!(log.author("9f86d081884c7d65"), Some(Author::Agent(a)) if a.tool == "cursor")
        );
        assert_eq!(log.author("s_unknown::t_1"), None);
        let again = AuthorshipLog::parse(&log.to_text()).unwrap();
        assert_eq!(again, log);
        assert!(log.to_text().contains("\"future_field\""));
        assert!(log.to_text().contains("\"overriden_lines\""));
        assert!(log.to_text().contains("\n\"src/my file.rs\"\n"));
    }

    #[test]
    fn any_path_survives_the_attestation_section() {
        let paths = [
            "plain.ts",
            "src/my file.ts",
            "tab\there.ts",
            "new\nline.ts",
            "cr\r.ts",
            "my \"q\" file.ts",
            "\"quoted\"",
            "back\\slash.ts",
            "back\\ slash and space\\",
            "---",
            "  two spaces.ts",
        ];
        let mut log = AuthorshipLog::new("abc");
        for p in paths {
            log.add_lines(p, "s_1::t_2", [1, 2]);
        }
        let text = log.to_text();
        // Each file is one line of the attestation section, then its entry.
        let attest = text.split("\n---\n").next().unwrap();
        assert_eq!(attest.lines().count(), paths.len() * 2, "{text}");
        let back = AuthorshipLog::parse(&text).unwrap();
        let got: Vec<&str> = back.files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(got, paths);
        // What Git AI itself writes still reads the same.
        assert_eq!(unquote_path("\"src/my file.rs\""), "src/my file.rs");
        assert_eq!(unquote_path("plain\\n.ts"), "plain\\n.ts");
    }

    #[test]
    fn writes_the_divider_alone_and_requires_v3() {
        let mut log = AuthorshipLog::new("abc");
        log.files.push((
            "a.ts".into(),
            vec![Entry {
                key: "s_1::t_2".into(),
                ranges: Ranges::from_lines([1, 2, 3]),
            }],
        ));
        let text = log.to_text();
        assert!(text.starts_with("a.ts\n  s_1::t_2 1-3\n---\n{"));
        assert!(text.contains("\"prompts\": {}"));
        assert!(!text.contains("sessions"));
        let old = text.replace("authorship/3.0.0", "authorship/2.0.0");
        assert!(AuthorshipLog::parse(&old).is_err());
        assert!(AuthorshipLog::parse("a.ts\n  x 1\n").is_err());
    }

    #[test]
    fn a_note_claiming_millions_of_lines_is_refused() {
        let meta =
            "---\n{\"schema_version\": \"authorship/3.0.0\", \"base_commit_sha\": \"abc\"}\n";
        let one = format!("a.ts\n  s_1::t_1 1-999999\n{meta}");
        assert_eq!(
            AuthorshipLog::parse(&one).unwrap().files[0].1[0]
                .ranges
                .len(),
            999_999
        );
        let files: String = (0..5)
            .map(|i| format!("f{i}.ts\n  s_1::t_1 1-999999\n"))
            .collect();
        assert!(AuthorshipLog::parse(&format!("{files}{meta}")).is_err());
        assert!(AuthorshipLog::parse(&format!("a.ts\n  s_1::t_1 1-4000000000\n{meta}")).is_err());
    }
}
