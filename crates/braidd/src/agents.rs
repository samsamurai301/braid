//! The fleet (ADR-012): agent sessions built from hook events, placed on
//! the map, and streamed to every client of their workspace.
//!
//! Hook handlers only log and queue; this module's worker thread does the
//! rest afterwards: session state, the provenance ledger, where each
//! session's marker goes, and the authorship overlay for edited files.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use braid_agents::capture::{Resolver, canonical_file, record};
use braid_agents::session::{SILENT_MS, Terminal};
use braid_agents::{Agent, EventKind, EventLog, HookEvent, Session, State};
use braid_git::Repo;
use braid_graph::{NodeId, RepoInfo};
use braid_prov::Ledger;
use braid_prov::links::Links;
use braid_stream::{WireSession, WireUsage};
use tokio::sync::broadcast;

use crate::edits::{Edit, Edits};
use crate::prov::AuthJob;
use crate::state::{AppState, WsHandle, lock};

/// Ended sessions stay in the fleet this long.
const SHOW_ENDED_MS: i64 = 60 * 60 * 1000;

pub fn now_ms() -> i64 {
    braid_prov::ledger::now_ms()
}

pub enum Job {
    Hook {
        event: Box<HookEvent>,
        terminal: Terminal,
        at: i64,
        /// Edits already went to the ledger (the shim did it while braidd was down).
        edits_done: bool,
    },
    Seen(String),
    Tick,
    /// Everything sent before this is done.
    Reached(Sender<()>),
}

/// Where a session is on the map.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub ws: Option<String>,
    pub repo: Option<NodeId>,
    pub repo_name: Option<String>,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub root: Option<PathBuf>,
    pub target: Vec<String>,
    pub file: Option<String>,
    pub files: Vec<String>,
}

#[derive(Default)]
pub struct Fleet {
    pub sessions: HashMap<(Agent, String), Session>,
    pub placed: HashMap<String, Placement>,
    /// Session ID → what it used, once something was read.
    pub usage: HashMap<String, WireUsage>,
    /// Workspace → session ID → overlaps to warn about.
    pub overlaps: HashMap<String, HashMap<String, u32>>,
}

impl Fleet {
    pub fn by_id(&self, id: &str) -> Option<&Session> {
        self.sessions.values().find(|s| s.id == id)
    }

    /// The sessions a workspace's clients see, newest first.
    pub fn wire(&self, ws: &str, now: i64) -> Vec<WireSession> {
        let mut out: Vec<(i64, WireSession)> = self
            .sessions
            .values()
            .filter(|s| s.state != State::Ended || now - s.state_since < SHOW_ENDED_MS)
            .filter_map(|s| {
                let p = self.placed.get(&s.id)?;
                (p.ws.as_deref() == Some(ws)).then(|| (s.started, self.one(s, p)))
            })
            .collect();
        out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        out.into_iter().map(|(_, w)| w).collect()
    }
}

impl Fleet {
    pub fn one(&self, s: &Session, p: &Placement) -> WireSession {
        let overlaps =
            p.ws.as_ref()
                .and_then(|ws| self.overlaps.get(ws)?.get(&s.id));
        WireSession {
            usage: self.usage.get(&s.id).copied(),
            overlaps: overlaps.copied().unwrap_or(0),
            ..wire(s, p)
        }
    }
}

pub fn wire(s: &Session, p: &Placement) -> WireSession {
    WireSession {
        id: s.id.clone(),
        agent: s.agent.slug().into(),
        name: s.agent.name().into(),
        monogram: s.agent.monogram().into(),
        model: s.model.clone(),
        state: s.state.as_str().into(),
        reason: s.waiting.as_ref().map(|w| {
            match w.reason {
                braid_agents::WaitReason::Permission => "permission",
                braid_agents::WaitReason::Input => "input",
            }
            .to_string()
        }),
        summary: s.waiting.as_ref().map(|w| w.summary.clone()),
        guessed: s.guessed,
        seen: s.seen,
        inbox: s.needs_person(),
        repo: p.repo.map(|r| r.to_string()),
        repo_name: p.repo_name.clone(),
        branch: p.branch.clone(),
        worktree: p.worktree.clone(),
        cwd: s.cwd.display().to_string(),
        target: p.target.clone(),
        file: p.file.clone(),
        files: p.files.iter().take(5).cloned().collect(),
        edited: u32::try_from(s.edited.len()).unwrap_or(u32::MAX),
        added: s.added,
        removed: s.removed,
        started: s.started,
        since: s.state_since,
        last: s.last_event,
        focusable: !s.terminal.is_empty(),
        usage: None,
        overlaps: 0,
    }
}

pub struct Agents {
    pub fleet: Mutex<Fleet>,
    /// The ID of a workspace whose sessions changed.
    pub changed: broadcast::Sender<String>,
    pub ledger: Mutex<Option<Ledger>>,
    log: Mutex<Option<EventLog>>,
    /// A second connection to the same log, so a long read never holds up
    /// a hook.
    pub store: Mutex<Option<EventLog>>,
    pub usage: crate::usage::Usage,
    /// What agents wrote in the last day.
    pub edits: Edits,
    /// Repo → what its notes say about commits and sessions.
    links: Mutex<HashMap<PathBuf, Arc<Mutex<Links>>>>,
    commons: Mutex<HashMap<PathBuf, Option<PathBuf>>>,
    tx: Mutex<Option<Sender<Job>>>,
    rx: Mutex<Option<Receiver<Job>>>,
    home: PathBuf,
}

impl Agents {
    pub fn open(home: &Path) -> Agents {
        let log = EventLog::open_in(home)
            .map_err(|e| tracing::warn!("no event log: {e}"))
            .ok();
        let ledger = Ledger::open_in(home)
            .map_err(|e| tracing::warn!("no provenance ledger: {e}"))
            .ok();
        let (tx, rx) = mpsc::channel();
        Agents {
            fleet: Mutex::new(Fleet::default()),
            changed: broadcast::channel(64).0,
            ledger: Mutex::new(ledger),
            log: Mutex::new(log),
            store: Mutex::new(EventLog::open_in(home).ok()),
            usage: crate::usage::Usage::new(home),
            edits: Edits::default(),
            links: Mutex::new(HashMap::new()),
            commons: Mutex::new(HashMap::new()),
            tx: Mutex::new(Some(tx)),
            rx: Mutex::new(Some(rx)),
            home: home.to_path_buf(),
        }
    }

    /// Logs an event, before the hook gets its reply.
    pub fn log(&self, e: &HookEvent, at: i64) {
        if let Some(log) = lock(&self.log).as_ref()
            && let Err(err) = log.append(e, at)
        {
            tracing::warn!("can't log a hook event: {err}");
        }
    }

    /// A checkout's shared git folder, asked of git once.
    pub fn common_dir(&self, root: &Path) -> Option<PathBuf> {
        lock(&self.commons)
            .entry(root.to_path_buf())
            .or_insert_with(|| Repo::open(root).ok().and_then(|g| g.common_dir().ok()))
            .clone()
    }

    pub fn handle(&self, app: &AppState, ws: &str) -> Option<Arc<WsHandle>> {
        let handles = app.workspaces.blocking_read();
        handles.iter().find(|h| h.id == ws).cloned()
    }

    /// The workspace repo with this shared git folder. Blocking.
    pub fn repo_of(&self, app: &AppState, common: &Path) -> Option<(Arc<WsHandle>, RepoInfo)> {
        let handles = app.workspaces.blocking_read().clone();
        for h in handles {
            let repos = h.lock().ws.repos();
            let hit = repos
                .into_iter()
                .filter(|r| r.error.is_none())
                .find(|r| self.common_dir(&r.root).as_deref() == Some(common));
            if let Some(r) = hit {
                return Some((h, r));
            }
        }
        None
    }

    /// The repo's commit and session links, as its notes are now.
    pub fn links(&self, repo: &Repo) -> braid_prov::Result<Arc<Mutex<Links>>> {
        let links = lock(&self.links)
            .entry(repo.root().to_path_buf())
            .or_default()
            .clone();
        lock(&links).refresh(repo)?;
        Ok(links)
    }

    pub fn send(&self, job: Job) {
        if let Some(tx) = lock(&self.tx).as_ref() {
            let _ = tx.send(job);
        }
    }

    /// Waits until every event that came before now is dealt with: what an
    /// agent wrote has to be in the ledger before its commit is sealed.
    /// Blocking; false when that took longer than `most`.
    pub fn caught_up(&self, most: Duration) -> bool {
        // Not started: nobody will get to them.
        if lock(&self.rx).is_some() {
            return true;
        }
        let (done, reached) = mpsc::channel();
        self.send(Job::Reached(done));
        reached.recv_timeout(most).is_ok()
    }

    /// Starts the worker and the clock, once.
    pub fn start(&self, app: Arc<AppState>) {
        let Some(rx) = lock(&self.rx).take() else {
            return;
        };
        self.usage.start(app.clone());
        let worker_app = app.clone();
        let spawned = std::thread::Builder::new()
            .name("braid-agents".into())
            .spawn(move || worker(worker_app, rx));
        if let Err(e) = spawned {
            tracing::warn!("can't start the agents thread: {e}");
            return;
        }
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(10));
            loop {
                tick.tick().await;
                app.agents.send(Job::Tick);
            }
        });
    }
}

struct Worker {
    app: Arc<AppState>,
    resolver: Resolver,
    /// Worktree root → branch, refreshed on turn ends.
    branches: HashMap<PathBuf, Option<String>>,
    dirty: HashSet<String>,
    /// Workspaces an agent wrote in since the last flush.
    written: HashSet<String>,
}

fn worker(app: Arc<AppState>, rx: Receiver<Job>) {
    let mut w = Worker {
        app,
        resolver: Resolver::default(),
        branches: HashMap::new(),
        dirty: HashSet::new(),
        written: HashSet::new(),
    };
    w.restore();
    w.restore_edits();
    w.replay_spool();
    w.flush();
    while let Ok(job) = rx.recv() {
        w.handle(job);
        while let Ok(job) = rx.try_recv() {
            w.handle(job);
        }
        w.flush();
    }
}

impl Worker {
    fn flush(&mut self) {
        for ws in self.dirty.drain() {
            let _ = self.app.agents.changed.send(ws);
        }
        for ws in self.written.drain() {
            if let Some(h) = self.app.agents.handle(&self.app, &ws) {
                self.app.agents.edits.tell(&h, now_ms());
            }
        }
    }

    /// Keeps an edit for the Agents lens and the overlap checks.
    fn wrote(
        &mut self,
        s: (Agent, &str),
        path: &Path,
        at: i64,
        (added, removed): (usize, usize),
    ) -> Option<Arc<WsHandle>> {
        let (wt, rel) = self.resolver.locate(path)?;
        let (h, repo) = self.app.agents.repo_of(&self.app, &wt.common_dir)?;
        self.written.insert(h.id.clone());
        self.app.agents.edits.add([Edit {
            at,
            session: s.1.to_string(),
            agent: s.0,
            ws: h.id.clone(),
            repo: repo.id,
            checkout: wt.root,
            path: rel,
            added: added as u64,
            removed: removed as u64,
        }]);
        Some(h)
    }

    /// The last day's edits, from the log.
    fn restore_edits(&mut self) {
        let since = now_ms() - crate::edits::DAY_MS;
        let logged = lock(&self.app.agents.log)
            .as_ref()
            .and_then(|l| l.edits_since(since).ok())
            .unwrap_or_default();
        for (at, agent, session, what) in logged {
            let Some(agent) = Agent::from_slug(&agent) else {
                continue;
            };
            let found = lock(&self.app.agents.fleet)
                .sessions
                .get(&(agent, session))
                .map(|s| (s.id.clone(), s.cwd.clone()));
            let Some((id, cwd)) = found else { continue };
            for (path, added, removed) in what.edits() {
                self.wrote((agent, &id), &what.full(path, &cwd), at, (added, removed));
            }
        }
    }

    /// Loads the sessions braidd knew before it restarted.
    fn restore(&mut self) {
        let since = now_ms() - braid_agents::events::KEEP_SESSIONS.as_millis() as i64;
        let loaded = lock(&self.app.agents.log)
            .as_ref()
            .and_then(|l| l.load_sessions(since).ok())
            .unwrap_or_default();
        let now = now_ms();
        for mut s in loaded {
            s.tick(now);
            let p = self.place(&s, false);
            if let Some(ws) = &p.ws {
                self.dirty.insert(ws.clone());
            }
            self.read_usage(&s, p.ws.as_deref());
            let mut fleet = lock(&self.app.agents.fleet);
            fleet.placed.insert(s.id.clone(), p);
            fleet.sessions.insert((s.agent, s.agent_session.clone()), s);
        }
    }

    /// Has the session's usage read, off this thread.
    fn read_usage(&mut self, s: &Session, ws: Option<&str>) {
        let Some(transcript) = s.transcript.clone() else {
            return;
        };
        let repo = self.resolver.worktree(&s.cwd).map(|w| w.common_dir);
        self.app.agents.usage.read(crate::usage::Read {
            agent: s.agent,
            id: s.id.clone(),
            key: s.key.clone(),
            transcript,
            repo,
            ws: ws.map(str::to_string),
        });
    }

    /// Events the shim spooled while braidd wasn't running. Their edits
    /// are in the ledger already; only the sessions need them.
    fn replay_spool(&mut self) {
        for spooled in braid_agents::spool::take(&self.app.agents.home) {
            let Some(event) = spooled.event() else {
                continue;
            };
            if let Some(log) = lock(&self.app.agents.log).as_ref() {
                let _ = log.append(&event, spooled.at);
            }
            self.handle(Job::Hook {
                event: Box::new(event),
                terminal: spooled.terminal,
                at: spooled.at,
                edits_done: true,
            });
        }
    }

    fn handle(&mut self, job: Job) {
        match job {
            Job::Hook {
                event,
                terminal,
                at,
                edits_done,
            } => self.hook(*event, terminal, at, edits_done),
            Job::Reached(done) => {
                let _ = done.send(());
            }
            Job::Seen(id) => {
                let mut fleet = lock(&self.app.agents.fleet);
                let ws = fleet
                    .by_id(&id)
                    .and_then(|s| fleet.placed.get(&s.id))
                    .and_then(|p| p.ws.clone());
                if let Some(s) = fleet.sessions.values_mut().find(|s| s.id == id)
                    && !s.seen
                {
                    s.seen = true;
                    self.save(s);
                    if let Some(ws) = ws {
                        self.dirty.insert(ws);
                    }
                }
            }
            Job::Tick => {
                let now = now_ms();
                let mut fleet = lock(&self.app.agents.fleet);
                let mut ended = Vec::new();
                for s in fleet.sessions.values_mut() {
                    if s.tick(now) {
                        ended.push(s.id.clone());
                        self.save(s);
                    }
                }
                // Forget sessions long gone from view.
                let stale: Vec<(Agent, String)> = fleet
                    .sessions
                    .iter()
                    .filter(|(_, s)| {
                        s.state == State::Ended && now - s.state_since > SILENT_MS * 48
                    })
                    .map(|(k, _)| k.clone())
                    .collect();
                for k in stale {
                    if let Some(s) = fleet.sessions.remove(&k) {
                        fleet.placed.remove(&s.id);
                        fleet.usage.remove(&s.id);
                    }
                }
                for id in ended {
                    if let Some(ws) = fleet.placed.get(&id).and_then(|p| p.ws.clone()) {
                        self.dirty.insert(ws);
                    }
                }
                // Files an agent created show up on the map a moment after
                // its hook: place live sessions again so markers find them.
                let live: Vec<Session> = fleet
                    .sessions
                    .values()
                    .filter(|s| s.state != State::Ended)
                    .cloned()
                    .collect();
                drop(fleet);
                for s in live {
                    let p = self.place(&s, false);
                    let mut fleet = lock(&self.app.agents.fleet);
                    if fleet.placed.get(&s.id) != Some(&p) {
                        if let Some(ws) = &p.ws {
                            self.dirty.insert(ws.clone());
                        }
                        fleet.placed.insert(s.id.clone(), p);
                    }
                }
                // The same goes for the lens; and edits grow old.
                self.app.agents.edits.prune(now);
                self.written.extend(self.app.agents.edits.workspaces());
                if let Some(log) = lock(&self.app.agents.log).as_ref() {
                    let _ = log.prune(now);
                }
            }
        }
    }

    fn save(&self, s: &Session) {
        if let Some(log) = lock(&self.app.agents.log).as_ref() {
            let _ = log.save_session(s);
        }
    }

    fn hook(&mut self, event: HookEvent, terminal: Terminal, at: i64, edits_done: bool) {
        let key = (event.agent, event.session_id.clone());
        // A copy, not a removal: the session stays in the fleet (for /seen,
        // /focus and the stream) while this works on it.
        let mut session = lock(&self.app.agents.fleet)
            .sessions
            .get(&key)
            .cloned()
            .unwrap_or_else(|| Session::new(&event, at));
        let before_place = lock(&self.app.agents.fleet)
            .placed
            .get(&session.id)
            .cloned();
        session.apply(&event, at);
        if !terminal.is_empty() {
            session.terminal = terminal;
        }
        if session.model.is_none()
            && event.agent == Agent::ClaudeCode
            && matches!(
                event.kind,
                EventKind::ToolEnd | EventKind::TurnEnd | EventKind::ToolStart
            )
            && let Some(t) = &session.transcript
        {
            session.model = braid_agents::model_from_transcript(t);
        }
        let mut recorded = Vec::new();
        if !edits_done && !event.edits.is_empty() {
            let ledger = lock(&self.app.agents.ledger);
            if let Some(l) = ledger.as_ref() {
                match record(
                    l,
                    &mut self.resolver,
                    &event,
                    session.model.as_deref(),
                    Some(&session.id),
                ) {
                    Ok(r) => recorded = r,
                    Err(e) => tracing::warn!("can't record an edit: {e}"),
                }
            }
        }
        let refresh_branch = matches!(event.kind, EventKind::SessionStart | EventKind::TurnEnd);
        let place = self.place(&session, refresh_branch);

        // Edits in a workspace repo's own checkout change its authorship now.
        for r in &recorded {
            if let (Some(ws), Some(repo), Some(root)) = (&place.ws, place.repo, &place.root)
                && r.worktree.root == *root
                && place.worktree.is_none()
            {
                self.app.prov.queue(AuthJob::File {
                    ws: ws.clone(),
                    repo,
                    root: root.clone(),
                    path: r.path.clone(),
                });
            }
        }
        if let Some(ws) = &place.ws {
            self.dirty.insert(ws.clone());
        }
        if let Some(old) = before_place.as_ref().and_then(|p| p.ws.clone())
            && place.ws.as_deref() != Some(old.as_str())
        {
            self.dirty.insert(old);
        }
        for edit in &event.edits {
            let lines = (edit.inserted.len(), edit.removed.len());
            let h = self.wrote((session.agent, &session.id), &edit.path, at, lines);
            if let Some(h) = h {
                h.touched([canonical_file(&edit.path)]);
            }
        }
        // Whether two sessions work at the same time depends on their state.
        if event.edits.is_empty()
            && !matches!(event.kind, EventKind::ToolStart | EventKind::ToolEnd)
            && let Some(h) = place
                .ws
                .as_ref()
                .and_then(|ws| self.app.agents.handle(&self.app, ws))
        {
            h.overlaps_dirty.notify_one();
        }
        self.save(&session);
        self.read_usage(&session, place.ws.as_deref());
        let mut fleet = lock(&self.app.agents.fleet);
        fleet.placed.insert(session.id.clone(), place);
        fleet.sessions.insert(key, session);
    }

    /// Finds the workspace, repo and map node for a session.
    fn place(&mut self, s: &Session, refresh_branch: bool) -> Placement {
        let probe = s.target().cloned().unwrap_or_else(|| s.cwd.clone());
        // The repo of the file it last touched, then the repo it runs in: a
        // file in some other checkout mustn't lose the session its place.
        let mut candidates = Vec::new();
        for path in [&probe, &s.cwd] {
            if let Some(wt) = self.resolver.worktree(path)
                && !candidates
                    .iter()
                    .any(|c: &braid_agents::capture::Worktree| c.root == wt.root)
            {
                candidates.push(wt);
            }
        }
        let mut place = Placement::default();
        for wt in &candidates {
            if let Some((h, r)) = self.app.agents.repo_of(&self.app, &wt.common_dir) {
                let main = r.root.canonicalize().unwrap_or(r.root.clone());
                place.ws = Some(h.id.clone());
                place.repo = Some(r.id);
                place.repo_name = Some(r.name.clone());
                place.root = Some(main.clone());
                if wt.root != main {
                    place.worktree = wt
                        .root
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned());
                }
                let inner = h.lock();
                let rel = |p: &Path| -> Option<String> {
                    let full = canonical_file(p);
                    let rel = full.strip_prefix(&wt.root).ok()?;
                    Some(
                        rel.components()
                            .filter_map(|c| c.as_os_str().to_str())
                            .collect::<Vec<_>>()
                            .join("/"),
                    )
                };
                let file = s.target().and_then(|t| rel(t));
                let node = match &file {
                    Some(f) => inner.node_at(r.id, f),
                    None => r.id,
                };
                place.target = inner
                    .graph()
                    .lineage(node)
                    .iter()
                    .map(NodeId::to_string)
                    .collect();
                place.file = file;
                place.files = s.edited.iter().filter_map(|p| rel(p)).collect();
            }
            if place.ws.is_some() {
                let root = wt.root.clone();
                let stale = refresh_branch || !self.branches.contains_key(&root);
                if stale {
                    let b = Repo::open(&root)
                        .ok()
                        .and_then(|r| r.head().ok())
                        .and_then(|h| h.branch);
                    self.branches.insert(root.clone(), b);
                }
                place.branch = self.branches.get(&root).cloned().flatten();
                break;
            }
        }
        if place.ws.is_none() {
            // Not in any repo of a workspace: maybe in the workspace folder itself.
            let cwd = canonical_file(&s.cwd);
            let handles = self.app.workspaces.blocking_read().clone();
            for h in &handles {
                let inner = h.lock();
                let root = inner
                    .ws
                    .root
                    .canonicalize()
                    .unwrap_or(inner.ws.root.clone());
                if cwd.starts_with(&root) {
                    place.ws = Some(h.id.clone());
                    place.target = inner
                        .graph()
                        .root()
                        .map(|r| vec![r.to_string()])
                        .unwrap_or_default();
                    break;
                }
            }
        }
        place
    }
}

/// Brings a session's terminal forward. Never types into it.
pub fn focus(t: &Terminal) -> (bool, String) {
    use std::process::Command;
    let mut did = Vec::new();
    if let Some(pane) = t.tmux_pane.as_deref().filter(|p| valid_pane(p)) {
        let mut base = Command::new("tmux");
        if let Some(sock) = t.tmux_socket.as_deref().filter(|s| s.starts_with('/')) {
            base.args(["-S", sock]);
        }
        let mut window = Command::new("tmux");
        if let Some(sock) = t.tmux_socket.as_deref().filter(|s| s.starts_with('/')) {
            window.args(["-S", sock]);
        }
        let ok = window
            .args(["select-window", "-t", pane])
            .status()
            .is_ok_and(|s| s.success())
            && base
                .args(["select-pane", "-t", pane])
                .status()
                .is_ok_and(|s| s.success());
        if ok {
            did.push("tmux");
        }
    }
    let bundle = t
        .bundle_id
        .clone()
        .or_else(|| {
            t.term_program
                .as_deref()
                .and_then(bundle_for)
                .map(str::to_string)
        })
        .filter(|b| valid_bundle(b));
    if cfg!(target_os = "macos")
        && let Some(b) = bundle
        && Command::new("open")
            .args(["-b", &b])
            .status()
            .is_ok_and(|s| s.success())
    {
        did.push("app");
    }
    if did.is_empty() {
        (false, "Braid can't bring this terminal forward.".into())
    } else {
        (true, "Brought its terminal forward.".into())
    }
}

fn valid_pane(p: &str) -> bool {
    p.strip_prefix('%')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

pub fn valid_bundle(b: &str) -> bool {
    !b.is_empty()
        && b.len() <= 120
        && b.contains('.')
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

/// macOS bundle IDs for terminals that set `TERM_PROGRAM`.
fn bundle_for(term_program: &str) -> Option<&'static str> {
    Some(match term_program {
        "Apple_Terminal" => "com.apple.Terminal",
        "iTerm.app" => "com.googlecode.iterm2",
        "ghostty" => "com.mitchellh.ghostty",
        "WezTerm" => "com.github.wez.wezterm",
        "vscode" => "com.microsoft.VSCode",
        "WarpTerminal" => "dev.warp.Warp-Stable",
        "kitty" => "net.kovidgoyal.kitty",
        _ => return None,
    })
}

/// Terminal hints from a hook request's headers (set by `braid hook`).
pub fn terminal_from(headers: &axum::http::HeaderMap) -> Terminal {
    let get = |k: &str| {
        headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty() && v.len() <= 512)
            .map(str::to_string)
    };
    Terminal {
        bundle_id: get("x-braid-bundle-id").filter(|b| valid_bundle(b)),
        term_program: get("x-braid-term-program")
            .filter(|t| t.len() <= 40 && t.bytes().all(|c| c.is_ascii_graphic())),
        tmux_socket: get("x-braid-tmux")
            .and_then(|v| v.split(',').next().map(str::to_string))
            .filter(|s| s.starts_with('/')),
        tmux_pane: get("x-braid-tmux-pane").filter(|p| valid_pane(p)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_terminal_hints_are_kept() {
        let mut h = axum::http::HeaderMap::new();
        h.insert(
            "x-braid-bundle-id",
            "com.googlecode.iterm2".parse().unwrap(),
        );
        h.insert(
            "x-braid-tmux",
            "/private/tmp/tmux-501/default,123,0".parse().unwrap(),
        );
        h.insert("x-braid-tmux-pane", "%12".parse().unwrap());
        h.insert("x-braid-term-program", "iTerm.app".parse().unwrap());
        let t = terminal_from(&h);
        assert_eq!(t.bundle_id.as_deref(), Some("com.googlecode.iterm2"));
        assert_eq!(
            t.tmux_socket.as_deref(),
            Some("/private/tmp/tmux-501/default")
        );
        assert_eq!(t.tmux_pane.as_deref(), Some("%12"));
        let mut bad = axum::http::HeaderMap::new();
        bad.insert("x-braid-bundle-id", "com.x; rm -rf /".parse().unwrap());
        bad.insert("x-braid-tmux-pane", "12; ls".parse().unwrap());
        assert!(terminal_from(&bad).is_empty());
        assert_eq!(bundle_for("Apple_Terminal"), Some("com.apple.Terminal"));
    }
}
