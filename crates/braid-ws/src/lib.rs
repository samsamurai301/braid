//! Braid workspaces: the `braid.toml` manifest, repo discovery, the local
//! registry of workspaces and the settings in `~/.braid`, and a worktree
//! per task.

mod discover;
mod home;
mod init;
mod manifest;
mod registry;
mod settings;
pub mod worktree;

use std::path::PathBuf;

pub use discover::{FoundRepo, discover_repos};
pub use home::braid_home;
pub use init::{InitReport, init_workspace};
pub use manifest::{
    Group, MANIFEST_FILE, Manifest, RepoEntry, WorkspaceMeta, add_repo, find_manifest,
};
pub use registry::{Registry, RegistryEntry};
pub use settings::{SETTINGS_FILE, Settings};
pub use worktree::{Loss, Worktree};

/// How deep `braid init` looks for repos by default.
pub const DEFAULT_DEPTH: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{path} is not valid: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: toml::de::Error,
    },
    #[error("{path} is not valid: {reason}")]
    Invalid { path: PathBuf, reason: String },
    #[error("can't write TOML: {0}")]
    Serialize(#[from] toml::ser::Error),
    #[error("HOME is not set. Set BRAID_HOME to choose where Braid keeps its data.")]
    NoHome,
    #[error("No git repos in {0}.")]
    NoRepos(PathBuf),
    #[error("No braid.toml in {0} or any folder above it. Run `braid init` first.")]
    NoManifest(PathBuf),
    #[error(transparent)]
    Git(#[from] braid_git::Error),
    #[error("`{0}` can't name a worktree: use letters, digits and dashes.")]
    BadWorktreeName(String),
    #[error("{0} already exists.")]
    WorktreeExists(PathBuf),
    #[error("The branch {0} already exists.")]
    BranchExists(String),
    #[error("{branch} is checked out in {} already.", .path.display())]
    BranchInUse { branch: String, path: PathBuf },
    #[error("There is no branch {0}.")]
    NoSuchBranch(String),
    #[error("Can't find {0} to start the worktree from.")]
    NoBase(String),
    #[error("No worktree named {name} in {}.", .repo.display())]
    NoSuchWorktree { name: String, repo: PathBuf },
    #[error("More than one worktree matches {name}: {}. Name it by its path.", list_paths(.paths))]
    AmbiguousWorktree { name: String, paths: Vec<PathBuf> },
    #[error("{} is the repo's main checkout. Braid only parks and removes worktrees.", .0.display())]
    MainCheckout(PathBuf),
    #[error("{0} is locked with `git worktree lock`.")]
    WorktreeLocked(String),
    #[error("{name} has {}.", .loss.describe())]
    WouldLoseWork { name: String, loss: Loss },
}

fn list_paths(list: &[PathBuf]) -> String {
    let shown: Vec<String> = list.iter().map(|p| p.display().to_string()).collect();
    shown.join(", ")
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn io_err(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Error {
    let path = path.into();
    move |source| Error::Io { path, source }
}

/// Writes `contents` to `path` through a temporary file, so readers never
/// see half a file.
pub(crate) fn write_atomic(path: &std::path::Path, contents: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents).map_err(io_err(&tmp))?;
    std::fs::rename(&tmp, path).map_err(io_err(path))
}
