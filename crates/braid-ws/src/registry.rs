use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, io_err, write_atomic};

const REGISTRY_FILE: &str = "workspaces.toml";

/// The workspaces this machine knows, in `~/.braid/workspaces.toml`.
/// The daemon serves every workspace listed here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registry {
    #[serde(default, rename = "workspace")]
    pub workspaces: Vec<RegistryEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryEntry {
    pub id: String,
    /// Absolute path of the folder holding `braid.toml`.
    pub root: PathBuf,
}

impl Registry {
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join(REGISTRY_FILE);
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|source| Error::Parse { path, source }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(Error::Io { path, source }),
        }
    }

    pub fn save(&self, home: &Path) -> Result<()> {
        std::fs::create_dir_all(home).map_err(io_err(home))?;
        write_atomic(&home.join(REGISTRY_FILE), &toml::to_string_pretty(self)?)
    }

    /// Adds a workspace, or moves an existing one to its new root.
    pub fn upsert(&mut self, id: &str, root: &Path) {
        self.workspaces.retain(|w| w.id != id && w.root != root);
        self.workspaces.push(RegistryEntry {
            id: id.to_string(),
            root: root.to_path_buf(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_replaces_by_id_or_root() {
        let tmp = tempfile::tempdir().unwrap();
        let mut reg = Registry::load(tmp.path()).unwrap();
        assert!(reg.workspaces.is_empty());

        reg.upsert("A", Path::new("/w/one"));
        reg.upsert("B", Path::new("/w/two"));
        reg.upsert("A", Path::new("/w/moved"));
        reg.upsert("C", Path::new("/w/two"));
        reg.save(tmp.path()).unwrap();

        let back = Registry::load(tmp.path()).unwrap();
        let ids: Vec<&str> = back.workspaces.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["A", "C"]);
        assert_eq!(back.workspaces[0].root, PathBuf::from("/w/moved"));
    }
}
