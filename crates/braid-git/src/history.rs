//! Reads and writes for provenance: commits, added lines, blame, notes and
//! the reflog. Everything goes through the git CLI, as in the rest of this
//! crate (ADR-011).

use std::path::PathBuf;

use crate::{Error, Repo, Result, split_z};

/// The tree of a commit with no files, for diffing a root commit.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The SHA git blame gives lines that aren't committed yet.
pub const NOT_COMMITTED: &str = "0000000000000000000000000000000000000000";

/// One commit's facts that provenance needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitMeta {
    pub sha: String,
    pub parents: Vec<String>,
    /// `Name <email>`.
    pub author: String,
    /// Unix seconds.
    pub author_time: i64,
    pub message: String,
}

/// The lines a change adds to one file, with their line numbers in the
/// new version (1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedLines {
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
    pub lines: Vec<(u32, String)>,
}

/// One line of `git blame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// [`NOT_COMMITTED`] for lines that only exist in the working tree.
    pub commit: String,
    /// The path in `commit`.
    pub orig_path: String,
    /// The line number in `commit`'s version of the file.
    pub orig_line: u32,
    /// The line number in the version blamed.
    pub final_line: u32,
    pub text: String,
}

/// A commit that is still part of the repo's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveCommit {
    pub sha: String,
    /// Unix seconds, when it was committed.
    pub time: i64,
    pub subject: String,
}

impl Repo {
    /// The absolute `.git` directory of this checkout (a worktree has its own).
    pub fn git_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = self.git_dir_on_disk() {
            return Ok(dir);
        }
        let out = self.run(&["rev-parse", "--absolute-git-dir"])?;
        Ok(PathBuf::from(String::from_utf8_lossy(&out).trim()))
    }

    /// The directory shared by every worktree of the repo.
    pub fn common_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = self.git_dir_on_disk() {
            match std::fs::read_to_string(dir.join("commondir")) {
                Ok(rel) => {
                    if let Ok(common) = dir.join(rel.trim_end_matches('\n')).canonicalize() {
                        return Ok(common);
                    }
                }
                Err(_) if dir.join("objects").is_dir() => return Ok(dir),
                Err(_) => {}
            }
        }
        let out = self.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let path = PathBuf::from(String::from_utf8_lossy(&out).trim());
        Ok(path.canonicalize().unwrap_or(path))
    }

    /// The git directory as `.git` in the checkout says (gitrepository-layout),
    /// without starting git: a folder, or a file naming one. None for
    /// anything else, or anything that doesn't look like one.
    fn git_dir_on_disk(&self) -> Option<PathBuf> {
        let dot = self.root().join(".git");
        let dir = if dot.is_dir() {
            dot
        } else {
            let text = std::fs::read_to_string(&dot).ok()?;
            let target = text
                .strip_prefix("gitdir: ")?
                .trim_end_matches(['\r', '\n']);
            self.root().join(target)
        };
        let dir = dir.canonicalize().ok()?;
        dir.join("HEAD").is_file().then_some(dir)
    }

    /// Where git looks for hooks, honouring `core.hooksPath`.
    pub fn hooks_dir(&self) -> Result<PathBuf> {
        let out = self.run(&["rev-parse", "--path-format=absolute", "--git-path", "hooks"])?;
        Ok(PathBuf::from(String::from_utf8_lossy(&out).trim()))
    }

    /// The commit a revision names, or None if it names none.
    pub fn resolve(&self, rev: &str) -> Result<Option<String>> {
        let known = |r: &Repo| r.known.lock().ok()?.get(rev).cloned();
        if let Some(sha) = known(self) {
            return Ok(Some(sha));
        }
        let spec = format!("{rev}^{{commit}}");
        let sha = self
            .run_ok(&["rev-parse", "-q", "--verify", "--end-of-options", &spec])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|s| !s.is_empty());
        if let Some(sha) = &sha
            && crate::fixed(rev)
        {
            self.remember(rev, sha);
        }
        Ok(sha)
    }

    /// `rev`, a whole SHA or a parent of one, is the commit `sha`.
    pub(crate) fn remember(&self, rev: &str, sha: &str) {
        if let Ok(mut known) = self.known.lock() {
            known.insert(rev.to_string(), sha.to_string());
        }
    }

    pub fn commit_meta(&self, rev: &str) -> Result<CommitMeta> {
        let out = self.run(&[
            "log",
            "-1",
            "--no-walk",
            "--format=%H%x00%P%x00%an <%ae>%x00%at%x00%B",
            rev,
            "--",
        ])?;
        let text = String::from_utf8_lossy(&out);
        let mut parts = text.splitn(5, '\0');
        let (Some(sha), Some(parents), Some(author), Some(time), Some(message)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            return Err(Error::Unexpected(format!("commit record for {rev}")));
        };
        Ok(CommitMeta {
            sha: sha.trim().to_string(),
            parents: parents.split_whitespace().map(str::to_string).collect(),
            author: author.to_string(),
            author_time: time
                .trim()
                .parse()
                .map_err(|_| Error::Unexpected(format!("author time `{time}`")))?,
            message: message.trim_end().to_string(),
        })
    }

    /// Author and author time of many commits in one call: (sha, `Name
    /// <email>`, unix seconds). Unknown SHAs are skipped.
    pub fn author_idents(&self, shas: &[String]) -> Result<Vec<(String, String, i64)>> {
        if shas.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = String::new();
        for s in shas {
            input.push_str(s);
            input.push('\n');
        }
        let out = self.run_with_input(
            &[
                "log",
                "--no-walk=unsorted",
                "--ignore-missing",
                "--stdin",
                "--format=%H%x1f%an <%ae>%x1f%at",
            ],
            input.as_bytes(),
            &[0],
        )?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| {
                let mut p = l.split('\u{1f}');
                let sha = p.next()?.to_string();
                let author = p.next()?.to_string();
                let at = p.next()?.trim().parse().ok()?;
                Some((sha, author, at))
            })
            .collect())
    }

    /// The lines `to` adds compared with `from` (None: the empty tree), with
    /// rename detection.
    pub fn added_lines(&self, from: Option<&str>, to: &str) -> Result<Vec<AddedLines>> {
        let from = from.unwrap_or(EMPTY_TREE);
        let out = self.run(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "-U0",
            "-M",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            from,
            to,
            "--",
        ])?;
        Ok(parse_added(&out))
    }

    /// Blames `path` at `rev`, or the working-tree file when `rev` is None.
    /// Whitespace-only changes don't take a line from its author.
    pub fn blame(&self, rev: Option<&str>, path: &str) -> Result<Vec<BlameLine>> {
        let mut args = vec![
            "-c",
            "core.quotePath=false",
            "blame",
            "--line-porcelain",
            "-w",
        ];
        let abs;
        match rev {
            Some(r) => args.push(r),
            None => {
                abs = self.root().join(path).display().to_string();
                args.push("--contents");
                args.push(&abs);
            }
        }
        args.push("--");
        args.push(path);
        let out = self.run(&args)?;
        parse_blame(&out)
    }

    /// The note `notes_ref` holds for `commit`, if any.
    pub fn note(&self, notes_ref: &str, commit: &str) -> Result<Option<String>> {
        let r = format!("--ref={notes_ref}");
        Ok(self
            .run_ok(&["notes", &r, "show", commit])?
            .map(|o| String::from_utf8_lossy(&o).into_owned()))
    }

    /// The notes several refs hold for one commit, in one git call: one
    /// entry per ref, None where there is no note. `commit` must be a full
    /// SHA; anything else gets no notes.
    pub fn notes_of(&self, refs: &[&str], commit: &str) -> Result<Vec<Option<String>>> {
        if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) || refs.is_empty() {
            return Ok(vec![None; refs.len()]);
        }
        let commit = commit.to_ascii_lowercase();
        // A notes tree names a note by the commit's SHA, split into 2-digit
        // directories once it holds many notes ("fanout"); ask for each
        // depth and take the one that exists.
        const DEPTHS: usize = 5;
        let mut specs = Vec::with_capacity(refs.len() * DEPTHS);
        for r in refs {
            for depth in 0..DEPTHS {
                let mut spec = format!("{r}:");
                for d in 0..depth {
                    spec.push_str(&commit[d * 2..d * 2 + 2]);
                    spec.push('/');
                }
                spec.push_str(&commit[depth * 2..]);
                specs.push(spec);
            }
        }
        let objects = self.blobs(&specs)?;
        Ok(refs
            .iter()
            .enumerate()
            .map(|(i, _)| {
                objects
                    .iter()
                    .skip(i * DEPTHS)
                    .take(DEPTHS)
                    .find_map(|o| o.clone())
            })
            .collect())
    }

    /// The text of several blobs named `<rev>:<path>`, in one git call: one
    /// entry per spec, None where there's no such blob. A spec with a
    /// newline can't be asked for and gets None.
    pub fn blobs(&self, specs: &[String]) -> Result<Vec<Option<String>>> {
        let asked: Vec<&String> = specs.iter().filter(|s| !s.contains('\n')).collect();
        if asked.is_empty() {
            return Ok(vec![None; specs.len()]);
        }
        let mut input = String::new();
        for s in &asked {
            input.push_str(s);
            input.push('\n');
        }
        let out = self.run_with_input(&["cat-file", "--batch"], input.as_bytes(), &[0])?;
        let mut found = parse_batch(&out).into_iter();
        Ok(specs
            .iter()
            .map(|s| {
                if s.contains('\n') {
                    None
                } else {
                    found.next().flatten()
                }
            })
            .collect())
    }

    /// The stash entries, newest first, at most `limit`: each a commit
    /// whose tree is the stashed working tree, with the index as its second
    /// parent and untracked files (`-u`) as its third.
    pub fn stashes(&self, limit: usize) -> Result<Vec<String>> {
        let count = format!("-n{limit}");
        let Some(out) =
            self.run_ok(&["reflog", "show", &count, "--format=%H", "refs/stash", "--"])?
        else {
            return Ok(Vec::new());
        };
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::trim)
            .filter(|l| l.len() == 40)
            .map(str::to_string)
            .collect())
    }

    /// Writes (or replaces) the note for `commit`.
    pub fn set_note(&self, notes_ref: &str, commit: &str, text: &str) -> Result<()> {
        let r = format!("--ref={notes_ref}");
        let args = ["notes", r.as_str(), "add", "-f", "-F", "-", commit];
        match self.run_with_input(&args, text.as_bytes(), &[0]) {
            Err(Error::Failed { stderr, .. }) if no_identity(&stderr) => {
                // Notes are commits on their own ref; without a configured
                // identity git refuses, so Braid signs them itself.
                let mut with_id = vec!["-c", "user.name=Braid", "-c", "user.email=braid@localhost"];
                with_id.extend_from_slice(&args);
                self.run_with_input(&with_id, text.as_bytes(), &[0])
                    .map(|_| ())
            }
            other => other.map(|_| ()),
        }
    }

    /// Removes the note for `commit`; no note is fine.
    pub fn remove_note(&self, notes_ref: &str, commit: &str) -> Result<()> {
        let r = format!("--ref={notes_ref}");
        let args = ["notes", r.as_str(), "remove", "--ignore-missing", commit];
        match self.run(&args) {
            Err(Error::Failed { stderr, .. }) if no_identity(&stderr) => {
                let mut with_id = vec!["-c", "user.name=Braid", "-c", "user.email=braid@localhost"];
                with_id.extend_from_slice(&args);
                self.run(&with_id).map(|_| ())
            }
            other => other.map(|_| ()),
        }
    }

    /// Every commit that has a note under `notes_ref`.
    pub fn noted_commits(&self, notes_ref: &str) -> Result<Vec<String>> {
        Ok(self
            .note_list(notes_ref)?
            .into_iter()
            .map(|(_, commit)| commit)
            .collect())
    }

    /// Every note under `notes_ref`: (the note's blob, the commit).
    pub fn note_list(&self, notes_ref: &str) -> Result<Vec<(String, String)>> {
        let r = format!("--ref={notes_ref}");
        let Some(out) = self.run_ok(&["notes", &r, "list"])? else {
            return Ok(Vec::new());
        };
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| {
                let mut p = l.split_whitespace();
                Some((p.next()?.to_string(), p.next()?.to_string()))
            })
            .collect())
    }

    /// Those of `shas` that some branch, tag or worktree still reaches,
    /// newest first, with their commit time and subject. A stash, or what
    /// Braid keeps to undo a write, sits on a commit without keeping it in
    /// anyone's history. Ones this repo doesn't have are left out.
    pub fn live_commits(&self, shas: &[String]) -> Result<Vec<LiveCommit>> {
        let full = |s: &&String| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
        let mut out = Vec::new();
        for some in shas.iter().filter(full).collect::<Vec<_>>().chunks(500) {
            let mut args = vec!["rev-list", "--ignore-missing"];
            args.extend(some.iter().map(|s| s.as_str()));
            args.extend([
                "--not",
                "--exclude=refs/stash",
                "--exclude=refs/braid/*",
                "--all",
            ]);
            let gone = self.run(&args)?;
            let gone: std::collections::HashSet<&str> = std::str::from_utf8(&gone)
                .unwrap_or_default()
                .lines()
                .collect();
            let left: Vec<&str> = some
                .iter()
                .map(|s| s.as_str())
                .filter(|s| !gone.contains(s))
                .collect();
            if left.is_empty() {
                continue;
            }
            let mut args = vec![
                "log",
                "--ignore-missing",
                "--no-walk=unsorted",
                "-z",
                "--format=%H%x1f%ct%x1f%s",
            ];
            args.extend(&left);
            args.push("--");
            let log = self.run(&args)?;
            out.extend(String::from_utf8_lossy(&log).split('\0').filter_map(|r| {
                let mut f = r.trim_start_matches('\n').splitn(3, '\x1f');
                Some(LiveCommit {
                    sha: f.next().filter(|s| s.len() == 40)?.to_string(),
                    time: f.next()?.parse().ok()?,
                    subject: f.next().unwrap_or_default().to_string(),
                })
            }));
        }
        out.sort_by_key(|c| std::cmp::Reverse(c.time));
        Ok(out)
    }

    /// Every note under `notes_ref` with its text, in one pass:
    /// (commit, text).
    pub fn all_notes(&self, notes_ref: &str) -> Result<Vec<(String, String)>> {
        let pairs = self.note_list(notes_ref)?;
        if pairs.is_empty() {
            return Ok(Vec::new());
        }
        let mut input = String::new();
        for (blob, _) in &pairs {
            input.push_str(blob);
            input.push('\n');
        }
        let out = self.run_with_input(&["cat-file", "--batch"], input.as_bytes(), &[0])?;
        let texts = parse_batch(&out);
        Ok(pairs
            .into_iter()
            .zip(texts)
            .map(|((_, commit), text)| (commit, text.unwrap_or_default()))
            .collect())
    }

    /// The object a ref points at, or None.
    pub fn ref_target(&self, name: &str) -> Result<Option<String>> {
        Ok(self
            .run_ok(&["rev-parse", "-q", "--verify", name])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string())
            .filter(|s| !s.is_empty()))
    }

    /// The newest `n` entries of HEAD's reflog: (commit, subject).
    pub fn reflog(&self, n: usize) -> Result<Vec<(String, String)>> {
        let count = format!("-n{n}");
        let Some(out) =
            self.run_ok(&["reflog", "show", &count, "-z", "--format=%H%x1f%gs", "HEAD"])?
        else {
            return Ok(Vec::new());
        };
        Ok(split_z(&out)
            .into_iter()
            .filter_map(|r| {
                let (sha, subject) = r.trim_start_matches('\n').split_once('\u{1f}')?;
                Some((sha.to_string(), subject.to_string()))
            })
            .collect())
    }

    /// Whether `a` is an ancestor of (or equal to) `b`.
    pub fn is_ancestor(&self, a: &str, b: &str) -> Result<bool> {
        Ok(self
            .run_ok(&["merge-base", "--is-ancestor", a, b])?
            .is_some())
    }

    /// Commits reachable from `include` and from none of `exclude`, newest
    /// first, at most `limit`.
    pub fn rev_list(
        &self,
        include: &[&str],
        exclude: &[&str],
        limit: usize,
    ) -> Result<Vec<String>> {
        let max = format!("--max-count={limit}");
        let excluded: Vec<String> = exclude.iter().map(|e| format!("^{e}")).collect();
        let mut args = vec!["rev-list", max.as_str()];
        args.extend_from_slice(include);
        args.extend(excluded.iter().map(String::as_str));
        args.push("--");
        let out = self.run(&args)?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// Like [`Repo::rev_list`], in topological order: no commit before any
    /// of its children, even when commit dates tie or run backwards.
    pub fn rev_list_topo(
        &self,
        include: &[&str],
        exclude: &[&str],
        limit: usize,
    ) -> Result<Vec<String>> {
        let max = format!("--max-count={limit}");
        let excluded: Vec<String> = exclude.iter().map(|e| format!("^{e}")).collect();
        let mut args = vec!["rev-list", "--topo-order", max.as_str()];
        args.extend_from_slice(include);
        args.extend(excluded.iter().map(String::as_str));
        args.push("--");
        let out = self.run(&args)?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect())
    }

    /// A git config value, if set.
    pub fn config(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .run_ok(&["config", "--get", key])?
            .map(|o| String::from_utf8_lossy(&o).trim().to_string()))
    }

    /// Whether `path` is tracked by git.
    pub fn is_tracked(&self, path: &str) -> Result<bool> {
        Ok(self
            .run_ok(&["ls-files", "--error-unmatch", "--", path])?
            .is_some())
    }
}

/// Parses `cat-file --batch` output: one entry per object asked for, the
/// blob's text, or None for a missing object or one that isn't a blob.
fn parse_batch(out: &[u8]) -> Vec<Option<String>> {
    // Each object: "<sha> <type> <size>\n<content>\n", or "<name> missing\n".
    let mut texts = Vec::new();
    let mut rest: &[u8] = out;
    while !rest.is_empty() {
        let Some(nl) = rest.iter().position(|b| *b == b'\n') else {
            break;
        };
        let header = String::from_utf8_lossy(&rest[..nl]).into_owned();
        rest = &rest[nl + 1..];
        let mut parts = header.split_whitespace().skip(1);
        let (kind, size) = (parts.next(), parts.next().map(str::parse::<usize>));
        let Some(Ok(size)) = size else {
            texts.push(None);
            continue;
        };
        let body = rest.get(..size).unwrap_or(rest);
        texts.push((kind == Some("blob")).then(|| String::from_utf8_lossy(body).into_owned()));
        rest = rest.get(size + 1..).unwrap_or(&[]);
    }
    texts
}

fn no_identity(stderr: &str) -> bool {
    stderr.contains("Please tell me who you are")
        || stderr.contains("empty ident")
        || stderr.contains("unable to auto-detect email")
}

/// Parses `diff -U0` output into the added lines per file.
pub fn parse_added(bytes: &[u8]) -> Vec<AddedLines> {
    let text = String::from_utf8_lossy(bytes);
    let mut out: Vec<AddedLines> = Vec::new();
    let mut old: Option<String> = None;
    let mut current: Option<AddedLines> = None;
    let mut next_line: u32 = 0;
    let mut in_hunk = false;
    for line in text.split('\n') {
        if line.starts_with("diff --git ") {
            if let Some(c) = current.take() {
                out.push(c);
            }
            old = None;
            in_hunk = false;
            continue;
        }
        if !in_hunk {
            if let Some(rest) = line.strip_prefix("--- ") {
                old = header_path(rest, "a/");
                continue;
            }
            if let Some(rest) = line.strip_prefix("+++ ") {
                if let Some(path) = header_path(rest, "b/") {
                    let old_path = old.take().filter(|o| *o != path);
                    current = Some(AddedLines {
                        path,
                        old_path,
                        lines: Vec::new(),
                    });
                }
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            in_hunk = true;
            next_line = hunk_new_start(rest).unwrap_or(0);
            continue;
        }
        if !in_hunk {
            continue;
        }
        if let Some(added) = line.strip_prefix('+') {
            if let Some(c) = current.as_mut() {
                c.lines.push((next_line, added.to_string()));
            }
            next_line += 1;
        }
    }
    if let Some(c) = current.take() {
        out.push(c);
    }
    out.retain(|f| !f.lines.is_empty());
    out
}

/// A path from a `---` or `+++` line; None for `/dev/null`.
pub(crate) fn header_path(rest: &str, prefix: &str) -> Option<String> {
    if rest == "/dev/null" {
        return None;
    }
    // Paths with spaces get a trailing tab, quoted or not.
    let rest = rest.strip_suffix('\t').unwrap_or(rest);
    let raw = if rest.starts_with('"') {
        unquote_c(rest)
    } else {
        rest.to_string()
    };
    Some(raw.strip_prefix(prefix).unwrap_or(&raw).to_string())
}

/// `-a,b +c,d @@` → ((a, b), (c, d)).
pub(crate) fn hunk_ranges(rest: &str) -> Option<((u32, u32), (u32, u32))> {
    let range = |sign: char| {
        let r = rest.split_whitespace().find_map(|p| p.strip_prefix(sign))?;
        let (start, len) = r.split_once(',').unwrap_or((r, "1"));
        Some((start.parse().ok()?, len.parse().ok()?))
    };
    Some((range('-')?, range('+')?))
}

/// `-a,b +c,d @@` → c.
fn hunk_new_start(rest: &str) -> Option<u32> {
    let plus = rest.split_whitespace().find(|p| p.starts_with('+'))?;
    plus[1..].split(',').next()?.parse().ok()
}

/// Undoes git's C-style path quoting (`"a\tb\303\251"`).
pub fn unquote_c(s: &str) -> String {
    let (inner, quoted) = match s.strip_prefix('"') {
        Some(rest) => (rest, true),
        None => (s, false),
    };
    let bytes = inner.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        // The closing quote: what follows (git's tab after a path with a
        // space) isn't part of the path.
        if quoted && b == b'"' {
            break;
        }
        if b != b'\\' || i + 1 >= bytes.len() {
            out.push(b);
            i += 1;
            continue;
        }
        let e = bytes[i + 1];
        let simple = match e {
            b'a' => Some(7),
            b'b' => Some(8),
            b't' => Some(b'\t'),
            b'n' => Some(b'\n'),
            b'v' => Some(11),
            b'f' => Some(12),
            b'r' => Some(b'\r'),
            b'"' => Some(b'"'),
            b'\\' => Some(b'\\'),
            _ => None,
        };
        if let Some(c) = simple {
            out.push(c);
            i += 2;
            continue;
        }
        let octal = bytes
            .get(i + 1..i + 4)
            .filter(|d| d.iter().all(|c| (b'0'..=b'7').contains(c)));
        if let Some(d) = octal {
            // git writes at most `\377`; anything higher keeps its low byte.
            let v =
                u32::from(d[0] - b'0') * 64 + u32::from(d[1] - b'0') * 8 + u32::from(d[2] - b'0');
            out.push((v & 0xff) as u8);
            i += 4;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Parses `blame --line-porcelain`.
pub fn parse_blame(bytes: &[u8]) -> Result<Vec<BlameLine>> {
    let text = String::from_utf8_lossy(bytes);
    let mut out = Vec::new();
    let mut header: Option<(String, u32, u32)> = None;
    let mut filename = String::new();
    for line in text.split('\n') {
        if let Some(content) = line.strip_prefix('\t') {
            let Some((commit, orig, fin)) = header.take() else {
                return Err(Error::Unexpected("blame line without a header".into()));
            };
            out.push(BlameLine {
                commit,
                orig_path: filename.clone(),
                orig_line: orig,
                final_line: fin,
                text: content.to_string(),
            });
            continue;
        }
        if header.is_none() {
            let mut parts = line.split(' ');
            if let (Some(sha), Some(orig), Some(fin)) = (parts.next(), parts.next(), parts.next())
                && sha.len() == 40
                && sha.bytes().all(|b| b.is_ascii_hexdigit())
            {
                let orig = orig
                    .parse()
                    .map_err(|_| Error::Unexpected(format!("blame header `{line}`")))?;
                let fin = fin
                    .parse()
                    .map_err(|_| Error::Unexpected(format!("blame header `{line}`")))?;
                header = Some((sha.to_string(), orig, fin));
            }
            continue;
        }
        if let Some(name) = line.strip_prefix("filename ") {
            filename = if name.starts_with('"') {
                unquote_c(name)
            } else {
                name.to_string()
            };
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn added_lines_follow_renames_quotes_and_hunks() {
        let raw = "diff --git a/na\u{ef}ve.ts b/moved na\u{ef}ve.ts\n\
similarity index 50%\n\
rename from na\u{ef}ve.ts\n\
rename to moved na\u{ef}ve.ts\n\
index 587be6b..b77b4eb 100644\n\
--- a/na\u{ef}ve.ts\n\
+++ b/moved na\u{ef}ve.ts\t\n\
@@ -1,0 +2 @@ x\n\
+y\n\
diff --git a/sp ace.ts b/sp ace.ts\n\
index de98044..a7bc997 100644\n\
--- a/sp ace.ts\t\n\
+++ b/sp ace.ts\t\n\
@@ -2 +2 @@ a\n\
-b\n\
+B\n\
@@ -3,0 +4,2 @@ c\n\
+d\n\
+e\n\
diff --git \"a/tab\\tname\\\"q.ts\" \"b/tab\\tname\\\"q.ts\"\n\
--- /dev/null\n\
+++ \"b/tab\\tname\\\"q.ts\"\n\
@@ -0,0 +1 @@\n\
+no newline\n\
\\ No newline at end of file\n\
diff --git a/gone.ts b/gone.ts\n\
deleted file mode 100644\n\
--- a/gone.ts\n\
+++ /dev/null\n\
@@ -1 +0,0 @@\n\
-old\n";
        let got = parse_added(raw.as_bytes());
        assert_eq!(
            got,
            vec![
                AddedLines {
                    path: "moved na\u{ef}ve.ts".into(),
                    old_path: Some("na\u{ef}ve.ts".into()),
                    lines: vec![(2, "y".into())],
                },
                AddedLines {
                    path: "sp ace.ts".into(),
                    old_path: None,
                    lines: vec![(2, "B".into()), (4, "d".into()), (5, "e".into())],
                },
                AddedLines {
                    path: "tab\tname\"q.ts".into(),
                    old_path: None,
                    lines: vec![(1, "no newline".into())],
                },
            ]
        );
    }

    #[test]
    fn a_line_starting_with_plus_signs_is_still_content() {
        let raw = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -0,0 +1,2 @@\n++++ not a header\n+--- nor this\n";
        let got = parse_added(raw.as_bytes());
        assert_eq!(
            got[0].lines,
            vec![(1, "+++ not a header".into()), (2, "--- nor this".into())]
        );
    }

    #[test]
    fn c_quoted_paths_unquote_to_bytes() {
        assert_eq!(unquote_c("\"na\\303\\257ve\""), "na\u{ef}ve");
        assert_eq!(unquote_c("\"a\\tb\\\\c\\\"\""), "a\tb\\c\"");
        // What follows the closing quote isn't part of the path.
        assert_eq!(unquote_c("\"my \\\"q\\\" file.ts\"\t"), "my \"q\" file.ts");
        // Out of range octal doesn't overflow.
        assert_eq!(unquote_c("\"\\777\"").len(), "\u{fffd}".len());
    }

    #[test]
    fn a_quoted_path_with_a_space_keeps_its_trailing_tab_out() {
        // git quotes a path with a quote in it, and adds a tab after any
        // path with a space.
        let raw = "diff --git \"a/my \\\"q\\\" file.ts\" \"b/my \\\"q\\\" file.ts\"\n\
new file mode 100644\n\
--- /dev/null\n\
+++ \"b/my \\\"q\\\" file.ts\"\t\n\
@@ -0,0 +1 @@\n\
+x\n";
        let got = parse_added(raw.as_bytes());
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].path, "my \"q\" file.ts");
    }

    #[test]
    fn blame_reads_headers_filenames_and_content() {
        let raw = "356333c33bb4b185252783f59ef2585f6960baef 1 1 1\nauthor T\nfilename sp ace.ts\n\ta\n\
0000000000000000000000000000000000000000 3 2 1\nauthor Not Committed Yet\nfilename \"tab\\tq.ts\"\n\tC2\n";
        let got = parse_blame(raw.as_bytes()).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].orig_path, "sp ace.ts");
        assert_eq!(got[0].text, "a");
        assert_eq!(got[1].commit, NOT_COMMITTED);
        assert_eq!(got[1].orig_line, 3);
        assert_eq!(got[1].final_line, 2);
        assert_eq!(got[1].orig_path, "tab\tq.ts");
    }
}
