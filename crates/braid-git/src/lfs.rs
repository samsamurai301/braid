//! Git LFS, through `git lfs` when it's installed (G6). Patterns are read
//! from `.gitattributes`, so they show even without it. Listing locks asks
//! the LFS server, so it only happens when asked.

use serde::{Deserialize, Serialize};

use crate::ops::Outcome;
use crate::run::Live;
use crate::{Error, Repo, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LfsFile {
    pub path: String,
    pub oid: String,
    /// The content is here, not only its pointer.
    pub downloaded: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LfsInfo {
    pub installed: bool,
    pub version: Option<String>,
    pub patterns: Vec<String>,
    pub files: Vec<LfsFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LfsLock {
    pub id: String,
    pub path: String,
    pub owner: String,
    pub locked_at: String,
}

#[derive(Deserialize)]
struct RawLock {
    id: String,
    path: String,
    #[serde(default)]
    owner: Option<RawOwner>,
    #[serde(default)]
    locked_at: String,
}

#[derive(Deserialize)]
struct RawOwner {
    #[serde(default)]
    name: String,
}

impl Repo {
    pub fn lfs_info(&self) -> Result<LfsInfo> {
        let version = self
            .run_ok(&["lfs", "version"])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|v| !v.is_empty());
        let attrs = std::fs::read_to_string(self.root().join(".gitattributes")).unwrap_or_default();
        let patterns = lfs_patterns(&attrs);
        let files = if version.is_some() {
            self.run_ok(&["-c", "core.quotePath=false", "lfs", "ls-files", "-l"])?
                .map(|o| parse_ls_files(&String::from_utf8_lossy(&o)))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(LfsInfo {
            installed: version.is_some(),
            version,
            patterns,
            files,
        })
    }

    /// The locks the LFS server holds for this repo (a network call).
    pub fn lfs_locks(&self, live: Live<'_>) -> Result<Vec<LfsLock>> {
        let out = self.exec_checked(&["lfs", "locks", "--json"], live)?;
        let raw: Vec<RawLock> = serde_json::from_slice(&out.stdout)
            .map_err(|e| Error::Unexpected(format!("lfs locks: {e}")))?;
        Ok(raw
            .into_iter()
            .map(|l| LfsLock {
                id: l.id,
                path: l.path,
                owner: l.owner.map(|o| o.name).unwrap_or_default(),
                locked_at: l.locked_at,
            })
            .collect())
    }

    /// `install` (hooks for this repo), `track` or `untrack` a pattern,
    /// `lock` or `unlock` a path, `prune` old objects, `pull` the content.
    pub fn lfs(
        &self,
        action: &str,
        pattern: Option<&str>,
        path: Option<&str>,
        force: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let word = |w: Option<&str>, what: &str| -> Result<String> {
            let w = w.map(str::trim).unwrap_or_default();
            if w.is_empty() || w.starts_with('-') || w.contains('\n') {
                return Err(Error::Invalid(format!("Give a {what}.")));
            }
            Ok(w.to_string())
        };
        let mut args: Vec<String> = vec!["lfs".into()];
        match action {
            "install" => args.extend(["install".into(), "--local".into()]),
            "track" | "untrack" => {
                args.push(action.into());
                args.push(word(pattern, "pattern")?);
            }
            "lock" => {
                args.push("lock".into());
                args.push(word(path, "path")?);
            }
            "unlock" => {
                args.push("unlock".into());
                if force {
                    args.push("--force".into());
                }
                args.push(word(path, "path")?);
            }
            "prune" | "pull" => args.push(action.into()),
            _ => return Err(Error::Invalid(format!("Git LFS can't {action}."))),
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.exec_checked(&argv, live)?;
        Ok(Outcome {
            ok: true,
            output: out.text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }
}

/// Patterns `.gitattributes` sends through LFS.
pub fn lfs_patterns(attrs: &str) -> Vec<String> {
    attrs
        .lines()
        .map(str::trim)
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let pattern = parts.next()?;
            parts
                .any(|a| a == "filter=lfs")
                .then(|| pattern.to_string())
        })
        .collect()
}

/// `git lfs ls-files -l`: `<oid> <*|-> <path>`.
fn parse_ls_files(text: &str) -> Vec<LfsFile> {
    text.lines()
        .filter_map(|l| {
            let (oid, rest) = l.split_once(' ')?;
            let (mark, path) = rest.split_once(' ')?;
            Some(LfsFile {
                oid: oid.to_string(),
                downloaded: mark == "*",
                path: path.to_string(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns_come_from_gitattributes() {
        let attrs = "# assets\n*.psd filter=lfs diff=lfs merge=lfs -text\n*.txt text\nmedia/** filter=lfs diff=lfs\n";
        assert_eq!(lfs_patterns(attrs), vec!["*.psd", "media/**"]);
    }

    #[test]
    fn ls_files_reads_pointers_and_content() {
        let f = parse_ls_files("abc123 * art/big file.psd\ndef456 - media/clip.mov\n");
        assert_eq!(f[0].path, "art/big file.psd");
        assert!(f[0].downloaded);
        assert!(!f[1].downloaded);
    }
}
