//! Reads what sessions used from the agents' own session files (ADR-014),
//! on a thread of its own: a first read of a long file must never hold up
//! hooks, the inbox or the map.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use braid_agents::Agent;
use braid_agents::prices::Prices;
use braid_agents::usage::{Reader, Total};
use braid_stream::WireUsage;

use crate::agents::now_ms;
use crate::state::{AppState, lock};

/// Hooks come in bursts: wait this long for the rest of one.
const BURST: Duration = Duration::from_millis(250);
/// An agent may write a response down after its last hook: look once more.
const LATE: Duration = Duration::from_secs(3);

/// A session whose file may have grown.
#[derive(Clone, Debug)]
pub struct Read {
    pub agent: Agent,
    /// Braid's session ID.
    pub id: String,
    pub key: String,
    pub transcript: PathBuf,
    /// The git folder of the repo it works in.
    pub repo: Option<PathBuf>,
    pub ws: Option<String>,
}

pub struct Usage {
    tx: Sender<Read>,
    rx: Mutex<Option<Receiver<Read>>>,
    home: PathBuf,
}

impl Usage {
    pub fn new(home: &Path) -> Usage {
        let (tx, rx) = mpsc::channel();
        Usage {
            tx,
            rx: Mutex::new(Some(rx)),
            home: home.to_path_buf(),
        }
    }

    pub fn read(&self, job: Read) {
        let _ = self.tx.send(job);
    }

    /// Whether the person lets Braid read session files: yes, unless
    /// `usage = false` is in `~/.braid/settings.toml`.
    pub fn on(&self) -> bool {
        std::fs::read_to_string(self.home.join("settings.toml"))
            .ok()
            .and_then(|t| t.parse::<toml::Table>().ok())
            .and_then(|t| t.get("usage")?.as_bool())
            .unwrap_or(true)
    }

    pub fn start(&self, app: Arc<AppState>) {
        let Some(rx) = lock(&self.rx).take() else {
            return;
        };
        let spawned = std::thread::Builder::new()
            .name("braid-usage".into())
            .spawn(move || run(&app, &rx));
        if let Err(e) = spawned {
            tracing::warn!("can't start the usage thread: {e}");
        }
    }
}

pub fn wire(t: &Total) -> WireUsage {
    WireUsage {
        input: t.tokens.input,
        output: t.tokens.output,
        cache_read: t.tokens.cache_read,
        cache_write: t.tokens.cache_write + t.tokens.cache_write_long,
        requests: t.requests,
        cost: t.cost,
        unpriced: t.unpriced,
    }
}

fn run(app: &AppState, rx: &Receiver<Read>) {
    let (prices, problem) = Prices::load(&app.agents.usage.home);
    if let Some(p) = problem {
        tracing::warn!("your prices aren't used: {p}");
    }
    let mut reader = {
        let store = lock(&app.agents.store);
        let places = store.as_ref().and_then(|s| {
            if let Err(e) = s.price_unpriced(&prices) {
                tracing::warn!("can't price earlier usage: {e}");
            }
            s.places().ok()
        });
        Reader::resume(places.unwrap_or_default())
    };
    let mut again: HashMap<String, (Read, Instant)> = HashMap::new();
    loop {
        let next = again.values().map(|(_, at)| *at).min();
        let first = match next {
            None => match rx.recv() {
                Ok(j) => Some(j),
                Err(_) => return,
            },
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
        };
        let mut due: HashMap<String, Read> = HashMap::new();
        if let Some(j) = first {
            std::thread::sleep(BURST);
            again.insert(j.key.clone(), (j.clone(), Instant::now() + LATE));
            due.insert(j.key.clone(), j);
            while let Ok(j) = rx.try_recv() {
                again.insert(j.key.clone(), (j.clone(), Instant::now() + LATE));
                due.insert(j.key.clone(), j);
            }
        }
        let now = Instant::now();
        again.retain(|key, (j, at)| {
            let late = *at <= now;
            if late {
                due.entry(key.clone()).or_insert_with(|| j.clone());
            }
            !late
        });
        if app.agents.usage.on() {
            for job in due.values() {
                read_one(app, &mut reader, &prices, job);
            }
        }
    }
}

fn read_one(app: &AppState, reader: &mut Reader, prices: &Prices, job: &Read) {
    let found = reader.read(job.agent, &job.transcript, &job.key, prices);
    let places = reader.moved();
    let total = {
        let store = lock(&app.agents.store);
        let Some(store) = store.as_ref() else { return };
        let repo = job.repo.as_ref().map(|r| r.display().to_string());
        let added = if found.is_empty() && places.is_empty() {
            Ok(false)
        } else {
            store.add_usage(
                job.agent,
                &job.key,
                repo.as_deref(),
                &found,
                &places,
                now_ms(),
            )
        };
        match added {
            // A session Braid already knew when it started has a total too.
            Ok(new) if new || !lock(&app.agents.fleet).usage.contains_key(&job.id) => {
                store.usage_of(&job.key).ok().flatten()
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!("can't keep usage: {e}");
                None
            }
        }
    };
    if let Some(t) = total {
        lock(&app.agents.fleet)
            .usage
            .insert(job.id.clone(), wire(&t));
        if let Some(ws) = &job.ws {
            let _ = app.agents.changed.send(ws.clone());
        }
    }
}
