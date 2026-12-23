use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result, io_err, write_atomic};

pub const MANIFEST_FILE: &str = "braid.toml";

const HEADER: &str =
    "# Braid workspace. Rename groups and repos freely; `braid init` keeps your names.\n\n";

/// The workspace manifest, `braid.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub workspace: WorkspaceMeta,
    #[serde(default, rename = "group")]
    pub groups: Vec<Group>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceMeta {
    /// A ULID, created once by `braid init`. Never derived from a path.
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub name: String,
    #[serde(default, rename = "repo")]
    pub repos: Vec<RepoEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoEntry {
    pub name: String,
    /// Relative to the folder holding `braid.toml`, with `/` separators.
    pub path: String,
    /// Shell command run in a new worktree, e.g. `pnpm install`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setup: Option<String>,
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(io_err(path))?;
        let manifest: Manifest = toml::from_str(&text).map_err(|source| Error::Parse {
            path: path.to_path_buf(),
            source,
        })?;
        manifest.validate(path)?;
        Ok(manifest)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let body = toml::to_string_pretty(self)?;
        write_atomic(path, &format!("{HEADER}{body}"))
    }

    pub fn repo_count(&self) -> usize {
        self.groups.iter().map(|g| g.repos.len()).sum()
    }

    /// Every repo with its group, in manifest order.
    pub fn repos(&self) -> impl Iterator<Item = (&Group, &RepoEntry)> {
        self.groups
            .iter()
            .flat_map(|g| g.repos.iter().map(move |r| (g, r)))
    }

    fn validate(&self, path: &Path) -> Result<()> {
        let invalid = |reason: String| Error::Invalid {
            path: path.to_path_buf(),
            reason,
        };
        if ulid::Ulid::from_string(&self.workspace.id).is_err() {
            return Err(invalid(format!(
                "workspace id `{}` is not a ULID",
                self.workspace.id
            )));
        }
        let mut groups = HashSet::new();
        let mut paths = HashSet::new();
        for group in &self.groups {
            if !groups.insert(group.name.as_str()) {
                return Err(invalid(format!("group `{}` appears twice", group.name)));
            }
            let mut names = HashSet::new();
            for repo in &group.repos {
                if !names.insert(repo.name.as_str()) {
                    return Err(invalid(format!(
                        "repo `{}` appears twice in group `{}`",
                        repo.name, group.name
                    )));
                }
                if !paths.insert(repo.path.as_str()) {
                    return Err(invalid(format!("path `{}` appears twice", repo.path)));
                }
                if Path::new(&repo.path).is_absolute() || repo.path.split('/').any(|p| p == "..") {
                    return Err(invalid(format!(
                        "repo path `{}` must stay inside the workspace folder",
                        repo.path
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Adds a repo folder (inside the workspace folder) to `braid.toml`, in the
/// group of the repo it sits in or else the first, under its folder name. False when it isn't inside the
/// workspace folder or is already listed.
pub fn add_repo(manifest_path: &Path, repo: &Path) -> Result<bool> {
    let mut manifest = Manifest::load(manifest_path)?;
    let Some(dir) = manifest_path.parent() else {
        return Ok(false);
    };
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let repo = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let Ok(rel) = repo.strip_prefix(&dir) else {
        return Ok(false);
    };
    let rel: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if rel.is_empty() {
        return Ok(false);
    }
    let path = rel.join("/");
    if manifest.repos().any(|(_, r)| r.path == path) {
        return Ok(false);
    }
    if manifest.groups.is_empty() {
        manifest.groups.push(Group {
            name: "Repos".into(),
            repos: Vec::new(),
        });
    }
    let base = rel.last().copied().unwrap_or("repo").to_string();
    let holds = |r: &RepoEntry| path.starts_with(&format!("{}/", r.path));
    let of = |g: &Group| g.repos.iter().any(holds);
    let at = manifest.groups.iter().position(of).unwrap_or(0);
    let group = &mut manifest.groups[at];
    let mut name = base.clone();
    let mut n = 2;
    while group.repos.iter().any(|r| r.name == name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    group.repos.push(RepoEntry {
        name,
        path,
        setup: None,
    });
    manifest.save(manifest_path)?;
    Ok(true)
}

/// Finds `braid.toml` in `start` or the nearest folder above it.
pub fn find_manifest(start: &Path) -> Result<PathBuf> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        let candidate = d.join(MANIFEST_FILE);
        if candidate.is_file() {
            return Ok(candidate);
        }
        dir = d.parent();
    }
    Err(Error::NoManifest(start.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Manifest {
        Manifest {
            workspace: WorkspaceMeta {
                id: ulid::Ulid::new().to_string(),
                name: "acme".into(),
            },
            groups: vec![Group {
                name: "acme".into(),
                repos: vec![
                    RepoEntry {
                        name: "web".into(),
                        path: "web".into(),
                        setup: Some("pnpm install".into()),
                    },
                    RepoEntry {
                        name: "api".into(),
                        path: "api".into(),
                        setup: None,
                    },
                ],
            }],
        }
    }

    #[test]
    fn round_trips_through_toml() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(MANIFEST_FILE);
        let manifest = sample();
        manifest.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Braid workspace."));
        assert!(text.contains("[[group.repo]]"));
        assert_eq!(Manifest::load(&path).unwrap(), manifest);
    }

    #[test]
    fn rejects_duplicates_and_escaping_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(MANIFEST_FILE);

        let mut dup = sample();
        dup.groups[0].repos[1].name = "web".into();
        dup.save(&path).unwrap();
        assert!(matches!(Manifest::load(&path), Err(Error::Invalid { .. })));

        let mut escape = sample();
        escape.groups[0].repos[1].path = "../elsewhere".into();
        escape.save(&path).unwrap();
        assert!(matches!(Manifest::load(&path), Err(Error::Invalid { .. })));
    }

    #[test]
    fn finds_the_manifest_in_a_parent_folder() {
        let tmp = tempfile::tempdir().unwrap();
        sample().save(&tmp.path().join(MANIFEST_FILE)).unwrap();
        let deep = tmp.path().join("web/src");
        std::fs::create_dir_all(&deep).unwrap();
        assert_eq!(
            find_manifest(&deep).unwrap(),
            tmp.path().join(MANIFEST_FILE)
        );
    }

    #[test]
    fn a_clone_inside_the_workspace_joins_the_first_group_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(MANIFEST_FILE);
        sample().save(&path).unwrap();
        let inside = tmp.path().join("libs").join("new-lib");
        std::fs::create_dir_all(&inside).unwrap();
        assert!(add_repo(&path, &inside).unwrap());
        assert!(!add_repo(&path, &inside).unwrap(), "already listed");
        let outside = tempfile::tempdir().unwrap();
        assert!(!add_repo(&path, outside.path()).unwrap());
        let m = Manifest::load(&path).unwrap();
        let added = m.groups[0].repos.last().unwrap();
        assert_eq!(
            (added.name.as_str(), added.path.as_str()),
            ("new-lib", "libs/new-lib")
        );
    }

    #[test]
    fn a_repo_inside_another_joins_its_group() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(MANIFEST_FILE);
        let repo = |path: &str| RepoEntry {
            name: path.into(),
            path: path.into(),
            setup: None,
        };
        let group = |name: &str, path: &str| Group {
            name: name.into(),
            repos: vec![repo(path)],
        };
        let mut m = sample();
        m.groups = vec![group("one", "web"), group("two", "web-api")];
        m.save(&path).unwrap();
        let sub = tmp.path().join("web-api/libs/core");
        std::fs::create_dir_all(&sub).unwrap();
        assert!(add_repo(&path, &sub).unwrap());
        let m = Manifest::load(&path).unwrap();
        assert_eq!(m.groups[1].repos[1].path, "web-api/libs/core");
    }
}
