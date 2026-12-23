//! Overlap warnings (ADR-014): which checkouts of a repo, and which
//! sessions in one folder, are changing the same code. Runs beside the
//! worktree list, looks only at what changed since the last look, and
//! keeps its distance when a look is slow.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_agents::events::SAME_FOLDER;
use braid_agents::{State as Doing, WaitReason};
use braid_git::Repo;
use braid_git::overlap::{Footprint, Side, Span, Touched, shared, trial_merge};
use braid_graph::{NodeId, RepoInfo};
use braid_stream::{WireOverlap, WireOverlapFile, WireSide};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::broadcast;

use crate::agents::now_ms;
use crate::state::{AppState, WsHandle, lock};

/// Changes come in bursts: wait this long for the rest of one.
const SETTLE: Duration = Duration::from_millis(300);
/// The least time between the starts of two looks...
const GAP: Duration = Duration::from_secs(2);
/// ...and at least this many times what the last one took.
const EASE: u32 = 5;
/// Look at everything again now and then, in case a change was missed.
const FALLBACK: Duration = Duration::from_secs(5 * 60);
/// ...and sooner when git failed somewhere, twice as long each time.
const RETRY: Duration = Duration::from_secs(5);
/// Two sessions share a file when both wrote it this recently.
const TOGETHER_MS: i64 = 60 * 60 * 1000;
/// Checkouts of one repo that are compared.
const MAX_CHECKOUTS: usize = 32;
const MAX_FILES: usize = 50;
const MAX_SPANS: usize = 20;

/// From quiet to certain. Only the first is not worth a warning.
const LEVELS: [&str; 4] = ["file", "folder", "lines", "conflict"];

fn rank(level: &str) -> usize {
    LEVELS.iter().position(|l| *l == level).unwrap_or(0)
}

/// Whether to warn about it, rather than just list it.
fn loud(o: &WireOverlap) -> bool {
    o.level != "file" && !o.dismissed
}

pub struct Overlaps {
    lists: Mutex<HashMap<String, Vec<WireOverlap>>>,
    /// Held from reading a list to putting its successor in place: a look
    /// and a dismissal can come at the same time.
    publishing: Mutex<()>,
    /// The ID of a workspace whose overlaps changed.
    pub changed: broadcast::Sender<String>,
}

impl Default for Overlaps {
    fn default() -> Overlaps {
        Overlaps {
            lists: Mutex::default(),
            publishing: Mutex::default(),
            changed: broadcast::channel(64).0,
        }
    }
}

impl Overlaps {
    pub fn list(&self, ws: &str) -> Vec<WireOverlap> {
        lock(&self.lists).get(ws).cloned().unwrap_or_default()
    }
}

/// Paths that changed since the last look.
#[derive(Default)]
pub struct Touches {
    paths: HashSet<PathBuf>,
    /// Too many to list, or a first look.
    all: bool,
}

impl Touches {
    const MAX: usize = 4096;

    pub fn add(&mut self, path: PathBuf) {
        if self.paths.len() >= Self::MAX {
            self.all = true;
            self.paths.clear();
        }
        if !self.all {
            self.paths.insert(path);
        }
    }

    fn within(&self, root: &Path) -> bool {
        self.all || self.paths.iter().any(|p| p.starts_with(root))
    }
}

/// Keeps one workspace's overlaps fresh.
pub fn start(app: Arc<AppState>, handle: Arc<WsHandle>) {
    tokio::spawn(async move {
        let mut look = Look::default();
        let mut failed = 0;
        lock(&handle.touches).all = true;
        loop {
            if handle.is_closed() {
                lock(&app.overlaps.lists).remove(&handle.id);
                return;
            }
            let started = Instant::now();
            let (a, h) = (app.clone(), handle.clone());
            let well;
            (look, well) = match tokio::task::spawn_blocking(move || {
                let well = look.refresh(&a, &h);
                (look, well)
            })
            .await
            {
                Ok(done) => done,
                Err(e) => {
                    tracing::warn!("a look for overlaps panicked: {e}");
                    (Look::default(), false)
                }
            };
            let again = if well {
                failed = 0;
                FALLBACK
            } else {
                // Whatever went wrong, look at all of it next time.
                lock(&handle.touches).all = true;
                failed = (failed + 1).min(8);
                FALLBACK.min(RETRY * (1 << (failed - 1)))
            };
            let took = started.elapsed();
            tokio::select! {
                _ = handle.overlaps_dirty.notified() => {}
                _ = tokio::time::sleep(again) => lock(&handle.touches).all = true,
            }
            let rest = GAP.max(took * EASE).saturating_sub(started.elapsed());
            tokio::time::sleep(SETTLE.max(rest)).await;
        }
    });
}

struct Checkout {
    repo: Repo,
    head: String,
    /// The look its content last changed at.
    seen: u64,
    prints: HashMap<String, Arc<Footprint>>,
}

impl Checkout {
    fn side<'a>(&'a self, print: &'a Footprint) -> Side<'a> {
        Side {
            repo: &self.repo,
            head: &self.head,
            print,
        }
    }
}

#[derive(Clone)]
struct Hit {
    path: String,
    level: &'static str,
    a: Vec<Span>,
    b: Vec<Span>,
}

struct Pair {
    seen: (u64, u64),
    hits: Vec<Hit>,
}

/// What earlier looks found, so the next one only checks what changed.
#[derive(Default)]
struct Look {
    count: u64,
    checkouts: HashMap<PathBuf, Checkout>,
    /// Two commits → where they parted.
    bases: HashMap<(String, String), Option<String>>,
    pairs: HashMap<(PathBuf, PathBuf), Pair>,
}

/// A checkout as this look sees it.
struct Place {
    path: PathBuf,
    name: String,
    branch: Option<String>,
    main: bool,
    /// In the middle of a merge or rebase: its files aren't anyone's work
    /// yet. Or git failed in it. What was known of it stands.
    busy: bool,
}

impl Look {
    /// Looks at everything that changed. Returns false when git failed
    /// somewhere: what was known there stands until a look goes well.
    fn refresh(&mut self, app: &AppState, handle: &WsHandle) -> bool {
        self.count += 1;
        let touches = std::mem::take(&mut *lock(&handle.touches));
        let repos: Vec<RepoInfo> = handle
            .lock()
            .ws
            .repos()
            .into_iter()
            .filter(|r| r.error.is_none())
            .collect();
        let mut found = Vec::new();
        let mut live = HashSet::new();
        let mut well = true;
        for repo in &repos {
            match self.repo(app, handle, repo, &touches, &mut live, &mut found) {
                Ok(all) => well &= all,
                Err(e) => {
                    tracing::debug!(repo = %repo.name, "can't look for overlaps: {e}");
                    well = false;
                    let id = repo.id.to_string();
                    let known = app.overlaps.list(&handle.id).into_iter();
                    found.extend(known.filter(|o| o.repo == id && o.level != "folder"));
                }
            }
            together(app, handle, repo, &mut found);
        }
        if well {
            self.checkouts.retain(|p, _| live.contains(p));
            self.pairs
                .retain(|(a, b), _| live.contains(a) && live.contains(b));
        }
        if self.bases.len() > 4096 {
            self.bases.clear();
        }
        publish(app, handle, found);
        well
    }

    /// Compares every two checkouts of a repo. Fails only when it can't say
    /// which there are; false when git failed in one of them.
    fn repo(
        &mut self,
        app: &AppState,
        handle: &WsHandle,
        info: &RepoInfo,
        touches: &Touches,
        live: &mut HashSet<PathBuf>,
        found: &mut Vec<WireOverlap>,
    ) -> braid_git::Result<bool> {
        let id = info.id.to_string();
        let parked: HashMap<PathBuf, bool> = app
            .worktrees
            .list(&handle.id)
            .into_iter()
            .filter(|w| w.repo == id && !w.missing)
            .map(|w| (canonical(Path::new(&w.path)), w.parked))
            .collect();
        if parked.values().all(|p| *p) {
            return Ok(true);
        }
        let mut well = true;
        let main_repo = Repo::open(&info.root)?;
        let mut places = Vec::new();
        for (i, e) in main_repo.worktrees()?.into_iter().enumerate() {
            let path = canonical(&e.path);
            let main = i == 0;
            let Some(head) = e.head.filter(|_| !e.bare && !e.prunable) else {
                continue;
            };
            // `parked` has every worktree Braid lists: a new one is
            // compared once it's there.
            if !main && parked.get(&path) != Some(&false) {
                continue;
            }
            if places.len() >= MAX_CHECKOUTS {
                tracing::debug!(repo = %info.name, "more than {MAX_CHECKOUTS} worktrees: some aren't compared");
                break;
            }
            let name = if main {
                info.name.clone()
            } else {
                folder(&path)
            };
            let busy = match self.meet(&path, head, touches) {
                Ok(busy) => busy,
                Err(e) => {
                    tracing::debug!(checkout = %path.display(), "can't read it: {e}");
                    well = false;
                    if !self.checkouts.contains_key(&path) {
                        continue;
                    }
                    true
                }
            };
            live.insert(path.clone());
            places.push(Place {
                path,
                name,
                branch: e.branch,
                main,
                busy,
            });
        }
        let bases = self.own_bases(&mut places, &mut well);
        for (i, a) in places.iter().enumerate() {
            for b in &places[i + 1..] {
                let key = (a.path.clone(), b.path.clone());
                let seen = (self.seen(&a.path), self.seen(&b.path));
                let known = self.pairs.get(&key).is_some_and(|p| p.seen == seen);
                if !known && !a.busy && !b.busy {
                    match self.judge(a, b, &bases) {
                        Ok(hits) => {
                            self.pairs.insert(key.clone(), Pair { seen, hits });
                        }
                        Err(e) => {
                            tracing::debug!(a = %a.name, b = %b.name, "can't compare: {e}");
                            well = false;
                        }
                    }
                }
                if let Some(p) = self.pairs.get(&key).filter(|p| !p.hits.is_empty()) {
                    found.push(wire(app, handle, info, a, b, &p.hits));
                }
            }
        }
        Ok(well)
    }

    /// Takes note of a checkout as it is now; says whether it's busy.
    fn meet(&mut self, path: &Path, head: String, touches: &Touches) -> braid_git::Result<bool> {
        let count = self.count;
        let known = self.checkouts.get_mut(path);
        let c = match known {
            Some(c) => c,
            None => self
                .checkouts
                .entry(path.to_path_buf())
                .or_insert(Checkout {
                    repo: Repo::open(path)?,
                    head: String::new(),
                    seen: 0,
                    prints: HashMap::new(),
                }),
        };
        if c.head != head || touches.within(path) {
            c.head = head;
            c.seen = count;
            c.prints.clear();
        }
        let dir = c.repo.git_dir()?;
        Ok([
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ]
        .iter()
        .any(|f| dir.join(f).exists()))
    }

    fn seen(&self, path: &Path) -> u64 {
        self.checkouts.get(path).map_or(0, |c| c.seen)
    }

    fn head(&self, path: &Path) -> String {
        self.checkouts
            .get(path)
            .map(|c| c.head.clone())
            .unwrap_or_default()
    }

    /// Where each worktree parted from the main checkout, with what it did
    /// since read ahead, a few at a time.
    fn own_bases(&mut self, places: &mut [Place], well: &mut bool) -> HashMap<PathBuf, String> {
        let mut out = HashMap::new();
        let Some(main) = places.iter().find(|p| p.main).map(|p| p.path.clone()) else {
            return out;
        };
        for p in places.iter_mut().filter(|p| !p.main) {
            match self.base(&main, &p.path) {
                Ok(Some(base)) => {
                    out.insert(p.path.clone(), base);
                }
                Ok(None) => {}
                Err(e) => {
                    tracing::debug!(checkout = %p.name, "can't tell where it parted: {e}");
                    *well = false;
                    p.busy = true;
                }
            }
        }
        let todo: Vec<(PathBuf, String, Repo)> = places
            .iter()
            .filter(|p| !p.main && !p.busy)
            .filter_map(|p| {
                let (base, c) = (out.get(&p.path)?, self.checkouts.get(&p.path)?);
                (!c.prints.contains_key(base))
                    .then(|| (p.path.clone(), base.clone(), c.repo.clone()))
            })
            .collect();
        for some in todo.chunks(4) {
            let read = std::thread::scope(|s| {
                let jobs: Vec<_> = some
                    .iter()
                    .map(|(_, base, repo)| s.spawn(move || repo.footprint(base)))
                    .collect();
                jobs.into_iter().map(|j| j.join()).collect::<Vec<_>>()
            });
            for ((path, base, _), print) in some.iter().zip(read) {
                if let (Ok(Ok(print)), Some(c)) = (print, self.checkouts.get_mut(path)) {
                    c.prints.insert(base.clone(), Arc::new(print));
                }
            }
        }
        out
    }

    fn base(&mut self, a: &Path, b: &Path) -> braid_git::Result<Option<String>> {
        let key = (self.head(a), self.head(b));
        if key.0 == key.1 {
            return Ok(Some(key.0));
        }
        if let Some(hit) = self.bases.get(&key) {
            return Ok(hit.clone());
        }
        let Some(c) = self.checkouts.get(a) else {
            return Ok(None);
        };
        let base = c.repo.merge_base(&key.0, &key.1)?;
        self.bases.insert(key, base.clone());
        Ok(base)
    }

    fn print(&mut self, path: &Path, base: &str) -> braid_git::Result<Arc<Footprint>> {
        let Some(c) = self.checkouts.get_mut(path) else {
            return Ok(Arc::default());
        };
        if let Some(p) = c.prints.get(base) {
            return Ok(p.clone());
        }
        let print = Arc::new(c.repo.footprint(base)?);
        c.prints.insert(base.to_string(), print.clone());
        Ok(print)
    }

    /// The files both `a` and `b` are changing.
    fn judge(
        &mut self,
        a: &Place,
        b: &Place,
        bases: &HashMap<PathBuf, String>,
    ) -> braid_git::Result<Vec<Hit>> {
        // What a worktree did since it parted from the main checkout is its
        // own work. Anything else two worktrees differ by came from there,
        // and is the main checkout's to be warned about.
        let mut own = Vec::new();
        for p in [a, b].into_iter().filter(|p| !p.main) {
            let Some(base) = bases.get(&p.path) else {
                return Ok(Vec::new());
            };
            own.push(self.print(&p.path, base)?);
        }
        let mine = |path: &str| own.iter().all(|p| p.files.contains_key(path));
        if !own.iter().any(|p| p.files.keys().any(|f| mine(f))) {
            return Ok(Vec::new());
        }
        let Some(base) = self.base(&a.path, &b.path)? else {
            return Ok(Vec::new());
        };
        let (pa, pb) = (self.print(&a.path, &base)?, self.print(&b.path, &base)?);
        let mut both = shared(&pa, &pb);
        both.retain(|s| mine(&s.path));
        let conflicts = if both.iter().any(|s| s.touching) {
            let (Some(ca), Some(cb)) = (self.checkouts.get(&a.path), self.checkouts.get(&b.path))
            else {
                return Ok(Vec::new());
            };
            trial_merge(&ca.side(&pa), &cb.side(&pb), &both)?
        } else {
            Some(Vec::new())
        };
        let mut hits: Vec<Hit> = both
            .into_iter()
            .map(|s| {
                let level = match &conflicts {
                    Some(c) if c.contains(&s.path) => "conflict",
                    None if s.touching => "lines",
                    // They touch and git can merge them: the same change.
                    _ => "file",
                };
                Hit {
                    level,
                    path: s.path,
                    a: s.a,
                    b: s.b,
                }
            })
            .collect();
        // A file git followed to a new name.
        for path in conflicts.into_iter().flatten() {
            if !hits.iter().any(|h| h.path == path)
                && own.iter().any(|p| p.files.contains_key(&path))
            {
                hits.push(Hit {
                    path,
                    level: "conflict",
                    a: Vec::new(),
                    b: Vec::new(),
                });
            }
        }
        // Whole files both only deleted are done, not shared.
        hits.retain(|h| {
            let gone =
                |p: &Footprint| matches!(p.files.get(&h.path), Some(Touched::Whole { gone: true }));
            h.level != "file" || !(gone(&pa) && gone(&pb))
        });
        Ok(hits)
    }
}

/// Sessions in the middle of a turn that write the same file of the same
/// checkout: git can't tell their work apart, and one can undo the other's.
fn together(app: &AppState, handle: &WsHandle, info: &RepoInfo, found: &mut Vec<WireOverlap>) {
    let files = app.agents.edits.by_file(&handle.id, now_ms() - TOGETHER_MS);
    let mut pairs: BTreeMap<(PathBuf, String, String), BTreeSet<String>> = BTreeMap::new();
    {
        let fleet = lock(&app.agents.fleet);
        let busy = |id: &str| {
            fleet.by_id(id).is_some_and(|s| {
                s.state == Doing::Working
                    || (s.state == Doing::Waiting
                        && s.waiting
                            .as_ref()
                            .is_some_and(|w| w.reason == WaitReason::Permission))
            })
        };
        for ((repo, checkout, path), sessions) in files {
            if repo != info.id {
                continue;
            }
            let mut ids: Vec<String> = sessions.into_keys().filter(|s| busy(s)).collect();
            ids.sort_unstable();
            for (i, a) in ids.iter().enumerate() {
                for b in &ids[i + 1..] {
                    pairs
                        .entry((checkout.clone(), a.clone(), b.clone()))
                        .or_default()
                        .insert(path.clone());
                }
            }
        }
    }
    let main = canonical(&info.root);
    for ((checkout, a, b), paths) in pairs {
        let branch = {
            let fleet = lock(&app.agents.fleet);
            fleet.placed.get(&a).and_then(|p| p.branch.clone())
        };
        let side = |session: &str| WireSide {
            checkout: checkout.display().to_string(),
            name: if checkout == main {
                info.name.clone()
            } else {
                folder(&checkout)
            },
            branch: branch.clone(),
            main: checkout == main,
            sessions: vec![session.to_string()],
        };
        found.push(WireOverlap {
            id: name(SAME_FOLDER, &info.id, &a, &b),
            repo: info.id.to_string(),
            repo_name: info.name.clone(),
            level: "folder".into(),
            a: side(&a),
            b: side(&b),
            count: u32::try_from(paths.len()).unwrap_or(u32::MAX),
            files: paths
                .into_iter()
                .take(MAX_FILES)
                .map(|path| WireOverlapFile {
                    target: target(handle, info.id, &path),
                    path,
                    level: "folder".into(),
                    a: Vec::new(),
                    b: Vec::new(),
                })
                .collect(),
            since: 0,
            dismissed: false,
        });
    }
}

fn wire(
    app: &AppState,
    handle: &WsHandle,
    info: &RepoInfo,
    a: &Place,
    b: &Place,
    hits: &[Hit],
) -> WireOverlap {
    let mut hits = hits.to_vec();
    hits.sort_by(|x, y| {
        rank(y.level)
            .cmp(&rank(x.level))
            .then_with(|| x.path.cmp(&y.path))
    });
    let level = hits.first().map_or("file", |h| h.level);
    let paths: HashSet<&str> = hits.iter().map(|h| h.path.as_str()).collect();
    let side = |p: &Place| WireSide {
        checkout: p.path.display().to_string(),
        name: p.name.clone(),
        branch: p.branch.clone(),
        main: p.main,
        sessions: here(app, &p.path, &paths),
    };
    WireOverlap {
        id: name(
            "ovl_",
            &info.id,
            &a.path.display().to_string(),
            &b.path.display().to_string(),
        ),
        repo: info.id.to_string(),
        repo_name: info.name.clone(),
        level: level.into(),
        a: side(a),
        b: side(b),
        count: u32::try_from(hits.len()).unwrap_or(u32::MAX),
        files: hits
            .iter()
            .take(MAX_FILES)
            .map(|h| WireOverlapFile {
                target: target(handle, info.id, &h.path),
                path: h.path.clone(),
                level: h.level.into(),
                a: spans(&h.a),
                b: spans(&h.b),
            })
            .collect(),
        since: 0,
        dismissed: false,
    }
}

/// Sessions that wrote one of the files in this checkout and haven't ended.
fn here(app: &AppState, checkout: &Path, paths: &HashSet<&str>) -> Vec<String> {
    let mut ids = app
        .agents
        .edits
        .writers(checkout, |path| paths.contains(path));
    let fleet = lock(&app.agents.fleet);
    ids.retain(|id| fleet.by_id(id).is_some_and(|s| s.state != Doing::Ended));
    ids
}

/// First and last line; a place between two lines is the line before it.
fn spans(list: &[Span]) -> Vec<[u32; 2]> {
    list.iter()
        .take(MAX_SPANS)
        .map(|&(start, len)| {
            let start = start.max(1);
            [start, start + len.saturating_sub(1)]
        })
        .collect()
}

/// Node IDs from the workspace down to the file, or the deepest folder of
/// it that is on the map.
fn target(handle: &WsHandle, repo: NodeId, path: &str) -> Vec<String> {
    let inner = handle.lock();
    inner
        .graph()
        .lineage(inner.node_at(repo, path))
        .iter()
        .map(NodeId::to_string)
        .collect()
}

/// The same two always get the same ID, so a dismissal holds.
fn name(kind: &str, repo: &NodeId, a: &str, b: &str) -> String {
    format!(
        "{kind}{}",
        braid_git::diff::fnv(&format!("{repo}\n{a}\n{b}"))
    )
}

fn folder(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn canonical(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// What a dismissal covers: each file, no worse than it was.
fn covered(o: &WireOverlap) -> BTreeMap<String, String> {
    o.files
        .iter()
        .map(|f| (f.path.clone(), f.level.clone()))
        .collect()
}

fn still_covered(o: &WireOverlap, was: &BTreeMap<String, String>) -> bool {
    o.files
        .iter()
        .all(|f| f.level == "file" || was.get(&f.path).is_some_and(|l| rank(&f.level) <= rank(l)))
}

/// Puts a look's findings in place.
fn publish(app: &AppState, handle: &WsHandle, found: Vec<WireOverlap>) {
    let _one = lock(&app.overlaps.publishing);
    settle(app, handle, found);
}

/// Fills in what outlives a look (since when, dismissed) and tells clients
/// if anything changed. The caller holds `publishing`.
fn settle(app: &AppState, handle: &WsHandle, mut found: Vec<WireOverlap>) {
    let now = now_ms();
    let before = app.overlaps.list(&handle.id);
    let resting: HashSet<String> = {
        let fleet = lock(&app.agents.fleet);
        let alive = |id: &String| fleet.by_id(id).is_some_and(|s| s.state != Doing::Ended);
        before
            .iter()
            .filter(|o| o.id.starts_with(SAME_FOLDER))
            .filter(|o| o.a.sessions.iter().chain(&o.b.sessions).all(alive))
            .map(|o| o.id.clone())
            .collect()
    };
    {
        let store = lock(&app.agents.store);
        let dismissed = store
            .as_ref()
            .and_then(|s| s.dismissed().ok())
            .unwrap_or_default();
        for o in &mut found {
            o.since = before
                .iter()
                .find(|b| b.id == o.id && rank(&b.level) >= rank(&o.level))
                .map_or(now, |b| b.since);
            o.dismissed = dismissed
                .get(&o.id)
                .is_some_and(|was| still_covered(o, was));
        }
        // Over is over: if the same two meet again, that's news. Two
        // sessions in one folder are only between turns, though.
        if let Some(s) = store.as_ref() {
            for gone in before.iter().filter(|b| {
                dismissed.contains_key(&b.id)
                    && !resting.contains(&b.id)
                    && !found.iter().any(|o| o.id == b.id)
            }) {
                let _ = s.undismiss(&gone.id);
            }
        }
    }
    found.sort_by(|x, y| {
        rank(&y.level)
            .cmp(&rank(&x.level))
            .then_with(|| y.since.cmp(&x.since))
            .then_with(|| x.id.cmp(&y.id))
    });
    if found == before {
        return;
    }
    let mut counts: HashMap<String, u32> = HashMap::new();
    for o in found.iter().filter(|o| loud(o)) {
        for s in o.a.sessions.iter().chain(&o.b.sessions) {
            *counts.entry(s.clone()).or_default() += 1;
        }
    }
    // The counts first: whoever sees the list sees them too.
    let changed = {
        let mut fleet = lock(&app.agents.fleet);
        fleet.overlaps.insert(handle.id.clone(), counts.clone()) != Some(counts)
    };
    lock(&app.overlaps.lists).insert(handle.id.clone(), found);
    let _ = app.overlaps.changed.send(handle.id.clone());
    if changed {
        let _ = app.agents.changed.send(handle.id.clone());
    }
}

#[derive(Deserialize)]
pub struct Of {
    ws: String,
}

pub async fn list(State(app): State<Arc<AppState>>, Query(q): Query<Of>) -> Response {
    if app.find(&q.ws).await.is_none() {
        return refuse(StatusCode::NOT_FOUND, "No such workspace.");
    }
    Json(app.overlaps.list(&q.ws)).into_response()
}

#[derive(Deserialize)]
pub struct Dismiss {
    ws: String,
    id: String,
    /// Take the dismissal back.
    #[serde(default)]
    undo: bool,
}

/// Quiets one overlap until it gets worse.
pub async fn dismiss(State(app): State<Arc<AppState>>, Json(d): Json<Dismiss>) -> Response {
    let Some(handle) = app.find(&d.ws).await else {
        return refuse(StatusCode::NOT_FOUND, "No such workspace.");
    };
    let done = tokio::task::spawn_blocking(move || put_aside(&app, &handle, &d.id, d.undo)).await;
    match done {
        Ok(true) => Json(json!({})).into_response(),
        Ok(false) => refuse(StatusCode::NOT_FOUND, "That overlap is over."),
        Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR, "Braid couldn't do that."),
    }
}

/// Dismisses an overlap, or takes that back. False when it's over.
fn put_aside(app: &AppState, handle: &WsHandle, id: &str, undo: bool) -> bool {
    let _one = lock(&app.overlaps.publishing);
    let list = app.overlaps.list(&handle.id);
    let Some(o) = list.iter().find(|o| o.id == id) else {
        return false;
    };
    let kept = match lock(&app.agents.store).as_ref() {
        Some(s) if undo => s.undismiss(id),
        Some(s) => s.dismiss(id, &covered(o), now_ms()),
        None => Ok(()),
    };
    if let Err(e) = kept {
        tracing::warn!("can't keep a dismissal: {e}");
    }
    settle(app, handle, list);
    true
}

fn refuse(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlap(files: &[(&str, &str)]) -> WireOverlap {
        WireOverlap {
            files: files
                .iter()
                .map(|(path, level)| WireOverlapFile {
                    path: (*path).into(),
                    level: (*level).into(),
                    ..WireOverlapFile::default()
                })
                .collect(),
            ..WireOverlap::default()
        }
    }

    #[test]
    fn a_dismissal_holds_until_it_gets_worse() {
        let was = covered(&overlap(&[("a.ts", "lines"), ("b.ts", "file")]));
        assert!(still_covered(&overlap(&[("a.ts", "lines")]), &was));
        assert!(still_covered(&overlap(&[("a.ts", "file")]), &was));
        // A file they share quietly isn't worse.
        assert!(still_covered(&overlap(&[("c.ts", "file")]), &was));
        assert!(!still_covered(&overlap(&[("a.ts", "conflict")]), &was));
        assert!(!still_covered(&overlap(&[("b.ts", "conflict")]), &was));
        assert!(!still_covered(&overlap(&[("c.ts", "lines")]), &was));
    }

    /// A look and a dismissal at the same moment: whichever comes last
    /// starts from what the other left.
    #[test]
    fn dismissing_never_puts_back_an_older_list() {
        let tmp = tempfile::tempdir().unwrap();
        let (home, root) = (tmp.path().join("home"), tmp.path().join("acme"));
        std::fs::create_dir_all(root.join("web")).unwrap();
        let made = std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(root.join("web"))
            .status()
            .unwrap();
        assert!(made.success());
        braid_ws::init_workspace(&root, 4, &home).unwrap();
        let app = AppState::new(home.clone(), "t".into(), 1, false);
        let handle =
            WsHandle::idle(crate::state::WsInner::open(&root.join("braid.toml"), &home).unwrap());
        let one = |id: &str| WireOverlap {
            id: id.into(),
            level: "conflict".into(),
            ..WireOverlap::default()
        };
        // A little later each round, to land in every part of the look.
        for round in 0..300 {
            publish(&app, &handle, vec![one("ovl_a")]);
            let go = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                s.spawn(|| {
                    go.wait();
                    let started = Instant::now();
                    while started.elapsed() < Duration::from_micros(round) {
                        std::hint::spin_loop();
                    }
                    put_aside(&app, &handle, "ovl_a", false);
                });
                go.wait();
                publish(&app, &handle, vec![one("ovl_a"), one("ovl_b")]);
            });
            let list = app.overlaps.list(&handle.id);
            let ids: Vec<_> = list.iter().map(|o| (o.id.as_str(), o.dismissed)).collect();
            assert!(
                ids.contains(&("ovl_a", true)) && ids.contains(&("ovl_b", false)),
                "round {round}: {ids:?}"
            );
            publish(&app, &handle, Vec::new());
        }
    }

    #[test]
    fn spans_are_first_and_last_lines() {
        assert_eq!(
            spans(&[(40, 19), (7, 0), (0, 0)]),
            [[40, 58], [7, 7], [1, 1]]
        );
    }

    #[test]
    fn touches_stop_listing_when_there_are_too_many() {
        let mut t = Touches::default();
        t.add("/w/web/a.ts".into());
        assert!(t.within(Path::new("/w/web")) && !t.within(Path::new("/w/we")));
        for i in 0..=Touches::MAX {
            t.add(format!("/w/web/{i}").into());
        }
        assert!(t.within(Path::new("/elsewhere")));
    }
}
