//! What a session used, from the agent's own session file (ADR-014).
//!
//! No hook payload carries token counts; each agent writes them only to the
//! file it keeps for itself, next to prompts and replies. This module takes
//! the counts, the model, the time and a hash of the response's ID, and
//! nothing else: text is skipped by the parser, never copied out.
//!
//! Agents repeat usage: Claude Code writes a response's usage on every
//! content block, and a resumed session copies its history. So each
//! response has a key, and whoever stores it counts a key once.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Agent;
use crate::prices::{Prices, Served};

/// Tokens by how they are charged. The kinds don't overlap: `input` leaves
/// out what came from or went to the cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Written to the long-lived cache (1 hour, 12 hours).
    pub cache_write_long: u64,
    pub searches: u64,
}

impl Tokens {
    /// Everything the model was sent.
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write + self.cache_write_long
    }

    fn is_empty(&self) -> bool {
        *self == Tokens::default()
    }
}

/// One response of a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    /// The same for every copy of this response, in any file.
    pub key: String,
    /// Unix milliseconds.
    pub at: i64,
    pub model: String,
    pub tokens: Tokens,
    pub served: Served,
    /// Millionths of a dollar at list price; `None` when not known.
    pub cost: Option<u64>,
}

/// What some responses add up to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Total {
    pub tokens: Tokens,
    pub requests: u64,
    /// Of the responses with a known price; `None` when none has one.
    pub cost: Option<u64>,
    /// Responses without a known price, left out of `cost`.
    pub unpriced: u64,
}

impl Total {
    pub fn add(&mut self, other: &Total) {
        let (t, o) = (&mut self.tokens, &other.tokens);
        t.input += o.input;
        t.output += o.output;
        t.cache_read += o.cache_read;
        t.cache_write += o.cache_write;
        t.cache_write_long += o.cache_write_long;
        t.searches += o.searches;
        self.requests += other.requests;
        self.unpriced += other.unpriced;
        self.cost = match (self.cost, other.cost) {
            (Some(a), Some(b)) => Some(a + b),
            (a, b) => a.or(b),
        };
    }
}

/// Where reading stopped in one file, and what later lines depend on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    offset: u64,
    /// Codex names the model once per turn, not on each count.
    model: Option<String>,
    /// This Codex file has `token_usage_record`s; its `token_count`s repeat them.
    records: bool,
}

/// Reads what session files gained since the last time.
#[derive(Debug, Default)]
pub struct Reader {
    places: HashMap<PathBuf, Place>,
    /// Files read since the last [`Reader::kept`], and where they were then.
    moved: HashMap<PathBuf, Place>,
}

impl Reader {
    /// Carries on from places kept earlier.
    pub fn resume(places: HashMap<PathBuf, Place>) -> Reader {
        Reader {
            places,
            moved: HashMap::new(),
        }
    }

    /// The places that moved, to be kept with what was read on the way.
    /// Say [`Reader::kept`] once they are, or [`Reader::put_back`].
    pub fn moved(&self) -> Vec<(PathBuf, Place)> {
        self.moved
            .keys()
            .filter_map(|p| Some((p.clone(), self.places.get(p)?.clone())))
            .collect()
    }

    /// What was read is stored: reading goes on from here.
    pub fn kept(&mut self) {
        self.moved.clear();
    }

    /// What was read couldn't be stored: the next read gives it again.
    pub fn put_back(&mut self) {
        self.places.extend(self.moved.drain());
    }

    /// New responses of a session. `transcript` is the path its hooks name.
    /// A file that can't be read gives nothing: usage is then missing, which
    /// callers show as missing.
    pub fn read(
        &mut self,
        agent: Agent,
        transcript: &Path,
        session: &str,
        prices: &Prices,
    ) -> Vec<Response> {
        let mut out = Vec::new();
        for path in session_files(agent, transcript) {
            let place = self.places.entry(path.clone()).or_default();
            let before = place.clone();
            // A file that can't be read is asked again on the next event,
            // from where reading stopped.
            let _ = read_file(agent, &path, session, place, prices, &mut out);
            if *place != before {
                self.moved.entry(path).or_insert(before);
            }
        }
        out
    }
}

/// The session's file, and for Claude Code its subagents' files beside it.
fn session_files(agent: Agent, transcript: &Path) -> Vec<PathBuf> {
    if transcript.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return Vec::new();
    }
    let mut files = vec![transcript.to_path_buf()];
    if agent == Agent::ClaudeCode {
        collect_jsonl(
            &transcript.with_extension("").join("subagents"),
            3,
            &mut files,
        );
    }
    files
}

fn collect_jsonl(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut found: Vec<_> = entries.flatten().collect();
    found.sort_by_key(std::fs::DirEntry::file_name);
    for e in found {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() && depth > 0 => collect_jsonl(&path, depth - 1, out),
            Ok(t) if t.is_file() && path.extension().is_some_and(|x| x == "jsonl") => {
                out.push(path);
            }
            _ => {}
        }
    }
}

fn read_file(
    agent: Agent,
    path: &Path,
    session: &str,
    place: &mut Place,
    prices: &Prices,
    out: &mut Vec<Response>,
) -> std::io::Result<()> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    if len < place.offset {
        // Replaced or cut short: read it again.
        *place = Place::default();
    }
    if len == place.offset {
        return Ok(());
    }
    f.seek(SeekFrom::Start(place.offset))?;
    let mut r = BufReader::with_capacity(256 * 1024, f);
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = r.read_until(b'\n', &mut line)?;
        if n == 0 || line.last() != Some(&b'\n') {
            // The end, or a line still being written: leave it for next time.
            return Ok(());
        }
        place.offset += n as u64;
        let found = match agent {
            Agent::ClaudeCode => claude(&line, prices),
            Agent::Codex => codex(&line, session, place, prices),
        };
        out.extend(found);
    }
}

fn has(line: &[u8], needle: &str) -> bool {
    line.windows(needle.len()).any(|w| w == needle.as_bytes())
}

fn key(agent: Agent, id: &str) -> String {
    let digest = Sha256::digest(format!("{}:{id}", agent.slug()).as_bytes());
    digest[..16].iter().map(|b| format!("{b:02x}")).collect()
}

/// Unix milliseconds from `2026-11-06T10:41:06.855Z`, the form both agents write.
fn millis(ts: &str) -> Option<i64> {
    let b = ts.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[10] != b'T' || !ts.ends_with('Z') {
        return None;
    }
    let n = |a: usize, z: usize| ts.get(a..z)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, min, s) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    let frac: String = ts[19..ts.len() - 1]
        .trim_start_matches('.')
        .chars()
        .chain("000".chars())
        .take(3)
        .collect();
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + min) * 60_000 + s * 1000 + frac.parse::<i64>().ok()?)
}

#[derive(Deserialize)]
struct ClaudeLine {
    timestamp: String,
    #[serde(rename = "requestId")]
    request: Option<String>,
    message: ClaudeMessage,
}

#[derive(Deserialize)]
struct ClaudeMessage {
    id: String,
    model: String,
    usage: ClaudeUsage,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeUsage {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_creation: Option<ClaudeCache>,
    server_tool_use: Option<ClaudeTools>,
    speed: Option<String>,
    inference_geo: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeCache {
    ephemeral_5m_input_tokens: Option<u64>,
    ephemeral_1h_input_tokens: Option<u64>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ClaudeTools {
    web_search_requests: Option<u64>,
}

fn claude(line: &[u8], prices: &Prices) -> Option<Response> {
    if !has(line, "\"usage\"") || !has(line, "\"assistant\"") {
        return None;
    }
    let l: ClaudeLine = serde_json::from_slice(line).ok()?;
    let u = l.message.usage;
    // Not a response: a message Claude Code made up itself.
    if l.message.model.starts_with('<') {
        return None;
    }
    let created = u.cache_creation_input_tokens.unwrap_or(0);
    let long = u
        .cache_creation
        .as_ref()
        .and_then(|c| c.ephemeral_1h_input_tokens)
        .unwrap_or(0);
    let short = u
        .cache_creation
        .as_ref()
        .and_then(|c| c.ephemeral_5m_input_tokens)
        .unwrap_or_else(|| created.saturating_sub(long));
    let tokens = Tokens {
        input: u.input_tokens.unwrap_or(0),
        output: u.output_tokens.unwrap_or(0),
        cache_read: u.cache_read_input_tokens.unwrap_or(0),
        cache_write: short,
        cache_write_long: long,
        searches: u
            .server_tool_use
            .and_then(|t| t.web_search_requests)
            .unwrap_or(0),
    };
    if tokens.is_empty() {
        return None;
    }
    let served = Served {
        fast: u.speed.as_deref() == Some("fast"),
        us: u.inference_geo.as_deref() == Some("us"),
    };
    let id = format!("{}:{}", l.message.id, l.request.unwrap_or_default());
    Some(Response {
        key: key(Agent::ClaudeCode, &id),
        at: millis(&l.timestamp)?,
        served,
        cost: prices.cost(&l.message.model, &tokens, served),
        model: l.message.model,
        tokens,
    })
}

#[derive(Deserialize)]
struct CodexLine {
    timestamp: String,
    #[serde(rename = "type")]
    kind: String,
    payload: CodexPayload,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexPayload {
    #[serde(rename = "type")]
    kind: Option<String>,
    model: Option<String>,
    response_id: Option<String>,
    usage: Option<CodexUsage>,
    info: Option<CodexInfo>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexInfo {
    total_token_usage: Option<CodexUsage>,
    last_token_usage: Option<CodexUsage>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CodexUsage {
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    total_tokens: u64,
}

fn codex(line: &[u8], session: &str, place: &mut Place, prices: &Prices) -> Option<Response> {
    if !has(line, "\"turn_context\"")
        && !has(line, "\"token_usage_record\"")
        && !has(line, "\"token_count\"")
    {
        return None;
    }
    let l: CodexLine = serde_json::from_slice(line).ok()?;
    let (id, usage) = match (l.kind.as_str(), l.payload.kind.as_deref()) {
        ("turn_context", _) => {
            if l.payload.model.is_some() {
                place.model = l.payload.model;
            }
            return None;
        }
        ("token_usage_record", _) => {
            place.records = true;
            (l.payload.response_id?, l.payload.usage?)
        }
        // Older files only have this event. It repeats, so the running
        // total tells two counts apart.
        ("event_msg", Some("token_count")) if !place.records => {
            let info = l.payload.info?;
            let total = info.total_token_usage?.total_tokens;
            (format!("{session}:{total}"), info.last_token_usage?)
        }
        _ => return None,
    };
    let cached = usage.cached_input_tokens;
    let written = usage.cache_write_input_tokens;
    let tokens = Tokens {
        // Codex counts cached tokens as input too.
        input: usage.input_tokens.saturating_sub(cached + written),
        output: usage.output_tokens,
        cache_read: cached,
        cache_write: written,
        cache_write_long: 0,
        searches: 0,
    };
    if tokens.is_empty() {
        return None;
    }
    let model = place.model.clone().unwrap_or_else(|| "unknown".into());
    Some(Response {
        key: key(Agent::Codex, &id),
        at: millis(&l.timestamp)?,
        served: Served::default(),
        cost: prices.cost(&model, &tokens, Served::default()),
        model,
        tokens,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const CLAUDE: &str = include_str!("../tests/fixtures/transcripts/claude-code.jsonl");
    const CODEX: &str = include_str!("../tests/fixtures/transcripts/codex.jsonl");

    /// Counts each key once, as the store does.
    fn once(list: Vec<Response>) -> Vec<Response> {
        let mut seen = std::collections::HashSet::new();
        list.into_iter()
            .filter(|r| seen.insert(r.key.clone()))
            .collect()
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn append(path: &Path, text: &str) {
        let mut f = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn a_recorded_claude_code_session_counts_each_response_once() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("s.jsonl");
        write(&file, CLAUDE);
        let all = Reader::default().read(Agent::ClaudeCode, &file, "s", &Prices::built_in());
        // Six entries of three responses, and a synthetic one left out.
        assert_eq!(all.len(), 6);
        let list = once(all);
        assert_eq!(list.len(), 3);
        assert_eq!(
            list[0].tokens,
            Tokens {
                input: 2,
                output: 589,
                cache_write_long: 81_435,
                ..Tokens::default()
            }
        );
        // 2 × 4 + 589 × 20 + 81,435 × 8 millionths.
        assert_eq!(list[0].cost, Some(663_268));
        assert_eq!(list[2].model, "claude-opus-5-6");
        assert_eq!(list[2].tokens.cache_read, 911_551);
    }

    #[test]
    fn a_recorded_codex_session_reads_its_records_not_their_echo() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("rollout.jsonl");
        write(&file, CODEX);
        let p = Prices::built_in();
        let list = Reader::default().read(Agent::Codex, &file, "s", &p);
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|r| r.model == "gpt-5.6-luna"));
        let sum = |f: fn(&Tokens) -> u64| list.iter().map(|r| f(&r.tokens)).sum::<u64>();
        // The session's own running total: 36,640 in, 27,776 of it cached, 253 out.
        assert_eq!(sum(|t| t.prompt()), 36_640);
        assert_eq!(sum(|t| t.cache_read), 27_776);
        assert_eq!(sum(|t| t.output), 253);
        assert_eq!(list[0].at, 1_793_961_666_855);

        // A file from before the records: the counts add up to the same.
        let old: String = CODEX
            .lines()
            .filter(|l| !l.contains("token_usage_record"))
            .flat_map(|l| {
                let twice = l.contains("token_count");
                std::iter::repeat_n(format!("{l}\n"), if twice { 2 } else { 1 })
            })
            .collect();
        let file = tmp.path().join("old.jsonl");
        write(&file, &old);
        let list = once(Reader::default().read(Agent::Codex, &file, "s", &p));
        assert_eq!(list.iter().map(|r| r.tokens.prompt()).sum::<u64>(), 36_640);
        assert_eq!(list.iter().map(|r| r.tokens.output).sum::<u64>(), 253);
    }

    #[test]
    fn reads_only_what_is_new_and_waits_for_half_a_line() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("s.jsonl");
        let lines: Vec<&str> = CLAUDE.lines().collect();
        write(&file, &format!("{}\n", lines[1]));
        let p = Prices::built_in();
        let mut r = Reader::default();
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 0);
        // Written in two halves: counted when it is whole.
        let (a, b) = lines[4].split_at(lines[4].len() / 2);
        append(&file, a);
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 0);
        append(&file, &format!("{b}\n"));
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
        // Cut short and rewritten: read again from the start.
        write(&file, &format!("{}\n", lines[1]));
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
    }

    #[test]
    fn what_couldnt_be_stored_is_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("s.jsonl");
        let lines: Vec<&str> = CLAUDE.lines().collect();
        write(&file, &format!("{}\n", lines[1]));
        let p = Prices::built_in();
        let mut r = Reader::default();
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
        assert_eq!(r.moved().len(), 1);
        r.kept();
        assert!(r.moved().is_empty());
        append(&file, &format!("{}\n", lines[4]));
        for _ in 0..2 {
            assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
            r.put_back();
            assert!(r.moved().is_empty());
        }
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 1);
        r.kept();
        assert_eq!(r.read(Agent::ClaudeCode, &file, "s", &p).len(), 0);
    }

    #[test]
    fn subagents_count_and_a_resumed_copy_doesnt_count_again() {
        let tmp = tempfile::tempdir().unwrap();
        let lines: Vec<&str> = CLAUDE.lines().collect();
        let file = tmp.path().join("one.jsonl");
        write(&file, &format!("{}\n", lines[1]));
        write(
            &tmp.path().join("one/subagents/agent-a.jsonl"),
            &format!("{}\n", lines[4]),
        );
        write(&tmp.path().join("one/subagents/agent-a.meta.json"), "{}");
        let p = Prices::built_in();
        let mut r = Reader::default();
        let first = r.read(Agent::ClaudeCode, &file, "s", &p);
        assert_eq!(first.len(), 2);
        // Resumed: a new file starts with a copy of the old one.
        let resumed = tmp.path().join("two.jsonl");
        write(&resumed, &format!("{}\n{}\n", lines[1], lines[5]));
        let second = r.read(Agent::ClaudeCode, &resumed, "s2", &p);
        assert_eq!(second.len(), 2);
        let mut both = first;
        both.extend(second);
        assert_eq!(once(both).len(), 3);
    }

    #[test]
    fn nonsense_and_missing_files_give_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = Prices::built_in();
        let mut r = Reader::default();
        let file = tmp.path().join("s.jsonl");
        assert!(r.read(Agent::ClaudeCode, &file, "s", &p).is_empty());
        write(
            &file,
            "not json \"usage\" \"assistant\"\n{\"type\":\"assistant\",\"message\":{\"usage\":3}}\n\n",
        );
        assert!(r.read(Agent::ClaudeCode, &file, "s", &p).is_empty());
        // Only session files are opened, whatever path a payload names.
        let other = tmp.path().join("notes.txt");
        write(&other, CLAUDE);
        assert!(r.read(Agent::ClaudeCode, &other, "s", &p).is_empty());
    }

    #[test]
    fn times_are_read_right() {
        assert_eq!(millis("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(millis("2024-02-29T12:00:00Z"), Some(1_709_208_000_000));
        assert_eq!(millis("2026-11-06T10:41:06.855Z"), Some(1_793_961_666_855));
        assert_eq!(millis("yesterday"), None);
        assert_eq!(millis("2026-11-06T10:41:06+01:00"), None);
    }
}
