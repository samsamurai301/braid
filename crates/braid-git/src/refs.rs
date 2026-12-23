//! Branches, remotes, tags, stashes and submodules, for the sidebar.

use serde::Serialize;

use crate::run::Exec;
use crate::show::Signature;
use crate::{Error, Repo, Result, split_z};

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

/// One tag in full.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagInfo {
    pub name: String,
    /// What it points at, peeled through annotated tags, and that commit's
    /// subject. `kind` is `commit` but for a tag on a tree or a file.
    pub sha: String,
    pub kind: String,
    pub subject: Option<String>,
    /// The tag's own object; None for a lightweight one, which is a name
    /// and nothing more.
    pub object: Option<String>,
    pub tagger: Option<String>,
    pub email: Option<String>,
    pub time: Option<i64>,
    pub message: Option<String>,
    pub signature: Signature,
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

    /// Tags, newest version first, a pre-release below its release.
    pub fn tags(&self) -> Result<Vec<Tag>> {
        let fmt = "--format=%(refname:short)%1f%(objectname)%1f%(objecttype)%1f%(*objectname)%1f%(contents:subject)%1f%(creatordate:unix)";
        let out = self.run(&[
            "-c",
            "versionsort.suffix=-",
            "-c",
            "versionsort.suffix=alpha",
            "-c",
            "versionsort.suffix=beta",
            "-c",
            "versionsort.suffix=rc",
            "for-each-ref",
            "--sort=-v:refname",
            fmt,
            "refs/tags",
        ])?;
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

    /// Who made a tag, when, what it says, and whether its signature holds,
    /// which runs gpg or ssh-keygen.
    pub fn tag_info(&self, name: &str) -> Result<TagInfo> {
        let full = format!("refs/tags/{name}");
        if self.run_ok(&["check-ref-format", &full])?.is_none() {
            return Err(Error::Invalid(format!("{name} isn't a tag's name.")));
        }
        let fmt = "--format=%(objecttype)%1f%(objectname)%1f%(*objecttype)%1f%(*objectname)%1f%(*subject)%1f%(taggername)%1f%(taggeremail)%1f%(taggerdate:unix)%1f%(contents:subject)%1f%(contents:body)%1f%(contents:signature)";
        let out = self.run(&["for-each-ref", "--count=1", fmt, &full])?;
        let text = String::from_utf8_lossy(&out);
        let gone = || Error::Invalid(format!("There is no tag {name}."));
        let (rest, signature) = text.rsplit_once(US).ok_or_else(gone)?;
        let f: Vec<&str> = rest.splitn(10, US).collect();
        let [
            kind,
            object,
            on,
            sha,
            on_subject,
            tagger,
            email,
            time,
            subject,
            body,
        ] = f[..]
        else {
            return Err(Error::Unexpected(format!("tag: {text}")));
        };
        let unsigned = Signature {
            status: "none".into(),
            signer: None,
            key: None,
        };
        let some = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        if kind != "tag" {
            return Ok(TagInfo {
                name: name.into(),
                sha: object.into(),
                kind: kind.into(),
                subject: some(subject),
                object: None,
                tagger: None,
                email: None,
                time: None,
                message: None,
                signature: unsigned,
            });
        }
        let signature = if signature.trim().is_empty() {
            unsigned
        } else {
            let out = self.exec(&["verify-tag", "--raw", &full], Exec::default())?;
            parse_signature(&out.text, out.code == 0)
        };
        Ok(TagInfo {
            name: name.into(),
            sha: sha.into(),
            kind: on.into(),
            subject: some(on_subject),
            object: Some(object.into()),
            tagger: some(tagger),
            email: some(email.trim_matches(['<', '>'])),
            time: time.parse().ok(),
            message: some(&format!("{subject}\n\n{body}")),
            signature,
        })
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

/// What `git verify-tag --raw` says: gpg's status lines, or what
/// `ssh-keygen` prints. The words are those `git log` has for commits.
fn parse_signature(text: &str, ok: bool) -> Signature {
    let gpg = |word: &str| {
        text.lines()
            .filter_map(|l| l.trim().strip_prefix("[GNUPG:] "))
            .find_map(|l| {
                let rest = l.strip_prefix(word)?.strip_prefix(' ')?;
                let (key, who) = rest.split_once(' ').unwrap_or((rest, ""));
                Some((key.to_string(), who.to_string()))
            })
    };
    let made = |status: &str, key: Option<String>, signer: Option<String>| Signature {
        status: status.into(),
        signer: signer.filter(|s| !s.is_empty()),
        key: key.filter(|k| !k.is_empty()),
    };
    if text.contains("[GNUPG:] ") {
        for (word, status) in [
            ("BADSIG", "bad"),
            ("REVKEYSIG", "revoked"),
            ("EXPSIG", "expired"),
            ("EXPKEYSIG", "expired"),
        ] {
            if let Some((key, who)) = gpg(word) {
                return made(status, Some(key), Some(who));
            }
        }
        return match gpg("GOODSIG") {
            Some((key, who)) => {
                let trusted = !text.contains("TRUST_UNDEFINED") && !text.contains("TRUST_NEVER");
                let status = if trusted { "good" } else { "unknown" };
                made(status, Some(key), Some(who))
            }
            None => made("error", gpg("ERRSIG").map(|(key, _)| key), None),
        };
    }
    let good = text
        .lines()
        .find_map(|l| l.strip_prefix("Good \"git\" signature "));
    if let Some(l) = good {
        let (who, key) = l.rsplit_once("with ").unwrap_or(("", l));
        let who = who.trim().strip_prefix("for ").map(str::to_string);
        let status = if ok { "good" } else { "unknown" };
        return made(status, Some(key.trim().into()), who);
    }
    if text.contains("incorrect signature") || text.contains("Could not verify signature") {
        return made("bad", None, None);
    }
    // No list of who may sign, or no program to check with.
    made("error", None, None)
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
    fn signatures_read_as_git_reads_them() {
        let gpg = |lines: &str, ok| {
            let s = parse_signature(lines, ok);
            (s.status, s.signer, s.key)
        };
        let who = Some("Ada <ada@x>".to_string());
        let key = Some("4AEE18F83AFDEB23".to_string());
        assert_eq!(
            gpg(
                "[GNUPG:] NEWSIG\n[GNUPG:] GOODSIG 4AEE18F83AFDEB23 Ada <ada@x>\n[GNUPG:] TRUST_ULTIMATE 0 pgp\n",
                true
            ),
            ("good".into(), who.clone(), key.clone())
        );
        assert_eq!(
            gpg(
                "[GNUPG:] GOODSIG 4AEE18F83AFDEB23 Ada <ada@x>\n[GNUPG:] TRUST_UNDEFINED 0 pgp\n",
                true
            )
            .0,
            "unknown"
        );
        assert_eq!(
            gpg("[GNUPG:] BADSIG 4AEE18F83AFDEB23 Ada <ada@x>\n", false),
            ("bad".into(), who, key.clone())
        );
        assert_eq!(
            gpg("[GNUPG:] EXPKEYSIG 4AEE18F83AFDEB23 Ada\n", false).0,
            "expired"
        );
        assert_eq!(
            gpg(
                "[GNUPG:] ERRSIG 4AEE18F83AFDEB23 1 8 00 1 9\n[GNUPG:] NO_PUBKEY 4AEE\n",
                false
            ),
            ("error".into(), None, key)
        );
        assert_eq!(gpg("error: cannot run gpg", false).0, "error");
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
