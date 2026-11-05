//! The Braid daemon (ADR-001): indexes every registered workspace, keeps it
//! in step with the disk and serves the map to thin clients on 127.0.0.1.

mod assets;
mod http;
mod layout;
mod state;
mod stream;
pub mod token;
mod watch;

use std::sync::Arc;

pub use http::router;
pub use state::AppState;

/// Serves `app` on `listener` until a shutdown is requested.
pub async fn serve(listener: tokio::net::TcpListener, app: Arc<AppState>) -> std::io::Result<()> {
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
