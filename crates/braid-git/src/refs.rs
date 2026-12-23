//! Branches, remotes, tags, stashes and submodules, for the sidebar.

use serde::Serialize;

use crate::{Repo, Result, split_z};

/// Field separator in `for-each-ref` and `log` formats.
const US: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Branch {
    pub name: String,
    pub sha: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: u64,
    pub behind: u64,
    /// The upstream is configured but no longer exists.
    pub gone: bool,
    /// Checked out in another worktree at this path.
    pub worktree: Option<String>,
    pub subject: String,
    pub time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteBranch {
    pub remote: String,
    /// The name on the remote, e.g. `feat/x`.
    pub name: String,
    /// `origin/feat/x`.
    pub full: String,
    pub sha: String,
    pub time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Remote {
    pub name: String,
    pub fetch_url: String,
    pub push_url: String,
    pub branches: Vec<RemoteBranch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Tag {
    pub name: String,
    /// The commit it points at, peeled through annotated tags.
    pub sha: String,
    pub annotated: bool,
    pub message: Option<String>,
    pub time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stash {
    pub index: u32,
    pub sha: String,
    pub message: String,
    pub time: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Submodule {
    pub path: String,
    pub sha: Option<String>,
    /// `ok`, `modified` (checked out at another commit), `uninitialized`
    /// or `conflict`.
    pub state: String,
}

impl Repo {
    /// Local branches, sorted by name, with upstream tracking.
    pub fn branches(&self) -> Result<Vec<Branch>> {
        let format = [
            "%(refname:short)",
            "%(objectname)",
            "%(HEAD)",
            "%(upstream:short)",
            "%(upstream:track,nobracket)",
            "%(worktreepath)",
            "%(contents:subject)",
            "%(committerdate:unix)",
        ]
        .join("%1f");
        let fmt = format!("--format={format}");
        let out = self.run(&["for-each-ref", &fmt, "refs/heads"])?;
        let here = std::fs::canonicalize(self.root()).unwrap_or_else(|_| self.root().to_path_buf());
        Ok(lines(&out)
            .filter_map(|l| {
                let f: Vec<&str> = l.split(US).collect();
                let [name, sha, head, upstream, track, wt, subject, time] = f[..] else {
                    return None;
                };
                let (ahead, behind, gone) = parse_track(track);
                let worktree = Some(wt.to_string()).filter(|w| {
                    !w.is_empty() && std::fs::canonicalize(w).unwrap_or_else(|_| w.into()) != here
                });
                Some(Branch {
                    name: name.into(),
                    sha: sha.into(),
                    current: head == "*",
                    upstream: Some(upstream.to_string()).filter(|u| !u.is_empty()),
                    ahead,
                    behind,
                    gone,
                    worktree,
                    subject: subject.into(),
                    time: time.parse().unwrap_or(0),
                })
            })
            .collect())
    }

    /// Remotes with their URLs and remote-tracking branches.
    pub fn remotes(&self) -> Result<Vec<Remote>> {
        let names = self.run(&["remote"])?;
        let mut remotes: Vec<Remote> = lines(&names)
            .map(|name| Remote {
                name: name.to_string(),
                fetch_url: String::new(),
                push_url: String::new(),
                branches: Vec::new(),
            })
            .collect();
        for r in &mut remotes {
            r.fetch_url = self
                .config(&format!("remote.{}.url", r.name))?
                .unwrap_or_default();
            r.push_url = self
                .config(&format!("remote.{}.pushurl", r.name))?
                .unwrap_or_else(|| r.fetch_url.clone());
        }
        let fmt = "--format=%(refname)%1f%(objectname)%1f%(committerdate:unix)%1f%(symref)";
        let out = self.run(&["for-each-ref", fmt, "refs/remotes"])?;
        for l in lines(&out) {
            let f: Vec<&str> = l.split(US).collect();
            let [full, sha, time, symref] = f[..] else {
                continue;
            };
            if !symref.is_empty() {
                // `origin/HEAD` points at another branch; it isn't one.
                continue;
            }
            let short = full.strip_prefix("refs/remotes/").unwrap_or(full);
            // Remote names may contain `/`: match the longest known name.
            let Some(remote) = remotes
                .iter_mut()
                .filter(|r| short.starts_with(&format!("{}/", r.name)))
                .max_by_key(|r| r.name.len())
            else {
                continue;
            };
            let name = short[remote.name.len() + 1..].to_string();
            remote.branches.push(RemoteBranch {
                remote: remote.name.clone(),
                name,
                full: short.to_string(),
                sha: sha.into(),
                time: time.parse().unwrap_or(0),
            });
        }
        Ok(remotes)
    }

    /// Tags, newest version first.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let fmt = "--format=%(refname:short)%1f%(objectname)%1f%(objecttype)%1f%(*objectname)%1f%(contents:subject)%1f%(creatordate:unix)";
        let out = self.run(&["for-each-ref", "--sort=-v:refname", fmt, "refs/tags"])?;
        Ok(lines(&out)
            .filter_map(|l| {
                let f: Vec<&str> = l.split(US).collect();
                let [name, obj, kind, peeled, subject, time] = f[..] else {
                    return None;
                };
                let annotated = kind == "tag";
                Some(Tag {
                    name: name.into(),
                    sha: if annotated && !peeled.is_empty() {
                        peeled.into()
                    } else {
                        obj.into()
                    },
                    annotated,
                    message: Some(subject.to_string()).filter(|s| annotated && !s.is_empty()),
                    time: time.parse().unwrap_or(0),
                })
            })
            .collect())
    }

    /// Stash entries, newest first.
    pub fn stash_list(&self) -> Result<Vec<Stash>> {
        Ok(self
            .stash_parents()?
            .into_iter()
            .map(|(stash, _)| stash)
            .collect())
    }

    /// Stash entries with the parents of each one's commit: the commit it
    /// was made on, then the index and the untracked files it saved.
    pub(crate) fn stash_parents(&self) -> Result<Vec<(Stash, Vec<String>)>> {
        let format = "--format=%H%x1f%P%x1f%gd%x1f%ct%x1f%gs";
        let Some(out) = self.run_ok(&["stash", "list", "-z", format])? else {
            return Ok(Vec::new());
        };
        Ok(split_z(&out)
            .into_iter()
            .filter_map(|r| {
                let f: Vec<&str> = r.trim_start_matches('\n').split(US).collect();
                let [sha, parents, sel, time, message] = f[..] else {
                    return None;
                };
                let index = sel
                    .strip_prefix("stash@{")?
                    .strip_suffix('}')?
                    .parse()
                    .ok()?;
                let stash = Stash {
                    index,
                    sha: sha.into(),
                    message: message.into(),
                    time: time.parse().unwrap_or(0),
                };
                Some((
                    stash,
                    parents.split_whitespace().map(str::to_string).collect(),
                ))
            })
            .collect())
    }

    /// Submodules registered in the index.
    pub fn submodules(&self) -> Result<Vec<Submodule>> {
        if !self.root().join(".gitmodules").exists() {
            return Ok(Vec::new());
        }
        let Some(out) = self.run_ok(&["submodule", "status"])? else {
            return Ok(Vec::new());
        };
        Ok(lines(&out).filter_map(parse_submodule_line).collect())
    }
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &str> {
    std::str::from_utf8(bytes)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
}

/// `ahead 2, behind 1`, `ahead 3`, `gone`, or empty.
fn parse_track(track: &str) -> (u64, u64, bool) {
    if track == "gone" {
        return (0, 0, true);
    }
    let (mut ahead, mut behind) = (0, 0);
    for part in track.split(", ") {
        if let Some(n) = part.strip_prefix("ahead ") {
            ahead = n.parse().unwrap_or(0);
        } else if let Some(n) = part.strip_prefix("behind ") {
            behind = n.parse().unwrap_or(0);
        }
    }
    (ahead, behind, false)
}

/// ` <sha> path (describe)`, `+<sha> …`, `-<sha> …`, `U<sha> …`.
fn parse_submodule_line(line: &str) -> Option<Submodule> {
    let state = match line.chars().next()? {
        ' ' => "ok",
        '+' => "modified",
        '-' => "uninitialized",
        'U' => "conflict",
        _ => return None,
    };
    let rest = &line[1..];
    let (sha, path) = rest.split_once(' ')?;
    let path = match path.rfind(" (") {
        Some(i) if path.ends_with(')') => &path[..i],
        _ => path,
    };
    Some(Submodule {
        path: path.to_string(),
        sha: Some(sha.to_string()).filter(|s| !s.bytes().all(|b| b == b'0')),
        state: state.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_reads_ahead_behind_and_gone() {
        assert_eq!(parse_track("ahead 2, behind 1"), (2, 1, false));
        assert_eq!(parse_track("behind 4"), (0, 4, false));
        assert_eq!(parse_track("gone"), (0, 0, true));
        assert_eq!(parse_track(""), (0, 0, false));
    }

    #[test]
    fn submodule_lines_keep_paths_with_spaces() {
        let s = parse_submodule_line("+abc123 libs/my lib (v1.2-3-gabc)").unwrap();
        assert_eq!(
            (s.path.as_str(), s.state.as_str()),
            ("libs/my lib", "modified")
        );
        let s = parse_submodule_line("-abc123 vendor/x").unwrap();
        assert_eq!(
            (s.path.as_str(), s.state.as_str()),
            ("vendor/x", "uninitialized")
        );
    }
}
