//! `/v1/stream`: snapshot, then versioned diffs (ADR-007).

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use braid_stream::{
    ClientMsg, SUBPROTOCOL, ServerMsg, TOKEN_PROTOCOL_PREFIX, WireDelta, WireNode,
    decode_client_binary, decode_client_text, encode,
};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::layout::WORLD;
use crate::state::{AppState, Update, WsHandle, visible};
use crate::token;

/// Browsers can't set headers on a WebSocket, so the token travels as a
/// second subprotocol: `braid.v1, braid.token.<token>`.
pub async fn handler(
    ws: WebSocketUpgrade,
    State(app): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Response {
    let offered: Vec<String> = headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|s| s.trim().to_string())
        .collect();
    let token_ok = offered
        .iter()
        .filter_map(|p| p.strip_prefix(TOKEN_PROTOCOL_PREFIX))
        .any(|t| token::same(t, &app.token));
    if !token_ok || !offered.iter().any(|p| p == SUBPROTOCOL) {
        return (StatusCode::UNAUTHORIZED, "Missing or wrong token.").into_response();
    }
    ws.protocols([SUBPROTOCOL])
        .max_message_size(1 << 20)
        .on_upgrade(move |socket| run(socket, app))
}

struct Sub {
    handle: Arc<WsHandle>,
    open: HashSet<String>,
    rx: broadcast::Receiver<Update>,
}

fn worktrees_msg(app: &AppState, ws: &str) -> ServerMsg {
    ServerMsg::Worktrees {
        ws: ws.to_string(),
        worktrees: app.worktrees.list(ws),
    }
}

fn sessions_msg(app: &AppState, ws: &str) -> ServerMsg {
    ServerMsg::Sessions {
        ws: ws.to_string(),
        sessions: crate::state::lock(&app.agents.fleet).wire(ws, crate::agents::now_ms()),
    }
}

fn overlaps_msg(app: &AppState, ws: &str) -> ServerMsg {
    ServerMsg::Overlaps {
        ws: ws.to_string(),
        overlaps: app.overlaps.list(ws),
    }
}

fn heat_msg(app: &AppState, handle: &WsHandle) -> ServerMsg {
    let nodes = app.agents.edits.heat(handle, crate::agents::now_ms());
    ServerMsg::Heat {
        ws: handle.id.clone(),
        all: true,
        nodes: nodes.into_values().collect(),
    }
}

async fn run(mut socket: WebSocket, app: Arc<AppState>) {
    let mut sub: Option<Sub> = None;
    let mut fleet = app.agents.changed.subscribe();
    let mut worktrees = app.worktrees.changed.subscribe();
    let mut repos = app.repos.events.subscribe();
    let mut overlaps = app.overlaps.changed.subscribe();
    let mut heat = app.agents.edits.changed.subscribe();
    loop {
        tokio::select! {
            event = repos.recv() => {
                let Some(s) = sub.as_ref() else { continue };
                let msg = match event {
                    Ok(crate::repo::RepoEvent::Changed { ws, repo }) if ws == s.handle.id => {
                        ServerMsg::Repo { ws, repo }
                    }
                    Ok(crate::repo::RepoEvent::Activity(activity)) if activity.ws == s.handle.id => {
                        ServerMsg::Activity { ws: activity.ws.clone(), activity }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => continue,
                };
                if send(&mut socket, &msg).await.is_err() {
                    break;
                }
            }
            changed = overlaps.recv() => {
                let Some(s) = sub.as_ref() else { continue };
                let relevant = match changed {
                    Ok(ws) => ws == s.handle.id,
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => false,
                };
                if relevant && send(&mut socket, &overlaps_msg(&app, &s.handle.id)).await.is_err() {
                    break;
                }
            }
            changed = heat.recv() => {
                let Some(s) = sub.as_ref() else { continue };
                let msg = match changed {
                    Ok(c) if c.ws == s.handle.id => ServerMsg::Heat {
                        ws: c.ws,
                        all: false,
                        nodes: c.nodes.to_vec(),
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => heat_msg(&app, &s.handle),
                    _ => continue,
                };
                if send(&mut socket, &msg).await.is_err() {
                    break;
                }
            }
            changed = worktrees.recv() => {
                let Some(s) = sub.as_ref() else { continue };
                let relevant = match changed {
                    Ok(ws) => ws == s.handle.id,
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => false,
                };
                if relevant && send(&mut socket, &worktrees_msg(&app, &s.handle.id)).await.is_err() {
                    break;
                }
            }
            changed = fleet.recv() => {
                let Some(s) = sub.as_ref() else { continue };
                let relevant = match changed {
                    Ok(ws) => ws == s.handle.id,
                    Err(broadcast::error::RecvError::Lagged(_)) => true,
                    Err(broadcast::error::RecvError::Closed) => false,
                };
                if relevant && send(&mut socket, &sessions_msg(&app, &s.handle.id)).await.is_err() {
                    break;
                }
            }
            msg = socket.recv() => {
                let Some(Ok(msg)) = msg else { break };
                let parsed = match msg {
                    Message::Text(t) => decode_client_text(t.as_str()),
                    Message::Binary(b) => decode_client_binary(&b),
                    Message::Close(_) => break,
                    _ => continue,
                };
                let reply = match parsed {
                    Ok(ClientMsg::Subscribe { ws, open, since }) => match app.find(&ws).await {
                        Some(h) => {
                            let (s, msg) = subscribe(h, open, since);
                            sub = Some(s);
                            Some(msg)
                        }
                        None => Some(ServerMsg::Error { message: format!("No workspace {ws}.") }),
                    },
                    Ok(ClientMsg::Open { ids }) => sub.as_mut().map(|s| {
                        s.open.extend(ids.iter().cloned());
                        let inner = s.handle.lock();
                        ServerMsg::Nodes {
                            ws: s.handle.id.clone(),
                            version: inner.log.version(),
                            nodes: inner.children_of(&ids),
                        }
                    }),
                    Ok(ClientMsg::Close { ids }) => {
                        if let Some(s) = sub.as_mut() {
                            for id in ids {
                                s.open.remove(&id);
                            }
                        }
                        None
                    }
                    Err(e) => Some(ServerMsg::Error { message: e.to_string() }),
                };
                let subscribed = matches!(reply, Some(ServerMsg::Snapshot { .. } | ServerMsg::Diff { .. }))
                    && sub.is_some();
                if let Some(reply) = reply
                    && send(&mut socket, &reply).await.is_err()
                {
                    break;
                }
                // Every (re)subscription also gets the rest as it is now.
                if subscribed && let Some(s) = sub.as_ref() {
                    let rest = [
                        sessions_msg(&app, &s.handle.id),
                        worktrees_msg(&app, &s.handle.id),
                        overlaps_msg(&app, &s.handle.id),
                        heat_msg(&app, &s.handle),
                    ];
                    let mut sent = Ok(());
                    for msg in &rest {
                        sent = send(&mut socket, msg).await;
                        if sent.is_err() {
                            break;
                        }
                    }
                    if sent.is_err() {
                        break;
                    }
                }
            }
            update = next_update(&mut sub) => {
                let Some(s) = sub.as_mut() else { continue };
                let reply = match update {
                    Ok(u) => {
                        let (upserts, removes) = filter(&u.delta, &mut s.open);
                        ServerMsg::Diff { ws: s.handle.id.clone(), from: u.from, to: u.to, upserts, removes }
                    }
                    // Fell too far behind: start over from a snapshot.
                    Err(RecvError::Lagged(_)) => {
                        let open: Vec<String> = s.open.iter().cloned().collect();
                        let (fresh, msg) = subscribe(s.handle.clone(), open, None);
                        *s = fresh;
                        msg
                    }
                    Err(RecvError::Closed) => {
                        sub = None;
                        continue;
                    }
                };
                if send(&mut socket, &reply).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn next_update(sub: &mut Option<Sub>) -> Result<Update, RecvError> {
    match sub {
        Some(s) => s.rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Subscribes under the workspace lock, so no update can slip between the
/// snapshot and the stream.
fn subscribe(handle: Arc<WsHandle>, open: Vec<String>, since: Option<u64>) -> (Sub, ServerMsg) {
    let mut open: HashSet<String> = open.into_iter().collect();
    let inner = handle.lock();
    let rx = handle.tx.subscribe();
    let version = inner.log.version();
    let msg = match since.and_then(|v| inner.log.since(v).map(|d| (v, d))) {
        Some((from, delta)) => {
            let (upserts, removes) = filter(&delta, &mut open);
            ServerMsg::Diff {
                ws: handle.id.clone(),
                from,
                to: version,
                upserts,
                removes,
            }
        }
        None => {
            let g = inner.graph();
            ServerMsg::Snapshot {
                ws: handle.id.clone(),
                version,
                root: g.root().map(|r| r.to_string()).unwrap_or_default(),
                world: [WORLD.width as f32, WORLD.height as f32],
                nodes: inner.snapshot(&open),
            }
        }
    };
    drop(inner);
    (Sub { handle, open, rx }, msg)
}

/// Keeps what the client shows. Anything else that changed is sent as a
/// removal, so a node that moved out of view never lingers.
fn filter(delta: &WireDelta, open: &mut HashSet<String>) -> (Vec<WireNode>, Vec<String>) {
    let mut removes = delta.removes.clone();
    for id in &delta.removes {
        open.remove(id);
    }
    let mut upserts = Vec::new();
    for n in &delta.upserts {
        if visible(n, open) {
            upserts.push(n.clone());
        } else {
            removes.push(n.id.clone());
        }
    }
    (upserts, removes)
}

async fn send(socket: &mut WebSocket, msg: &ServerMsg) -> Result<(), ()> {
    let bytes = encode(msg).map_err(|_| ())?;
    socket
        .send(Message::Binary(bytes.into()))
        .await
        .map_err(|_| ())
}
