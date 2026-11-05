use std::path::{Path, PathBuf};

use crate::{Result, io_err};

/// A git repo found under a workspace root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundRepo {
    /// Path relative to the root, with `/` separators; `.` for the root itself.
    pub path: String,
    /// The group it belongs to: its parent folder relative to the root, or
    /// the root's own name for repos directly inside it.
    pub group: String,
    /// The folder name.
    pub name: String,
}

/// Folders never searched for repos.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || name == "node_modules"
        || name == "target"
        || name.ends_with(".worktrees")
}

/// Finds git repos under `root`, at most `max_depth` folders deep.
///
/// A folder with a `.git` directory is a repo and is not searched further,
/// so submodules and nested checkouts belong to their outer repo. A `.git`
/// file marks a linked worktree or a submodule; those are skipped.
pub fn discover_repos(root: &Path, max_depth: usize) -> Result<Vec<FoundRepo>> {
    let root_name = folder_name(root);
    let mut found = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    while let Some((dir, depth)) = stack.pop() {
        let git = dir.join(".git");
        if git.is_dir() {
            let rel = relative(root, &dir);
            let group = match rel.rsplit_once('/') {
                Some((parent, _)) => parent.to_string(),
                None => root_name.clone(),
            };
            let name = if rel == "." {
                root_name.clone()
            } else {
                folder_name(&dir)
            };
            found.push(FoundRepo {
                path: rel,
                group,
                name,
            });
            continue;
        }
        if git.exists() || depth >= max_depth {
            continue;
        }
        let entries = std::fs::read_dir(&dir).map_err(io_err(&dir))?;
        let mut children = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_err(&dir))?;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !skipped(name) {
                children.push(entry.path());
            }
        }
        children.sort();
        // Reverse so the stack pops them in sorted order.
        stack.extend(children.into_iter().rev().map(|c| (c, depth + 1)));
    }

    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("workspace")
        .to_string()
}

fn relative(root: &Path, dir: &Path) -> String {
    let rel = dir.strip_prefix(root).unwrap_or(dir);
    let parts: Vec<&str> = rel
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(root: &Path, rel: &str) {
        std::fs::create_dir_all(root.join(rel).join(".git")).unwrap();
    }

    #[test]
    fn finds_repos_and_groups_them_by_parent_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("acme");
        repo(&root, "web");
        repo(&root, "api");
        repo(&root, "libs/sdk");
        repo(&root, "libs/ui");
        // Not repos, or not to be searched.
        std::fs::create_dir_all(root.join("web/packages/inner/.git")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/dep/.git")).unwrap();
        std::fs::create_dir_all(root.join("api.worktrees/wt-1")).unwrap();
        std::fs::write(root.join("api.worktrees/wt-1/.git"), "gitdir: x").unwrap();
        std::fs::create_dir_all(root.join(".hidden/x/.git")).unwrap();

        let found = discover_repos(&root, 4).unwrap();
        let summary: Vec<(&str, &str, &str)> = found
            .iter()
            .map(|r| (r.path.as_str(), r.group.as_str(), r.name.as_str()))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("api", "acme", "api"),
                ("libs/sdk", "libs", "sdk"),
                ("libs/ui", "libs", "ui"),
                ("web", "acme", "web"),
            ]
        );
    }

    #[test]
    fn a_root_that_is_a_repo_is_the_only_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("solo");
        repo(&root, ".");
        repo(&root, "vendor/other");
        let found = discover_repos(&root, 4).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, ".");
        assert_eq!(found[0].name, "solo");
    }

    #[test]
    fn respects_the_depth_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("deep");
        repo(&root, "a/b/c/d/e");
        assert!(discover_repos(&root, 4).unwrap().is_empty());
        assert_eq!(discover_repos(&root, 5).unwrap().len(), 1);
    }
}
