//! The git Braid runs on: which it is, and whether it's new enough.

use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde::Serialize;

/// The oldest git everything Braid offers works with, going by git's release
/// notes. What sets it is moving other branches along in a rebase
/// (`rebase --update-refs` and the `update-ref` step) and trying a merge
/// without touching files (`merge-tree --write-tree`), both new in 2.38.
/// Before that, 2.36 brought `worktree list -z`, without which no worktree
/// is read at all.
///
/// Newer features are asked for only where Braid manages without them:
/// `merge-tree --merge-base` (2.40), to foresee a rebase or a cherry-pick,
/// and `merge-file --diff-algorithm` (2.44).
pub const MINIMUM: (u32, u32) = (2, 38);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Git {
    /// `2.39.5 (Apple Git-154)`; None when git doesn't start.
    pub version: Option<String>,
    /// Why Braid can't work with it, and what to do, in words.
    pub problem: Option<String>,
}

/// Asks the git that Braid would run for its version.
pub fn check() -> Git {
    let out = Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    let said = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
    match out {
        Ok(o) if o.status.success() => judge(&said(&o.stdout), at().as_deref()),
        // macOS has a git that only says how to install one.
        Ok(o) => Git {
            version: None,
            problem: Some(format!(
                "Git doesn't start on this machine: {}",
                said(&o.stderr).lines().next().unwrap_or("it says nothing.")
            )),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Git {
            version: None,
            problem: Some(
                "Braid can't find git on this machine. Install it (git-scm.com/downloads), then check again."
                    .into(),
            ),
        },
        Err(e) => Git {
            version: None,
            problem: Some(format!("Git doesn't start on this machine: {e}")),
        },
    }
}

/// Where that git is, to tell apart several.
fn at() -> Option<String> {
    let dirs = std::env::var_os("PATH")?;
    let all = std::env::split_paths(&dirs).map(|d| d.join("git"));
    let found: Option<PathBuf> = all.into_iter().find(|p| p.is_file());
    Some(found?.display().to_string())
}

/// `git version 2.39.5 (Apple Git-154)`. A version that can't be read is
/// taken to be fine: that's a build of somebody's own.
fn judge(said: &str, at: Option<&str>) -> Git {
    let version = said.strip_prefix("git version ").unwrap_or(said);
    let mut parts = version.split(|c: char| !c.is_ascii_digit());
    let mut part = || parts.next().and_then(|n| n.parse::<u32>().ok());
    let old = match (part(), part()) {
        (Some(major), Some(minor)) => (major, minor) < MINIMUM,
        _ => false,
    };
    let problem = old.then(|| {
        let (major, minor) = MINIMUM;
        let at = at.map(|p| format!(", at {p}")).unwrap_or_default();
        format!(
            "Braid needs git {major}.{minor} or later, and this machine has {version}{at}. Until it's updated, some of what Braid shows is missing and some actions fail."
        )
    });
    Git {
        version: Some(version.to_string()),
        problem,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_git_is_named_with_what_is_needed() {
        let git = judge("git version 2.34.1", Some("/usr/bin/git"));
        assert_eq!(git.version.as_deref(), Some("2.34.1"));
        let why = git.problem.unwrap();
        assert!(why.contains("git 2.38 or later"), "{why}");
        assert!(why.contains("has 2.34.1, at /usr/bin/git."), "{why}");
        for old in ["git version 1.9.5", "git version 2.37.9.windows.1"] {
            assert!(judge(old, None).problem.is_some(), "{old}");
        }
    }

    #[test]
    fn a_git_that_is_new_enough_is_fine() {
        for fine in [
            "git version 2.38.0",
            "git version 2.39.5 (Apple Git-154)",
            "git version 2.51.GIT",
            "git version 3.0.0-rc1",
            "git version of my own",
        ] {
            assert_eq!(judge(fine, None).problem, None, "{fine}");
        }
        assert_eq!(check().problem, None, "the one the tests run on");
    }
}
