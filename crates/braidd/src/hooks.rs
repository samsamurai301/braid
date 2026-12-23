//! Hook endpoints (03-architecture.md, "Interfaces").
//!
//! - `POST /hooks/claude-code`, `POST /hooks/codex`: an agent's hook
//!   payload, as `braid hook` forwards it. The event is logged and queued,
//!   and the reply is `{}`, always: Braid never approves, denies or
//!   answers anything (CLAUDE.md). Budget: under 20 ms.
//! - `POST /hooks/git`: `braid git-hook` after a commit or a rewrite. This
//!   one seals before it replies, so the note exists when git returns, and
//!   first lets the agents' events before it be dealt with.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use braid_agents::Agent;
use braid_git::Repo;
use braid_prov::carry::{self, GitHook};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::agents::{Job, now_ms, terminal_from};
use crate::prov::AuthJob;
use crate::state::{AppState, lock};

pub async fn agent(
    State(app): State<Arc<AppState>>,
    Path(slug): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let Some(agent) = Agent::from_slug(&slug) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "No such agent." })),
        )
            .into_response();
    };
    let at = now_ms();
    let event = match braid_agents::parse(agent, &body) {
        Ok(e) => e,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": e.to_string() })),
            )
                .into_response();
        }
    };
    app.agents.log(&event, at);
    app.agents.send(Job::Hook {
        event: Box::new(event),
        terminal: terminal_from(&headers),
        at,
        edits_done: false,
    });
    // An empty object: no decision, no output, nothing for the agent to act on.
    Json(json!({})).into_response()
}

/// How long a commit waits for the events before it. They take a few
/// milliseconds each; `git commit` waits for this.
const CATCH_UP: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
pub struct GitIn {
    pub cwd: PathBuf,
    #[serde(flatten)]
    pub hook: GitHook,
}

#[derive(Serialize)]
struct Sealed {
    commit: String,
    ai: u64,
    mixed: u64,
    human: u64,
    unknown: u64,
}

pub async fn git(State(app): State<Arc<AppState>>, Json(body): Json<GitIn>) -> Response {
    let work = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        if !work.agents.caught_up(CATCH_UP) {
            tracing::warn!("sealing before every event is dealt with");
        }
        let repo = Repo::open(&body.cwd).map_err(|e| e.to_string())?;
        let reports = {
            let ledger = lock(&work.agents.ledger);
            carry::handle(ledger.as_ref(), &repo, &body.hook).map_err(|e| e.to_string())?
        };
        // Sealed files in a workspace repo's own checkout: refresh the lens.
        let root = repo
            .root()
            .canonicalize()
            .unwrap_or(repo.root().to_path_buf());
        let handles = work.workspaces.blocking_read().clone();
        for h in &handles {
            for r in h.lock().ws.repos() {
                let main = r.root.canonicalize().unwrap_or(r.root.clone());
                if main != root {
                    continue;
                }
                for rep in &reports {
                    for path in &rep.files {
                        work.prov.queue(AuthJob::File {
                            ws: h.id.clone(),
                            repo: r.id,
                            root: main.clone(),
                            path: path.clone(),
                        });
                    }
                }
            }
        }
        Ok::<_, String>(
            reports
                .into_iter()
                .map(|r| Sealed {
                    commit: r.commit,
                    ai: r.ai,
                    mixed: r.mixed,
                    human: r.human,
                    unknown: r.unknown,
                })
                .collect::<Vec<_>>(),
        )
    })
    .await;
    match result {
        Ok(Ok(sealed)) => Json(json!({ "sealed": sealed })).into_response(),
        Ok(Err(e)) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({ "error": e })),
        )
            .into_response(),
        Err(_) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "sealing failed" })),
        )
            .into_response(),
    }
}
