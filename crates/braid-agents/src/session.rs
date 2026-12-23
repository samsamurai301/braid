//! One agent session and its state (03-architecture.md, "Agents"):
//!
//! - `idle`: started, no prompt yet;
//! - `working`: prompts and tool calls are coming in;
//! - `waiting`: it asked the person for permission or for input;
//! - `ready`: it finished its turn;
//! - `ended`: it closed, and only a new start (a resume) revives it; or it
//!   went silent for 30 minutes (a guess, marked as one, undone by any
//!   event). A waiting session is silent because it waits for the person,
//!   so silence never ends it.
//!
//! The inbox is the sessions that are waiting, plus finished turns the
//! person hasn't seen. A later prompt or tool call means the person
//! answered in the agent's own window, so the session is working again,
//! with one exception: a permission request is answered only by its own
//! call's outcome (or a denial, the turn's end, a new prompt, the
//! session's end). Parallel calls and subagents share the session ID, so
//! another call ending says nothing about the request.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{Agent, EventKind, HookEvent, ToolCall};

/// Silence after which a session counts as ended.
pub const SILENT_MS: i64 = 30 * 60 * 1000;
/// Recent files kept per session.
const MAX_FILES: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    Working,
    Waiting,
    Ready,
    Ended,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Idle => "idle",
            State::Working => "working",
            State::Waiting => "waiting",
            State::Ready => "ready",
            State::Ended => "ended",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitReason {
    Permission,
    Input,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    pub reason: WaitReason,
    /// "Wants to run npm test", "Waiting for your input".
    pub summary: String,
    /// The call a permission request is for, when the request said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call: Option<ToolCall>,
}

/// Where the agent's terminal is, from its hook's environment.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Terminal {
    /// macOS bundle ID of the app it runs in.
    pub bundle_id: Option<String>,
    pub term_program: Option<String>,
    /// tmux socket path and pane, when inside tmux.
    pub tmux_socket: Option<String>,
    pub tmux_pane: Option<String>,
}

impl Terminal {
    pub fn is_empty(&self) -> bool {
        self.bundle_id.is_none() && self.term_program.is_none() && self.tmux_pane.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// Braid's own ID (a ULID).
    pub id: String,
    pub agent: Agent,
    /// The agent's session ID.
    pub agent_session: String,
    /// The Git AI session key.
    pub key: String,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub transcript: Option<PathBuf>,
    pub state: State,
    pub waiting: Option<Waiting>,
    /// The state is a guess (no event said so).
    pub guessed: bool,
    /// A finished turn the person has looked at.
    pub seen: bool,
    /// Unix milliseconds.
    pub started: i64,
    pub last_event: i64,
    pub state_since: i64,
    /// Files read or written, most recent first, absolute.
    pub files: Vec<PathBuf>,
    /// Files it wrote, most recent first.
    pub edited: Vec<PathBuf>,
    pub added: u64,
    pub removed: u64,
    pub terminal: Terminal,
}

impl Session {
    pub fn new(e: &HookEvent, at: i64) -> Session {
        Session {
            id: ulid::Ulid::new().to_string(),
            agent: e.agent,
            agent_session: e.session_id.clone(),
            key: braid_prov::session_key(e.agent.tool(), &e.session_id),
            cwd: e.cwd.clone(),
            model: None,
            transcript: None,
            state: State::Idle,
            waiting: None,
            guessed: false,
            seen: false,
            started: at,
            last_event: at,
            state_since: at,
            files: Vec::new(),
            edited: Vec::new(),
            added: 0,
            removed: 0,
            terminal: Terminal::default(),
        }
    }

    /// The open permission request, if it is waiting for one.
    fn permission_wait(&self) -> Option<&Waiting> {
        self.waiting
            .as_ref()
            .filter(|w| self.state == State::Waiting && w.reason == WaitReason::Permission)
    }

    fn set(&mut self, state: State, at: i64) {
        if self.state != state {
            self.state = state;
            self.state_since = at;
        }
        if state != State::Waiting {
            self.waiting = None;
        }
        self.guessed = false;
    }

    /// Applies one event. Returns whether anything a viewer sees changed.
    pub fn apply(&mut self, e: &HookEvent, at: i64) -> bool {
        let before = self.clone();
        self.last_event = at;
        if let Some(m) = &e.model {
            self.model = Some(m.clone());
        }
        if e.transcript.is_some() {
            self.transcript = e.transcript.clone();
        }
        self.cwd = e.cwd.clone();
        // The agent said it ended: only starting again (a resume) revives
        // it. Hooks fired on the way out arrive late, in any order, and a
        // late Stop or notification would put a closed session in the
        // inbox. An end that was only a guess is undone by any event.
        let closed = self.state == State::Ended && !self.guessed;
        match &e.kind {
            EventKind::SessionStart => {
                if self.state == State::Ended {
                    self.set(State::Idle, at);
                }
            }
            // Its edits and files still count, below.
            _ if closed => {}
            EventKind::Prompt | EventKind::PermissionDenied => {
                self.set(State::Working, at);
                self.seen = false;
            }
            EventKind::ToolStart | EventKind::ToolEnd | EventKind::ToolFailed => {
                // A permission request is answered by its own call ending
                // or failing; any other call is someone else's.
                let answered = match self.permission_wait() {
                    None => true,
                    Some(w) => {
                        e.kind != EventKind::ToolStart
                            && match (&w.call, &e.call) {
                                (Some(asked), Some(call)) => asked.matches(call),
                                _ => false,
                            }
                    }
                };
                if answered {
                    self.set(State::Working, at);
                    self.seen = false;
                }
            }
            EventKind::PermissionRequest => {
                let summary = e
                    .summary
                    .clone()
                    .unwrap_or_else(|| "Wants your permission".into());
                // A notification after the request says less; keep the request's words.
                let keep = self.permission_wait().is_some()
                    && summary.starts_with("Wants to use")
                    && e.tool.is_none();
                if !keep {
                    self.set(State::Waiting, at);
                    self.waiting = Some(Waiting {
                        reason: WaitReason::Permission,
                        summary,
                        call: e.call.clone(),
                    });
                }
            }
            EventKind::NeedsInput => {
                // Claude Code's idle reminder after a finished turn changes
                // nothing, and an open permission request stays the reason.
                if self.state != State::Ready && self.permission_wait().is_none() {
                    self.set(State::Waiting, at);
                    self.waiting = Some(Waiting {
                        reason: WaitReason::Input,
                        summary: e
                            .summary
                            .clone()
                            .unwrap_or_else(|| "Waiting for your input".into()),
                        call: None,
                    });
                }
            }
            EventKind::TurnEnd => {
                self.set(State::Ready, at);
                self.seen = false;
            }
            EventKind::SessionEnd => self.set(State::Ended, at),
            EventKind::Other(_) => {}
        }
        for f in e.files.iter().rev() {
            self.files.retain(|x| x != f);
            self.files.insert(0, f.clone());
        }
        self.files.truncate(MAX_FILES);
        for edit in &e.edits {
            self.edited.retain(|x| *x != edit.path);
            self.edited.insert(0, edit.path.clone());
            self.added += edit.inserted.len() as u64;
            self.removed += edit.removed.len() as u64;
        }
        self.edited.truncate(MAX_FILES);
        let mut quiet = self.clone();
        quiet.last_event = before.last_event;
        quiet != before
    }

    /// Ends a session that has been silent too long. Returns whether it changed.
    ///
    /// A waiting session is never ended this way: it is silent because it is
    /// blocked on the person, and its request stays in the inbox until they
    /// answer it or the agent says otherwise.
    pub fn tick(&mut self, now: i64) -> bool {
        let silent = now - self.last_event > SILENT_MS;
        if silent && !matches!(self.state, State::Ended | State::Waiting) {
            self.state = State::Ended;
            self.state_since = now;
            self.waiting = None;
            self.guessed = true;
            return true;
        }
        false
    }

    /// Whether it belongs in the inbox.
    pub fn needs_person(&self) -> bool {
        self.state == State::Waiting || (self.state == State::Ready && !self.seen)
    }

    /// The file its marker sits on: the last one it touched.
    pub fn target(&self) -> Option<&PathBuf> {
        self.files.first()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EditBase, FileEdit};

    fn ev(kind: EventKind) -> HookEvent {
        HookEvent {
            agent: Agent::ClaudeCode,
            session_id: "s1".into(),
            cwd: "/w".into(),
            kind,
            model: None,
            transcript: None,
            tool: None,
            call: None,
            files: Vec::new(),
            edits: Vec::new(),
            detail: None,
            summary: None,
        }
    }

    fn bash(kind: EventKind, id: &str) -> HookEvent {
        let mut e = ev(kind);
        e.tool = Some("Bash".into());
        e.call = Some(ToolCall {
            id: (!id.is_empty()).then(|| id.to_string()),
            tool: "Bash".into(),
            input: Some(crate::input_hash(
                &serde_json::json!({"command": "npm test"}),
            )),
        });
        e
    }

    #[test]
    fn moves_through_its_states() {
        let start = ev(EventKind::SessionStart);
        let mut s = Session::new(&start, 0);
        s.apply(&start, 0);
        assert_eq!(s.state, State::Idle);
        assert!(!s.needs_person());
        assert!(s.apply(&ev(EventKind::Prompt), 10));
        assert_eq!(s.state, State::Working);

        let mut ask = bash(EventKind::PermissionRequest, "");
        ask.summary = Some("Wants to run npm test".into());
        s.apply(&ask, 20);
        assert_eq!(s.state, State::Waiting);
        assert!(s.needs_person());
        // The notification that follows keeps the request's words.
        let mut note = ev(EventKind::PermissionRequest);
        note.summary = Some("Wants to use Bash".into());
        s.apply(&note, 25);
        assert_eq!(s.waiting.as_ref().unwrap().summary, "Wants to run npm test");
        // The person answered in the agent's window: the tool ran.
        s.apply(&bash(EventKind::ToolEnd, "toolu_1"), 5000);
        assert_eq!(s.state, State::Working);
        assert!(s.waiting.is_none());

        s.apply(&ev(EventKind::TurnEnd), 6000);
        assert_eq!(s.state, State::Ready);
        assert!(s.needs_person());
        // Claude Code's idle reminder doesn't turn a finished turn into a question.
        s.apply(&ev(EventKind::NeedsInput), 66_000);
        assert_eq!(s.state, State::Ready);
        s.seen = true;
        assert!(!s.needs_person());
        s.apply(&ev(EventKind::Prompt), 70_000);
        assert!(!s.seen);
        s.apply(&ev(EventKind::NeedsInput), 80_000);
        assert_eq!(s.state, State::Waiting);
        assert_eq!(s.waiting.as_ref().unwrap().reason, WaitReason::Input);
        s.apply(&ev(EventKind::SessionEnd), 90_000);
        assert_eq!(s.state, State::Ended);
        assert!(!s.guessed);
    }

    #[test]
    fn silence_ends_a_session_as_a_guess() {
        let start = ev(EventKind::SessionStart);
        let mut s = Session::new(&start, 0);
        s.apply(&ev(EventKind::Prompt), 0);
        assert!(!s.tick(SILENT_MS));
        assert!(s.tick(SILENT_MS + 1));
        assert_eq!(s.state, State::Ended);
        assert!(s.guessed);
        assert!(!s.tick(SILENT_MS * 3));
    }

    #[test]
    fn a_waiting_session_is_never_ended_by_silence() {
        let start = ev(EventKind::SessionStart);
        let mut s = Session::new(&start, 0);
        s.apply(&ev(EventKind::Prompt), 0);
        let mut ask = ev(EventKind::PermissionRequest);
        ask.tool = Some("Bash".into());
        ask.summary = Some("Wants to run npm test".into());
        s.apply(&ask, 10);
        // The person went to lunch: the request waits for them.
        assert!(!s.tick(SILENT_MS * 20));
        assert_eq!(s.state, State::Waiting);
        assert!(!s.guessed);
        assert_eq!(s.waiting.as_ref().unwrap().summary, "Wants to run npm test");
        assert!(s.needs_person());

        let mut input = Session::new(&start, 0);
        input.apply(&ev(EventKind::NeedsInput), 0);
        assert!(!input.tick(SILENT_MS * 20));
        assert_eq!(input.state, State::Waiting);

        // Once answered, silence ends it as before.
        s.apply(&ev(EventKind::TurnEnd), SILENT_MS * 20);
        assert!(s.tick(SILENT_MS * 41));
        assert_eq!(s.state, State::Ended);
        assert!(s.guessed);
    }

    #[test]
    fn keeps_recent_files_and_counts_lines() {
        let start = ev(EventKind::SessionStart);
        let mut s = Session::new(&start, 0);
        let mut e = ev(EventKind::ToolEnd);
        e.files = vec!["/w/a.ts".into()];
        e.edits = vec![FileEdit {
            path: "/w/a.ts".into(),
            inserted: vec!["x".into(), "y".into()],
            removed: vec!["z".into()],
            base: EditBase::Exact,
        }];
        s.apply(&e, 1);
        let mut read = ev(EventKind::ToolStart);
        read.files = vec!["/w/b.ts".into()];
        s.apply(&read, 2);
        assert_eq!(s.target().unwrap(), &PathBuf::from("/w/b.ts"));
        assert_eq!(s.edited, vec![PathBuf::from("/w/a.ts")]);
        assert_eq!((s.added, s.removed), (2, 1));
        assert_eq!(s.key, braid_prov::session_key("claude", "s1"));
    }
}
