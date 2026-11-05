use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::{
    Error, Group, MANIFEST_FILE, Manifest, Registry, RepoEntry, Result, WorkspaceMeta,
    discover_repos, io_err,
};

/// What `braid init` did.
#[derive(Debug)]
pub struct InitReport {
    pub manifest_path: PathBuf,
    pub manifest: Manifest,
    /// True when there was no `braid.toml` before.
    pub created: bool,
    /// Paths of repos added to an existing manifest.
    pub added: Vec<String>,
    /// Paths of repos that were in the manifest but are gone.
    pub removed: Vec<String>,
}

/// Finds the repos under `root`, writes or updates `braid.toml` there and
/// registers the workspace in `home`.
///
/// On an existing manifest, the workspace ID, names, groups and setup
/// commands people chose are kept; only new and missing repos change.
pub fn init_workspace(root: &Path, max_depth: usize, home: &Path) -> Result<InitReport> {
    let root = root.canonicalize().map_err(io_err(root))?;
    let found = discover_repos(&root, max_depth)?;
    if found.is_empty() {
        return Err(Error::NoRepos(root));
    }

    let manifest_path = root.join(MANIFEST_FILE);
    let existing = if manifest_path.is_file() {
        Some(Manifest::load(&manifest_path)?)
    } else {
        None
    };
    let created = existing.is_none();

    let (meta, mut groups) = match existing {
        Some(m) => (m.workspace, m.groups),
        None => (
            WorkspaceMeta {
                id: ulid::Ulid::new().to_string(),
                name: root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("workspace")
                    .to_string(),
            },
            Vec::new(),
        ),
    };

    // Drop repos that are gone.
    let found_paths: HashMap<&str, usize> = found
        .iter()
        .enumerate()
        .map(|(i, r)| (r.path.as_str(), i))
        .collect();
    let mut removed = Vec::new();
    for group in &mut groups {
        group.repos.retain(|r| {
            let keep = found_paths.contains_key(r.path.as_str());
            if !keep {
                removed.push(r.path.clone());
            }
            keep
        });
    }

    // Add new ones to their discovered group, created if needed.
    let known: std::collections::HashSet<String> = groups
        .iter()
        .flat_map(|g| g.repos.iter().map(|r| r.path.clone()))
        .collect();
    let mut added = Vec::new();
    for repo in &found {
        if known.contains(&repo.path) {
            continue;
        }
        let group = match groups.iter_mut().position(|g| g.name == repo.group) {
            Some(i) => &mut groups[i],
            None => {
                groups.push(Group {
                    name: repo.group.clone(),
                    repos: Vec::new(),
                });
                let last = groups.len() - 1;
                &mut groups[last]
            }
        };
        let name = unique_name(&repo.name, group);
        group.repos.push(RepoEntry {
            name,
            path: repo.path.clone(),
            setup: None,
        });
        added.push(repo.path.clone());
    }
    groups.retain(|g| !g.repos.is_empty());

    let manifest = Manifest {
        workspace: meta,
        groups,
    };
    manifest.save(&manifest_path)?;

    let mut registry = Registry::load(home)?;
    registry.upsert(&manifest.workspace.id, &root);
    registry.save(home)?;

    Ok(InitReport {
        manifest_path,
        manifest,
        created,
        added: if created { Vec::new() } else { added },
        removed,
    })
}

fn unique_name(base: &str, group: &Group) -> String {
    let taken = |n: &str| group.repos.iter().any(|r| r.name == n);
    if !taken(base) {
        return base.to_string();
    }
    (2..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| !taken(n))
        .unwrap_or_else(|| base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(root: &Path, rel: &str) {
        std::fs::create_dir_all(root.join(rel).join(".git")).unwrap();
    }

    #[test]
    fn creates_then_updates_keeping_user_choices() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let root = tmp.path().join("acme");
        repo(&root, "web");
        repo(&root, "api");

        let first = init_workspace(&root, 4, &home).unwrap();
        assert!(first.created);
        assert_eq!(first.manifest.repo_count(), 2);
        let id = first.manifest.workspace.id.clone();

        // The person renames a repo and adds a setup command.
        let mut edited = first.manifest.clone();
        edited.groups[0].repos[0].name = "backend".into();
        edited.groups[0].repos[0].setup = Some("cargo build".into());
        edited.save(&first.manifest_path).unwrap();

        // A repo appears, one disappears.
        repo(&root, "libs/sdk");
        std::fs::remove_dir_all(root.join("web")).unwrap();

        let second = init_workspace(&root, 4, &home).unwrap();
        assert!(!second.created);
        assert_eq!(second.manifest.workspace.id, id);
        assert_eq!(second.added, vec!["libs/sdk".to_string()]);
        assert_eq!(second.removed, vec!["web".to_string()]);
        let api = &second.manifest.groups[0].repos[0];
        assert_eq!(
            (api.name.as_str(), api.setup.as_deref()),
            ("backend", Some("cargo build"))
        );
        assert_eq!(second.manifest.groups[1].name, "libs");

        let registry = Registry::load(&home).unwrap();
        assert_eq!(registry.workspaces.len(), 1);
        assert_eq!(registry.workspaces[0].id, id);
    }

    #[test]
    fn fails_clearly_without_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let err = init_workspace(tmp.path(), 4, &tmp.path().join("home")).unwrap_err();
        assert!(err.to_string().starts_with("No git repos in"));
    }
}
