//! A session's log as a person reads it (ADR-014): turns, and in each the
//! steps the agent took, with runs of the same step folded into one.
//!
//! Everything comes from the redacted event log, so there are no prompts,
//! no file contents and no output here to leak.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ToolCall;
use crate::events::{Logged, LoggedRow};

/// Files named on a folded step.
const MAX_FILES: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StepKind {
    Read,
    Edit,
    Run,
    Search,
    Web,
    /// Started a subagent.
    Agent,
    Other,
    /// Waited for the person.
    Wait,
    /// A commit with this session's lines (added by whoever knows them).
    Commit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Step {
    pub kind: StepKind,
    /// Unix milliseconds.
    pub at: i64,
    /// How long it took, over all its calls. None while it runs, and when
    /// its end was never seen.
    pub ms: Option<i64>,
    /// Calls folded into this step.
    pub count: u32,
    /// How many of them failed or were refused.
    pub failed: u32,
    /// Relative to where the agent worked, each once.
    pub files: Vec<String>,
    /// The redacted command, the host, the tool, or what it waited for.
    pub text: Option<String>,
    pub added: u64,
    pub removed: u64,
    /// The commit, and the repo it's in: a session can work in several.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Turn {
    /// The log's ID of its first event: pass it as `before` for older turns.
    pub id: i64,
    pub start: i64,
    /// None while it goes on.
    pub end: Option<i64>,
    /// It began with a prompt; not when the log starts in the middle, or
    /// for what happened before the first one.
    pub prompt: bool,
    /// Milliseconds it waited for the person.
    pub waited: i64,
    pub steps: Vec<Step>,
}

struct Call {
    call: Option<ToolCall>,
    tool: String,
    /// Its step in the turn.
    step: usize,
}

struct Building {
    turn: Turn,
    calls: Vec<Call>,
    /// The step of an open wait, and the call it asks about.
    wait: Option<(usize, bool, Option<ToolCall>)>,
    last: i64,
}

impl Building {
    fn new(row: &LoggedRow, prompt: bool) -> Building {
        Building {
            turn: Turn {
                id: row.id,
                start: row.at,
                end: None,
                prompt,
                waited: 0,
                steps: Vec::new(),
            },
            calls: Vec::new(),
            wait: None,
            last: row.at,
        }
    }

    fn step(&mut self, kind: StepKind, at: i64, text: Option<String>, files: &[String]) -> usize {
        self.turn.steps.push(Step {
            kind,
            at,
            ms: None,
            count: 1,
            failed: 0,
            files: files.to_vec(),
            text,
            added: 0,
            removed: 0,
            sha: None,
            repo: None,
        });
        self.turn.steps.len() - 1
    }

    fn start_call(&mut self, at: i64, l: &Logged) -> usize {
        let tool = l.tool.clone().unwrap_or_default();
        let kind = kind_of(&tool);
        let text = l
            .detail
            .clone()
            .or_else(|| matches!(kind, StepKind::Other).then(|| tool.clone()));
        let step = self.step(kind, at, text, &l.files);
        self.calls.push(Call {
            call: l.call.clone(),
            tool,
            step,
        });
        step
    }

    fn end_call(&mut self, at: i64, l: &Logged, failed: bool) {
        let tool = l.tool.clone().unwrap_or_default();
        let found = self.calls.iter().position(|c| match (&c.call, &l.call) {
            (Some(a), Some(b)) => a.matches(b),
            _ => c.tool == tool,
        });
        // Its start was never logged: it counts, without a length.
        let (step, began) = match found {
            Some(i) => {
                let c = self.calls.remove(i);
                (c.step, true)
            }
            None => {
                let s = self.start_call(at, l);
                self.calls.pop();
                (s, false)
            }
        };
        let s = &mut self.turn.steps[step];
        if began {
            s.ms = Some((at - s.at).max(0));
        }
        if !l.files.is_empty() {
            s.files.clone_from(&l.files);
        }
        s.failed = u32::from(failed);
        s.added = l.inserted as u64;
        s.removed = l.removed as u64;
    }

    fn answered(&mut self, at: i64) {
        if let Some((step, _, _)) = self.wait.take() {
            let s = &mut self.turn.steps[step];
            let ms = (at - s.at).max(0);
            s.ms = Some(ms);
            self.turn.waited += ms;
        }
    }

    /// The same rules a session's state follows (`session.rs`): a
    /// permission request is answered by its own call's outcome, a question
    /// by anything the agent does next.
    fn maybe_answered(&mut self, at: i64, l: &Logged, outcome: bool) {
        let answered = match &self.wait {
            None => false,
            Some((_, false, _)) => true,
            Some((_, true, asked)) => {
                outcome
                    && match (asked, &l.call) {
                        (Some(a), Some(b)) => a.matches(b),
                        _ => false,
                    }
            }
        };
        if answered {
            self.answered(at);
        }
    }

    fn finish(mut self, closed: bool) -> Turn {
        if closed && self.turn.end.is_none() {
            self.turn.end = Some(self.last);
        }
        self.turn.steps = fold(self.turn.steps);
        self.turn
    }
}

/// Groups a session's log, oldest first, into turns, oldest first. `over`
/// is when something is known to have ended the last one: the prompt after
/// these rows, or the session's end.
pub fn turns(rows: &[LoggedRow], over: Option<i64>) -> Vec<Turn> {
    let mut out: Vec<Turn> = Vec::new();
    let mut now: Option<Building> = None;
    for row in rows {
        let (at, l) = (row.at, &row.what);
        if l.kind == "prompt" {
            if let Some(mut b) = now.take() {
                b.answered(at);
                if b.turn.prompt || !b.turn.steps.is_empty() {
                    out.push(b.finish(true));
                }
            }
            now = Some(Building::new(row, true));
            continue;
        }
        let b = now.get_or_insert_with(|| Building::new(row, false));
        match l.kind.as_str() {
            "tool_start" => {
                b.maybe_answered(at, l, false);
                // It carried on after saying it was done (a Stop hook sent
                // it back to work).
                b.turn.end = None;
                b.start_call(at, l);
            }
            "tool_end" | "tool_failed" => {
                b.maybe_answered(at, l, true);
                b.end_call(at, l, l.kind == "tool_failed");
            }
            "permission_request" => {
                // The notification that follows a request says nothing new.
                if !matches!(b.wait, Some((_, true, _))) {
                    b.answered(at);
                    let text = l.summary.clone();
                    let step = b.step(StepKind::Wait, at, text, &[]);
                    b.wait = Some((step, true, l.call.clone()));
                }
            }
            "needs_input" => {
                if b.wait.is_none() && b.turn.end.is_none() {
                    let step = b.step(StepKind::Wait, at, l.summary.clone(), &[]);
                    b.wait = Some((step, false, None));
                }
            }
            "permission_denied" => {
                b.answered(at);
                b.end_call(at, l, true);
            }
            "turn_end" => {
                b.answered(at);
                b.turn.end = Some(at);
            }
            // Not part of the turn, which can have been over for hours: a
            // turn that never said it ended stopped at its last event, and
            // whatever it waited for never came.
            "session_start" | "session_end" => {
                b.wait = None;
                if l.kind == "session_end" && b.turn.end.is_none() {
                    b.turn.end = Some(b.last);
                }
                continue;
            }
            _ => {}
        }
        b.last = at;
    }
    if let Some(mut b) = now
        && (b.turn.prompt || !b.turn.steps.is_empty())
    {
        if let Some(at) = over {
            b.answered(at);
        }
        out.push(b.finish(over.is_some()));
    }
    out
}

/// What a session did to one file, over its whole log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWork {
    /// The whole path: the agent may have worked in several folders.
    pub path: PathBuf,
    pub added: u64,
    pub removed: u64,
    pub edits: u32,
    /// Unix milliseconds of the last edit.
    pub last: i64,
}

/// The files a session edited, the last one first. `cwd` is where it is now.
pub fn files(rows: &[LoggedRow], cwd: &Path) -> Vec<FileWork> {
    let mut by: HashMap<PathBuf, FileWork> = HashMap::new();
    for r in rows.iter().filter(|r| r.what.kind == "tool_end") {
        for (path, added, removed) in r.what.edits() {
            let path = r.what.full(path, cwd);
            let f = by.entry(path.clone()).or_insert_with(|| FileWork {
                path,
                added: 0,
                removed: 0,
                edits: 0,
                last: 0,
            });
            f.added += added as u64;
            f.removed += removed as u64;
            f.edits += 1;
            f.last = f.last.max(r.at);
        }
    }
    let mut out: Vec<FileWork> = by.into_values().collect();
    out.sort_by(|a, b| b.last.cmp(&a.last).then_with(|| a.path.cmp(&b.path)));
    out
}

fn kind_of(tool: &str) -> StepKind {
    match tool {
        "Read" | "NotebookRead" | "view_image" => StepKind::Read,
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" | "apply_patch" => StepKind::Edit,
        "Bash" | "shell" | "exec_command" | "local_shell" => StepKind::Run,
        "Grep" | "Glob" | "LS" | "ToolSearch" => StepKind::Search,
        "WebFetch" | "WebSearch" | "web_search" => StepKind::Web,
        "Task" | "Agent" => StepKind::Agent,
        _ => StepKind::Other,
    }
}

/// Joins neighbours that say the same: edits of one file, reads, searches,
/// subagents, and the same command or tool again.
fn fold(steps: Vec<Step>) -> Vec<Step> {
    let mut out: Vec<Step> = Vec::new();
    for s in steps {
        let same = out.last().is_some_and(|p| {
            p.kind == s.kind
                && match s.kind {
                    StepKind::Read | StepKind::Search | StepKind::Agent => true,
                    StepKind::Edit => p.files == s.files,
                    StepKind::Run | StepKind::Web | StepKind::Other => p.text == s.text,
                    StepKind::Wait | StepKind::Commit => false,
                }
        });
        match out.last_mut() {
            Some(p) if same => {
                p.count += s.count;
                p.failed += s.failed;
                p.added += s.added;
                p.removed += s.removed;
                p.ms = match (p.ms, s.ms) {
                    (Some(a), Some(b)) => Some(a + b),
                    // Still running, or its end was lost.
                    _ => None,
                };
                for f in s.files {
                    if !p.files.contains(&f) && p.files.len() < MAX_FILES {
                        p.files.push(f);
                    }
                }
            }
            _ => out.push(s),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Log(Vec<LoggedRow>);

    impl Log {
        fn new() -> Log {
            Log(Vec::new())
        }

        fn add(&mut self, at: i64, kind: &str) -> &mut Logged {
            self.0.push(LoggedRow {
                id: self.0.len() as i64 + 1,
                at,
                what: Logged {
                    kind: kind.into(),
                    ..Logged::default()
                },
            });
            &mut self.0.last_mut().unwrap().what
        }

        fn tool(&mut self, at: i64, kind: &str, tool: &str, id: &str, file: &str) -> &mut Logged {
            let l = self.add(at, kind);
            l.tool = Some(tool.into());
            l.call = Some(ToolCall {
                id: (!id.is_empty()).then(|| id.into()),
                tool: tool.into(),
                input: Some(7),
            });
            if !file.is_empty() {
                l.files = vec![file.into()];
            }
            l
        }

        fn call(&mut self, from: i64, to: i64, tool: &str, id: &str, file: &str) -> &mut Logged {
            self.tool(from, "tool_start", tool, id, file);
            self.tool(to, "tool_end", tool, id, file)
        }
    }

    #[test]
    fn a_session_reads_as_turns_of_folded_steps() {
        let mut log = Log::new();
        log.add(0, "session_start");
        log.add(10, "prompt");
        log.call(20, 25, "Read", "1", "a.ts");
        log.call(30, 32, "Read", "2", "b.ts");
        for (i, at) in [40, 50, 60, 70].into_iter().enumerate() {
            let l = log.call(at, at + 5, "Edit", &format!("e{i}"), "useCart.ts");
            (l.inserted, l.removed) = (10, 2);
        }
        log.call(80, 90, "Edit", "f", "other.ts");
        log.tool(100, "tool_start", "Bash", "b", "").detail = Some("npm test".into());
        log.tool(4_100, "tool_failed", "Bash", "b", "").detail = Some("npm test".into());
        log.add(4_200, "turn_end");
        log.add(9_000, "prompt");
        log.call(9_100, 9_101, "Grep", "g", "");
        let t = turns(&log.0, None);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].id, t[0].start, t[0].end), (2, 10, Some(4_200)));
        let kinds: Vec<_> = t[0].steps.iter().map(|s| (s.kind, s.count)).collect();
        assert_eq!(
            kinds,
            [
                (StepKind::Read, 2),
                (StepKind::Edit, 4),
                (StepKind::Edit, 1),
                (StepKind::Run, 1)
            ]
        );
        assert_eq!(t[0].steps[0].files, ["a.ts", "b.ts"]);
        assert_eq!((t[0].steps[1].added, t[0].steps[1].removed), (40, 8));
        assert_eq!(t[0].steps[1].ms, Some(20));
        let run = &t[0].steps[3];
        assert_eq!((run.ms, run.failed), (Some(4_000), 1));
        assert_eq!(run.text.as_deref(), Some("npm test"));
        // The second one is still going, until the session is known to be over.
        assert_eq!(t[1].end, None);
        assert_eq!(turns(&log.0, Some(9_500))[1].end, Some(9_101));
    }

    #[test]
    fn waiting_ends_with_its_own_call_and_is_added_up() {
        let mut log = Log::new();
        log.add(0, "prompt");
        log.tool(10, "tool_start", "Bash", "b", "")
            .call
            .as_mut()
            .unwrap()
            .input = Some(1);
        let l = log.tool(20, "permission_request", "Bash", "", "");
        l.call.as_mut().unwrap().input = Some(1);
        l.summary = Some("Wants to run npm test".into());
        // The notification of the same request, and another call's end.
        log.add(21, "permission_request").summary = Some("Wants to use Bash".into());
        log.call(22, 500, "Read", "r", "a.ts");
        log.tool(1_020, "tool_end", "Bash", "b", "")
            .call
            .as_mut()
            .unwrap()
            .input = Some(1);
        log.add(1_100, "needs_input").summary = Some("Asks you a question".into());
        log.call(3_100, 3_110, "Read", "r2", "a.ts");
        log.add(3_200, "turn_end");
        // An idle reminder after the turn isn't part of it.
        log.add(60_000, "needs_input");
        let t = turns(&log.0, None);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].waited, 1_000 + 2_000);
        assert_eq!(t[0].end, Some(3_200));
        let waits: Vec<_> = t[0]
            .steps
            .iter()
            .filter(|s| s.kind == StepKind::Wait)
            .map(|s| (s.text.as_deref(), s.ms))
            .collect();
        assert_eq!(
            waits,
            [
                (Some("Wants to run npm test"), Some(1_000)),
                (Some("Asks you a question"), Some(2_000))
            ]
        );
    }

    #[test]
    fn missing_halves_and_late_events_dont_break_it() {
        let mut log = Log::new();
        // The log starts in the middle, with an end whose start is gone.
        log.tool(5, "tool_end", "Bash", "gone", "").detail = Some("ls".into());
        log.add(10, "prompt");
        log.tool(20, "tool_start", "Bash", "lost", "").detail = Some("sleep 9".into());
        log.add(30, "turn_end");
        // Late: its turn is over, but it still belongs to it.
        log.tool(40, "tool_end", "Bash", "lost", "").detail = Some("sleep 9".into());
        // Back to work after saying it was done.
        log.tool(50, "tool_start", "Bash", "again", "").detail = Some("ls".into());
        log.add(60, "something_new");
        // Interrupted: no end was ever sent.
        log.add(100, "prompt");
        log.add(110, "turn_end");
        let t = turns(&log.0, Some(200));
        assert_eq!(
            t.iter().map(|t| t.prompt).collect::<Vec<_>>(),
            [false, true, true]
        );
        assert_eq!(t[0].steps[0].ms, None);
        assert_eq!(t[1].steps[0].ms, Some(20));
        assert_eq!(t[1].steps[1].ms, None);
        assert_eq!(t[1].end, Some(60));
        assert!(t[2].steps.is_empty());
    }

    #[test]
    fn coming_and_going_isnt_part_of_a_turn() {
        const HOUR: i64 = 3_600_000;
        let mut log = Log::new();
        log.add(0, "prompt");
        log.call(10, 20, "Read", "a", "a.ts");
        log.add(100, "turn_end");
        // Interrupted while it asked: nothing says so.
        log.add(200, "prompt");
        log.call(210, 220, "Read", "b", "a.ts");
        log.tool(230, "permission_request", "Bash", "", "");
        // Closed for the night and resumed.
        log.add(HOUR, "session_end");
        log.add(9 * HOUR, "session_start");
        log.add(9 * HOUR + 5, "prompt");
        log.add(9 * HOUR + 9, "turn_end");
        log.add(12 * HOUR, "session_end");
        let t = turns(&log.0, Some(12 * HOUR));
        let ends: Vec<_> = t.iter().map(|t| (t.end, t.waited)).collect();
        assert_eq!(
            ends,
            [(Some(100), 0), (Some(230), 0), (Some(9 * HOUR + 9), 0)]
        );

        // The terminal was killed, so there was no end to log either.
        let mut log = Log::new();
        log.add(0, "prompt");
        log.call(10, 20, "Read", "a", "a.ts");
        log.add(9 * HOUR, "session_start");
        log.add(9 * HOUR + 5, "prompt");
        assert_eq!(turns(&log.0, None)[0].end, Some(20));

        // Its context was compacted halfway: still the same turn.
        let mut log = Log::new();
        log.add(0, "prompt");
        log.add(5, "session_start");
        log.call(10, 20, "Read", "a", "a.ts");
        let t = turns(&log.0, None);
        assert_eq!((t.len(), t[0].end, t[0].steps.len()), (1, None, 1));
    }

    #[test]
    fn a_patch_over_several_files_counts_each_ones_lines() {
        use crate::events::LoggedEdit;
        let mut log = Log::new();
        let l = log.call(1, 2, "apply_patch", "p", "a.ts");
        l.files.push("b.ts".into());
        (l.inserted, l.removed) = (7, 1);
        l.each = [("a.ts", 5, 1), ("b.ts", 2, 0)]
            .map(|(path, inserted, removed)| LoggedEdit {
                path: path.into(),
                inserted,
                removed,
            })
            .into();
        // By another name, from another folder.
        let l = log.call(3, 4, "Edit", "e", "../b.ts");
        (l.inserted, l.cwd) = (1, Some("/w/src".into()));
        log.call(5, 6, "Read", "r", "c.ts");
        let f: Vec<_> = files(&log.0, Path::new("/w"))
            .into_iter()
            .map(|f| (f.path, f.added, f.removed, f.edits))
            .collect();
        assert_eq!(
            f,
            [("/w/b.ts".into(), 3, 0, 2), ("/w/a.ts".into(), 5, 1, 1)]
        );
    }

    #[test]
    fn logs_from_before_calls_were_named_still_pair() {
        let mut log = Log::new();
        log.add(0, "prompt");
        log.add(1, "tool_start").tool = Some("Bash".into());
        log.add(9, "tool_end").tool = Some("Bash".into());
        let t = turns(&log.0, None);
        assert_eq!(t[0].steps.len(), 1);
        assert_eq!(t[0].steps[0].ms, Some(8));
    }
}
