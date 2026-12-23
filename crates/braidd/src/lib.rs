//! The Braid daemon (ADR-001): indexes every registered workspace, keeps it
//! in step with the disk and serves the map to thin clients on 127.0.0.1.

pub mod agents;
mod assets;
pub mod edits;
mod folders;
mod hooks;
mod http;
mod layout;
pub mod overlaps;
pub mod prov;
pub mod repo;
mod sessions;
mod state;
mod stream;
pub mod token;
pub mod usage;
mod watch;
mod worktrees;

use std::sync::Arc;

pub use http::router;
pub use state::AppState;

/// Serves `app` on `listener` until a shutdown is requested. Starts the
/// agents and authorship workers on first use.
pub async fn serve(listener: tokio::net::TcpListener, app: Arc<AppState>) -> std::io::Result<()> {
    app.prov.start(app.clone());
    app.agents.start(app.clone());
    let shutdown = app.clone();
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = shutdown.shutdown.notified() => {}
            }
        })
        .await
}
