//! Activities: every git command the git client runs, with its output as
//! it arrives, progress from git's own progress lines, and cancel. Sent to
//! clients as `activity` frames; the last hundred are kept for the panel.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use braid_stream::WireActivity;
use tokio::sync::broadcast;

use super::RepoEvent;
use crate::state::lock;

tokio::task_local! {
    /// The ID the client wants its write's activity to have (the
    /// `x-braid-activity` header), so it can cancel it without waiting to be
    /// told which one it is.
    pub static WANTED: Option<String>;
}

/// Output kept per activity.
const OUTPUT_MAX: usize = 16 * 1024;
/// Activities kept for the panel.
const KEEP: usize = 100;
/// At most one frame per activity this often while it runs.
const FRAME_EVERY: Duration = Duration::from_millis(200);
/// Commands listed per activity.
const COMMANDS_MAX: usize = 40;

pub struct Act {
    pub cancel: AtomicBool,
    wire: Mutex<WireActivity>,
    last_sent: Mutex<Instant>,
    events: broadcast::Sender<RepoEvent>,
}

impl Act {
    pub fn id(&self) -> String {
        lock(&self.wire).id.clone()
    }

    pub fn snapshot(&self) -> WireActivity {
        lock(&self.wire).clone()
    }

    /// A command it is about to run.
    pub fn ran(&self, command: &str) {
        let w = {
            let mut w = lock(&self.wire);
            match w.command.lines().count() {
                0 => w.command = command.to_string(),
                n if n < COMMANDS_MAX => {
                    w.command.push('\n');
                    w.command.push_str(command);
                }
                COMMANDS_MAX => w.command.push_str("\n…"),
                _ => return,
            }
            w.clone()
        };
        let _ = self.events.send(RepoEvent::Activity(w));
    }

    /// Runs `f` on this thread, listing the commands it runs.
    pub fn watch<T>(self: &Arc<Self>, f: impl FnOnce() -> T) -> T {
        let act = self.clone();
        braid_git::run::watch_commands(move |c| act.ran(c), f)
    }

    /// One line (or progress update) of output.
    pub fn line(&self, line: &str) {
        let line = &braid_git::run::redact(line);
        let send = {
            let mut w = lock(&self.wire);
            if let Some(p) = progress(line) {
                w.progress = Some(p);
            }
            w.output.push_str(line);
            w.output.push('\n');
            if w.output.len() > OUTPUT_MAX {
                let mut cut = w.output.len() - OUTPUT_MAX;
                while !w.output.is_char_boundary(cut) {
                    cut += 1;
                }
                w.output.drain(..cut);
            }
            let mut last = lock(&self.last_sent);
            if last.elapsed() >= FRAME_EVERY {
                *last = Instant::now();
                Some(w.clone())
            } else {
                None
            }
        };
        if let Some(w) = send {
            let _ = self.events.send(RepoEvent::Activity(w));
        }
    }

    /// Ends it as `ok`, `failed` or `cancelled`.
    pub fn finish(&self, state: &str, output: Option<&str>) {
        let w = {
            let mut w = lock(&self.wire);
            w.state = state.to_string();
            w.ended = Some(crate::agents::now_ms());
            if state == "ok" {
                w.progress = Some(1.0);
            }
            // Keep git's own transcript when the live lines missed it (a
            // command run without live output).
            if w.output.is_empty()
                && let Some(o) = output
            {
                let o = &braid_git::run::redact(o);
                let start = o.len().saturating_sub(OUTPUT_MAX);
                let mut start = start;
                while !o.is_char_boundary(start) {
                    start += 1;
                }
                w.output = o[start..].to_string();
            }
            w.clone()
        };
        let _ = self.events.send(RepoEvent::Activity(w));
    }
}

/// The last percentage in a progress line: `Receiving objects:  45% (9/20)`.
fn progress(line: &str) -> Option<f32> {
    let i = line.rfind('%')?;
    let digits: String = line[..i]
        .chars()
        .rev()
        .take_while(char::is_ascii_digit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let n: f32 = digits.parse().ok()?;
    Some((n / 100.0).clamp(0.0, 1.0))
}

#[derive(Default)]
pub struct Activities {
    list: Mutex<VecDeque<Arc<Act>>>,
}

impl Activities {
    /// Starts one that cancel stops: its worker reads [`Act::cancel`].
    pub fn start(
        &self,
        events: &broadcast::Sender<RepoEvent>,
        ws: &str,
        repo: &str,
        title: &str,
    ) -> Arc<Act> {
        self.begin(events, ws, repo, title, true)
    }

    /// Starts one that runs to its end.
    pub fn start_fixed(
        &self,
        events: &broadcast::Sender<RepoEvent>,
        ws: &str,
        repo: &str,
        title: &str,
    ) -> Arc<Act> {
        self.begin(events, ws, repo, title, false)
    }

    fn begin(
        &self,
        events: &broadcast::Sender<RepoEvent>,
        ws: &str,
        repo: &str,
        title: &str,
        can_cancel: bool,
    ) -> Arc<Act> {
        let wanted = WANTED.try_with(Clone::clone).ok().flatten();
        let id = wanted
            .filter(|id| !lock(&self.list).iter().any(|a| a.id() == *id))
            .unwrap_or_else(|| ulid::Ulid::new().to_string());
        let wire = WireActivity {
            id,
            ws: ws.to_string(),
            repo: repo.to_string(),
            title: braid_git::run::redact(title),
            command: String::new(),
            can_cancel,
            state: "running".into(),
            started: crate::agents::now_ms(),
            ended: None,
            progress: None,
            output: String::new(),
        };
        let act = Arc::new(Act {
            cancel: AtomicBool::new(false),
            wire: Mutex::new(wire.clone()),
            last_sent: Mutex::new(Instant::now()),
            events: events.clone(),
        });
        {
            let mut list = lock(&self.list);
            list.push_front(act.clone());
            // The oldest that ended goes; one still running can be cancelled.
            while list.len() > KEEP
                && let Some(i) = list.iter().rposition(|a| a.snapshot().state != "running")
            {
                list.remove(i);
            }
        }
        let _ = events.send(RepoEvent::Activity(wire));
        act
    }

    /// [`Activities::start`] for something that runs again and again: it
    /// takes the place of its last run, which has ended.
    pub fn start_again(
        &self,
        events: &broadcast::Sender<RepoEvent>,
        id: &str,
        ws: &str,
        repo: &str,
        title: &str,
    ) -> Arc<Act> {
        lock(&self.list).retain(|a| a.id() != id || a.snapshot().state == "running");
        WANTED.sync_scope(Some(id.to_string()), || self.start(events, ws, repo, title))
    }

    /// The workspace's activities, newest first.
    pub fn list(&self, ws: &str) -> Vec<WireActivity> {
        lock(&self.list)
            .iter()
            .map(|a| a.snapshot())
            .filter(|a| a.ws == ws)
            .collect()
    }

    /// Asks a running activity to stop. False when there is no such
    /// activity or it already ended.
    pub fn cancel(&self, id: &str) -> bool {
        let list = lock(&self.list);
        let Some(a) = list.iter().find(|a| a.id() == id) else {
            return false;
        };
        let w = a.snapshot();
        if w.state != "running" || !w.can_cancel {
            return false;
        }
        a.cancel.store(true, Ordering::Relaxed);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_reads_the_last_percentage() {
        assert_eq!(progress("Receiving objects:  45% (9/20)"), Some(0.45));
        assert_eq!(progress("Resolving deltas: 100% (3/3), done."), Some(1.0));
        assert_eq!(progress("To origin"), None);
    }

    #[test]
    fn output_keeps_the_tail_and_frames_are_throttled() {
        let (tx, mut rx) = broadcast::channel(16);
        let acts = Activities::default();
        let a = acts.start(&tx, "w", "r", "Fetch");
        assert!(rx.try_recv().is_ok(), "start sends a frame");
        for i in 0..2000 {
            a.line(&format!("line {i} {}", "x".repeat(20)));
        }
        let snap = a.snapshot();
        assert!(snap.output.len() <= OUTPUT_MAX);
        assert!(snap.output.contains("line 1999"));
        assert!(rx.try_recv().is_err(), "no frame within the first 200 ms");
        assert!(acts.cancel(&a.id()));
        a.finish("cancelled", None);
        assert!(
            !acts.cancel(&a.id()),
            "an ended activity can't be cancelled"
        );
        assert_eq!(acts.list("w").len(), 1);
        let fixed = acts.start_fixed(&tx, "w", "r", "Remove worktree");
        assert!(!acts.cancel(&fixed.id()), "it runs to its end");
        assert!(acts.list("other").is_empty());
    }
}
