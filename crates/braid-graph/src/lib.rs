//! The Braid Graph for the map: workspace, groups, repos, packages, folders
//! and files, each with a random stable ID (ADR-004), indexed from git and
//! stored in `~/.braid/workspaces/<id>/graph.db`.

mod graph;
mod index;
mod model;
mod sig;
mod store;
mod workspace;

use std::path::PathBuf;

pub use graph::Graph;
pub use model::{Delta, Node, NodeId, NodeKind};
pub use workspace::{RepoInfo, ScanStats, Workspace};

/// The window for the Changes lens.
pub const CHANGES_WINDOW: &str = "24 hours ago";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("graph store: {0}")]
    Store(#[from] rusqlite::Error),
    #[error(transparent)]
    Git(#[from] braid_git::Error),
    #[error(transparent)]
    Workspace(#[from] braid_ws::Error),
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("graph store is damaged: {0}. Delete it to rebuild: Braid re-indexes from git.")]
    Corrupt(String),
}

pub type Result<T> = std::result::Result<T, Error>;
