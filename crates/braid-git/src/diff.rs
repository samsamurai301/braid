//! Structured diffs (files, hunks, numbered lines) for every place the
//! history view shows one, and the partial patches that stage, unstage or
//! discard a selection of lines.
//!
//! Paths come from `--raw -z`, which never quotes or splits them. The
//! patches that follow are matched to them by path: a file can have none
//! (only whitespace changed and it's ignored) or two (its type changed).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

use crate::history::{EMPTY_TREE, unquote_c};
use crate::run::Exec;
use crate::submodule::SubmoduleMove;
use crate::{Error, Repo, Result};

/// Diffs longer than this many lines are cut unless asked for in full.
pub const MAX_LINES: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffLine {
    /// ` `, `+`, `-` or `\` (no newline at end of file).
    pub k: char,
    /// Line number on the old side.
    pub o: Option<u32>,
    /// Line number on the new side.
    pub n: Option<u32>,
    pub t: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hunk {
    pub header: String,
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DiffFile {
    pub path: String,
    pub orig: Option<String>,
    /// `A M D R C T`.
    pub status: char,
    pub binary: bool,
    pub image: bool,
    pub old_mode: Option<String>,
    pub new_mode: Option<String>,
    /// Bytes before and after, for binary files, which have no lines to
    /// count. None where there is no file, or no telling.
    pub old_size: Option<u64>,
    pub new_size: Option<u64>,
    /// What a submodule's new commit brings, when this is one.
    pub submodule: Option<SubmoduleMove>,
    pub hunks: Vec<Hunk>,
    pub truncated: bool,
    /// A hash of this file's patch text, so a selection made on one
    /// version of the diff is never applied to another.
    pub key: String,
    /// The patch's header lines (`diff --git` up to the first hunk), for
    /// building partial patches.
    #[serde(skip)]
    pub header: Vec<String>,
    /// The blobs compared; None where there is no file, or git hasn't
    /// hashed the one on disk.
    #[serde(skip)]
    pub blobs: [Option<String>; 2],
}

/// What to compare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffSpec {
    /// Index → working tree. Untracked paths named in the options diff
    /// against nothing.
    Work,
    /// HEAD → index.
    Index,
    /// A commit against one of its parents (1-based).
    Commit { sha: String, parent: usize },
    /// `base` → `sha`.
    Range { base: String, sha: String },
    /// `base` → the files on disk, staged or not, new files included.
    Tree { base: String },
    /// A stash entry against the commit it was made on, plus the
    /// untracked files it saved.
    Stash { index: u32 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Whitespace {
    #[default]
    None,
    /// `-w`
    All,
    /// `-b`
    Change,
    /// `--ignore-space-at-eol`
    Eol,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffOpts {
    pub paths: Vec<String>,
    pub whitespace: Whitespace,
    pub context: u32,
    /// Don't cut long diffs.
    pub full: bool,
}

impl Default for DiffOpts {
    fn default() -> Self {
        Self {
            paths: Vec::new(),
            whitespace: Whitespace::None,
            context: 3,
            full: false,
        }
    }
}

impl Repo {
    /// The diff `spec` describes, limited to `opts.paths` if any.
    pub fn diff(&self, spec: &DiffSpec, opts: &DiffOpts) -> Result<Vec<DiffFile>> {
        let context = format!("-U{}", opts.context.min(1000));
        let mut args: Vec<String> = vec![
            "-c".into(),
            "core.quotePath=false".into(),
            "diff".into(),
            "--patch-with-raw".into(),
            "--no-abbrev".into(),
            "-z".into(),
            "-M".into(),
            "--no-color".into(),
            "--no-ext-diff".into(),
            "--no-textconv".into(),
            "--src-prefix=a/".into(),
            "--dst-prefix=b/".into(),
            "--submodule=short".into(),
            context,
        ];
        match opts.whitespace {
            Whitespace::None => {}
            Whitespace::All => args.push("-w".into()),
            Whitespace::Change => args.push("-b".into()),
            Whitespace::Eol => args.push("--ignore-space-at-eol".into()),
        }
        let mut files = Vec::new();
        match spec {
            DiffSpec::Work => {
                let mut untracked = Vec::new();
                let mut tracked = Vec::new();
                for p in &opts.paths {
                    if !self.is_tracked(p)? && self.root().join(p).exists() {
                        untracked.push(p.clone());
                    } else {
                        tracked.push(p.clone());
                    }
                }
                if opts.paths.is_empty() || !tracked.is_empty() {
                    files.extend(self.diff_run(&args, &[], &tracked)?);
                }
                for p in untracked {
                    files.extend(self.diff_untracked(&args, &p)?);
                }
            }
            DiffSpec::Index => {
                args.push("--cached".into());
                files.extend(self.diff_run(&args, &[], &opts.paths)?);
            }
            DiffSpec::Commit { sha, parent } => {
                let sha = self.commit_sha(sha)?;
                let base = self.parent_of(&sha, *parent)?;
                files.extend(self.diff_run(&args, &[&base, &sha], &opts.paths)?);
            }
            DiffSpec::Range { base, sha } => {
                let base = self.commit_sha(base)?;
                let sha = self.commit_sha(sha)?;
                files.extend(self.diff_run(&args, &[&base, &sha], &opts.paths)?);
            }
            DiffSpec::Tree { base } => {
                let base = self.commit_sha(base)?;
                let argv: Vec<&str> = args.iter().map(String::as_str).collect();
                let out = self.diff_with_untracked(&argv, &[&base], &opts.paths)?;
                files.extend(parse_diff(&out)?);
            }
            DiffSpec::Stash { index } => {
                let tip = self.commit_sha(&format!("stash@{{{index}}}"))?;
                let base = self.parent_of(&tip, 1)?;
                files.extend(self.diff_run(&args, &[&base, &tip], &opts.paths)?);
                if let Some(untracked) = self.resolve(&format!("{tip}^3"))? {
                    files.extend(self.diff_run(&args, &[EMPTY_TREE, &untracked], &opts.paths)?);
                }
            }
        }
        if !opts.full {
            for f in &mut files {
                cut(f);
            }
        }
        let on_disk = matches!(spec, DiffSpec::Work | DiffSpec::Tree { .. });
        self.fill_sizes(&mut files, on_disk)?;
        for f in &mut files {
            f.submodule = self.submodule_move(f)?;
        }
        Ok(files)
    }

    /// Sizes for the binary files. `on_disk`: the new side is the working
    /// tree, which git may not have hashed.
    fn fill_sizes(&self, files: &mut [DiffFile], on_disk: bool) -> Result<()> {
        let blobs: Vec<&str> = files
            .iter()
            .filter(|f| f.binary)
            .flat_map(|f| f.blobs.iter().flatten().map(String::as_str))
            .collect();
        let sizes = self.blob_sizes(&blobs)?;
        for f in files.iter_mut().filter(|f| f.binary) {
            let size = |blob: &Option<String>| sizes.get(blob.as_deref()?).copied();
            f.old_size = size(&f.blobs[0]);
            f.new_size = size(&f.blobs[1]);
            if on_disk && f.new_size.is_none() && f.status != 'D' {
                f.new_size = std::fs::metadata(self.root().join(&f.path))
                    .ok()
                    .map(|m| m.len());
            }
        }
        Ok(())
    }

    /// The size of each blob this repo has, in one git call.
    fn blob_sizes(&self, blobs: &[&str]) -> Result<HashMap<String, u64>> {
        if blobs.is_empty() {
            return Ok(HashMap::new());
        }
        let mut input = blobs.join("\n");
        input.push('\n');
        let out = self.run_with_input(
            &["cat-file", "--batch-check=%(objectname) %(objectsize)"],
            input.as_bytes(),
            &[0],
        )?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter_map(|(sha, size)| Some((sha.to_string(), size.parse().ok()?)))
            .collect())
    }

    /// The SHA of a commit-ish, refusing anything that could be read as an
    /// option.
    pub fn commit_sha(&self, rev: &str) -> Result<String> {
        if rev.is_empty() || rev.starts_with('-') {
            return Err(Error::Invalid(format!("{rev} is not a commit")));
        }
        let spec = format!("{rev}^{{commit}}");
        self.run_ok(&[
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &spec,
        ])?
        .map(|o| String::from_utf8_lossy(&o).trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::Invalid(format!("{rev} is not a commit")))
    }

    /// The `n`th parent of `sha` (1-based), or the empty tree for a root
    /// commit.
    pub(crate) fn parent_of(&self, sha: &str, n: usize) -> Result<String> {
        let spec = format!("{sha}^{}", n.max(1));
        match self.resolve(&spec)? {
            Some(p) => Ok(p),
            None if n <= 1 => Ok(EMPTY_TREE.to_string()),
            None => Err(Error::Invalid(format!("{sha} has no parent {n}"))),
        }
    }

    fn diff_run(&self, args: &[String], revs: &[&str], paths: &[String]) -> Result<Vec<DiffFile>> {
        let mut argv: Vec<&str> = args.iter().map(String::as_str).collect();
        argv.extend_from_slice(revs);
        argv.push("--");
        argv.extend(paths.iter().map(String::as_str));
        let out = self.run(&argv)?;
        parse_diff(&out)
    }

    /// Runs a diff of the files on disk that takes in the untracked ones.
    /// Git leaves those out, so they are marked as "to be added" in a copy
    /// of the index and git reads that: the person's own isn't touched.
    pub(crate) fn diff_with_untracked(
        &self,
        args: &[&str],
        revs: &[&str],
        paths: &[String],
    ) -> Result<Vec<u8>> {
        let mut argv = args.to_vec();
        argv.extend(revs);
        argv.push("--");
        argv.extend(paths.iter().map(String::as_str));
        let mut ls = vec!["ls-files", "-z", "--others", "--exclude-standard", "--"];
        ls.extend(paths.iter().map(String::as_str));
        let mut untracked = self.run(&ls)?;
        // A folder in the list is a repo inside this one: not its files.
        untracked = untracked
            .split_inclusive(|b| *b == 0)
            .filter(|p| !p.ends_with(b"/\0"))
            .collect::<Vec<_>>()
            .concat();
        if untracked.is_empty() {
            return self.run(&argv);
        }
        let copy = IndexCopy::new(&self.git_dir()?.join("index"))?;
        let index = copy.0.display().to_string();
        let env = [("GIT_INDEX_FILE", index.as_str())];
        let add = [
            "add",
            "--intent-to-add",
            "--pathspec-from-file=-",
            "--pathspec-file-nul",
        ];
        self.exec(
            &add,
            Exec {
                input: Some(&untracked),
                env: &env,
                ..Exec::default()
            },
        )?
        .check(self, &add)?;
        let exec = Exec {
            env: &env,
            ..Exec::default()
        };
        Ok(self.exec(&argv, exec)?.check(self, &argv)?.stdout)
    }

    fn diff_untracked(&self, args: &[String], path: &str) -> Result<Vec<DiffFile>> {
        let mut argv: Vec<&str> = args.iter().map(String::as_str).collect();
        argv.extend(["--no-index", "--", "/dev/null", path]);
        // Exit 1 means "they differ", which is the point.
        let out = self.run_with_input(&argv, &[], &[0, 1])?;
        parse_diff(&out)
    }
}

/// A throwaway copy of an index file, outside the repo so that nothing
/// watching the repo sees it.
pub(crate) struct IndexCopy(pub(crate) PathBuf);

impl IndexCopy {
    pub(crate) fn new(index: &Path) -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let to = std::env::temp_dir().join(format!("braid-index-{}-{n}", std::process::id()));
        // No index yet: git makes one.
        if index.exists() {
            std::fs::copy(index, &to)
                .map_err(|e| Error::Invalid(format!("Braid couldn't copy the index: {e}")))?;
        }
        Ok(Self(to))
    }
}

impl Drop for IndexCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Cuts a file's diff to its first [`MAX_LINES`] lines, in the middle of a
/// hunk when need be: a new file is one hunk however long it is.
fn cut(f: &mut DiffFile) {
    let mut room = MAX_LINES;
    for i in 0..f.hunks.len() {
        let len = f.hunks[i].lines.len();
        if len <= room {
            room -= len;
            continue;
        }
        f.hunks[i].lines.truncate(room);
        f.hunks.truncate(i + usize::from(room > 0));
        f.truncated = true;
        return;
    }
}

struct Raw {
    status: char,
    old_mode: String,
    new_mode: String,
    blobs: [Option<String>; 2],
    path: String,
    orig: Option<String>,
}

/// Parses `git diff --patch-with-raw -z` output.
pub fn parse_diff(bytes: &[u8]) -> Result<Vec<DiffFile>> {
    let mut raws = Vec::new();
    let mut pos = 0;
    let next_field = |pos: &mut usize| -> Option<String> {
        let rest = bytes.get(*pos..)?;
        let end = rest.iter().position(|b| *b == 0)?;
        let s = String::from_utf8_lossy(&rest[..end]).into_owned();
        *pos += end + 1;
        Some(s)
    };
    while bytes.get(pos) == Some(&b':') {
        let head = next_field(&mut pos).ok_or_else(|| Error::Unexpected("diff raw".into()))?;
        // :old_mode new_mode old_sha new_sha STATUS, or for a conflicted
        // file one colon, mode and SHA more per side: ::m m m s s s MM
        let sides = head.bytes().take_while(|b| *b == b':').count();
        let parts: Vec<&str> = head[sides..].split(' ').collect();
        let (Some(old_mode), Some(new_mode), Some(status), true) = (
            parts.first(),
            parts.get(sides),
            parts.last(),
            parts.len() == 2 * (sides + 1) + 1,
        ) else {
            return Err(Error::Unexpected(format!("diff raw: {head}")));
        };
        let code = status.chars().next().unwrap_or('M');
        let first = next_field(&mut pos).ok_or_else(|| Error::Unexpected("diff path".into()))?;
        let (path, orig) = if code == 'R' || code == 'C' {
            let second =
                next_field(&mut pos).ok_or_else(|| Error::Unexpected("diff path".into()))?;
            (second, Some(first))
        } else {
            (first, None)
        };
        // git writes zeros for "no file" and for "not hashed yet".
        let blob = |i: usize| {
            parts
                .get(i)
                .filter(|sha| sha.bytes().any(|b| b != b'0'))
                .map(ToString::to_string)
        };
        raws.push(Raw {
            blobs: [blob(sides + 1), blob(2 * sides + 1)],
            status: code,
            old_mode: old_mode.to_string(),
            new_mode: new_mode.to_string(),
            path,
            orig,
        });
    }
    // The patches start after the raw section's closing NUL.
    while bytes.get(pos) == Some(&0) {
        pos += 1;
    }
    let text = String::from_utf8_lossy(&bytes[pos.min(bytes.len())..]);
    let mut chunks: HashMap<String, Vec<&str>> = HashMap::new();
    for chunk in split_patches(&text) {
        if let Some(path) = patch_path(chunk) {
            chunks.entry(path).or_default().push(chunk);
        }
    }
    Ok(raws
        .into_iter()
        .map(|raw| {
            let own = chunks.remove(&raw.path).unwrap_or_default();
            parse_file(raw, &own)
        })
        .collect())
}

/// The file a patch is about: its new path, or its old one when it's
/// deleted.
fn patch_path(chunk: &str) -> Option<String> {
    let mut old = None;
    let mut new = None;
    for line in chunk.lines().take_while(|l| !l.starts_with("@@")) {
        if let Some(p) = line
            .strip_prefix("rename to ")
            .or_else(|| line.strip_prefix("copy to "))
        {
            return Some(unquote_c(p));
        }
        // git ends an unquoted path that has a space with a tab.
        if let Some(p) = line.strip_prefix("--- ") {
            old = side_path(p.trim_end_matches('\t'), "a/");
        } else if let Some(p) = line.strip_prefix("+++ ") {
            new = side_path(p.trim_end_matches('\t'), "b/");
        }
    }
    if new.is_some() || old.is_some() {
        return new.or(old);
    }
    // No content lines (binary, empty, mode only): the header names the
    // same path twice, `a/<path> b/<path>`, quoted or not.
    let both = chunk.lines().next()?.strip_prefix("diff --git ")?;
    side_path(both.get(..both.len().saturating_sub(1) / 2)?, "a/")
}

/// The path on one side of a patch; None for `/dev/null`.
fn side_path(p: &str, prefix: &str) -> Option<String> {
    unquote_c(p).strip_prefix(prefix).map(str::to_string)
}

/// Splits patch text into one chunk per file header. A conflicted file's
/// combined diff (`diff --cc`) is a chunk of its own.
fn split_patches(text: &str) -> Vec<&str> {
    const HEADERS: [&str; 3] = ["diff --git ", "diff --cc ", "diff --combined "];
    let is_header = |at: usize| HEADERS.iter().any(|h| text[at..].starts_with(h));
    let mut starts: Vec<usize> = Vec::new();
    if is_header(0) {
        starts.push(0);
    }
    for (i, _) in text.match_indices("\ndiff --") {
        if is_header(i + 1) {
            starts.push(i + 1);
        }
    }
    starts
        .iter()
        .enumerate()
        .map(|(k, &s)| {
            let e = starts.get(k + 1).copied().unwrap_or(text.len());
            &text[s..e]
        })
        .collect()
}

fn mode(m: &str) -> Option<String> {
    Some(m.to_string()).filter(|m| m != "000000")
}

/// Lines and hunks of one patch.
#[derive(Default)]
struct Patch {
    header: Vec<String>,
    hunks: Vec<Hunk>,
    binary: bool,
}

fn parse_file(raw: Raw, chunks: &[&str]) -> DiffFile {
    let mut parts = chunks.iter().map(|c| parse_patch(c));
    let mut patch = parts.next().unwrap_or_default();
    for more in parts {
        patch.hunks.extend(more.hunks);
        patch.binary |= more.binary;
    }
    let Patch {
        header,
        hunks,
        binary,
    } = patch;
    let image = is_image(&raw.path);
    let status = match raw.status {
        'A' | 'M' | 'D' | 'R' | 'C' | 'T' => raw.status,
        _ => 'M',
    };
    DiffFile {
        key: fnv(&chunks.concat()),
        path: raw.path,
        orig: raw.orig,
        status,
        binary,
        image,
        old_mode: mode(&raw.old_mode),
        new_mode: mode(&raw.new_mode),
        old_size: None,
        new_size: None,
        submodule: None,
        hunks,
        truncated: false,
        header,
        blobs: raw.blobs,
    }
}

fn parse_patch(chunk: &str) -> Patch {
    let mut header = Vec::new();
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut binary = false;
    let mut in_hunks = false;
    let (mut o, mut n) = (0u32, 0u32);
    for line in chunk.split('\n') {
        if !in_hunks {
            if line.starts_with("@@") {
                in_hunks = true;
            } else {
                if line.starts_with("Binary files ") || line == "GIT binary patch" {
                    binary = true;
                } else if !line.is_empty() {
                    header.push(line.to_string());
                }
                continue;
            }
        }
        if let Some(h) = parse_hunk_header(line) {
            o = h.old_start;
            n = h.new_start;
            hunks.push(h);
            continue;
        }
        let Some(h) = hunks.last_mut() else { continue };
        let mut chars = line.chars();
        let Some(k) = chars.next() else { continue };
        let t: String = chars.collect();
        let (lo, ln) = match k {
            ' ' => {
                let r = (Some(o), Some(n));
                o += 1;
                n += 1;
                r
            }
            '-' => {
                let r = (Some(o), None);
                o += 1;
                r
            }
            '+' => {
                let r = (None, Some(n));
                n += 1;
                r
            }
            '\\' => (None, None),
            _ => continue,
        };
        h.lines.push(DiffLine { k, o: lo, n: ln, t });
    }
    Patch {
        header,
        hunks,
        binary,
    }
}

/// `@@ -a,b +c,d @@ section`
fn parse_hunk_header(line: &str) -> Option<Hunk> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, _) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |r: &str| -> Option<(u32, u32)> {
        match r.split_once(',') {
            Some((s, l)) => Some((s.parse().ok()?, l.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let (old_start, old_lines) = range(old)?;
    let (new_start, new_lines) = range(new)?;
    Some(Hunk {
        header: line.to_string(),
        old_start,
        old_lines,
        new_start,
        new_lines,
        lines: Vec::new(),
    })
}

fn is_image(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [
        ".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".svg", ".avif",
    ]
    .iter()
    .any(|e| lower.ends_with(e))
}

/// FNV-1a, 64 bits, as hex: stable across runs and builds.
pub fn fnv(s: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// How a partial patch will be applied, which decides what unchosen
/// lines become.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Applied forwards (staging from the working-tree diff).
    Forward,
    /// Applied with `--reverse` (unstaging from the index diff, discarding
    /// from the working-tree diff).
    Reverse,
}

/// Builds a patch holding only the chosen lines of `file`, as `[hunk,
/// line]` indexes into its hunks. Unchosen changes become context or are
/// dropped, as `git add -p` does when a hunk is edited, and hunk headers
/// are recounted.
pub fn partial_patch(file: &DiffFile, chosen: &[(usize, usize)], dir: Direction) -> Result<String> {
    if file.binary {
        return Err(Error::Invalid(
            "Binary files can only be staged whole.".into(),
        ));
    }
    // Taking lines back out works on the new path alone and leaves the
    // rename; staging part of one would have to split it.
    let renamed = file.status == 'R' || file.status == 'C';
    if renamed && dir == Direction::Forward {
        return Err(Error::Invalid(
            "Renamed files can only be staged whole.".into(),
        ));
    }
    if file.status == 'T' {
        return Err(Error::Invalid(
            "A file whose type changed can only be staged or discarded whole.".into(),
        ));
    }
    let picked = |h: usize, l: usize| chosen.contains(&(h, l));
    let total_changes: usize = file
        .hunks
        .iter()
        .map(|h| h.lines.iter().filter(|l| l.k == '+' || l.k == '-').count())
        .sum();
    let chosen_changes = chosen
        .iter()
        .filter(|(h, l)| {
            file.hunks
                .get(*h)
                .and_then(|h| h.lines.get(*l))
                .is_some_and(|l| l.k == '+' || l.k == '-')
        })
        .count();
    if chosen_changes == 0 {
        return Err(Error::Invalid("Nothing selected.".into()));
    }
    let whole = chosen_changes == total_changes && !file.truncated && !renamed;
    let new_or_gone = file.status == 'A' || file.status == 'D';
    if !whole && new_or_gone && dir == Direction::Reverse {
        return Err(Error::Invalid(
            "Added or deleted files can only be unstaged or discarded whole.".into(),
        ));
    }
    let mut out = String::new();
    // The header: whole selections keep git's (a new or deleted file stays
    // one), and so does part of a new file being staged, which creates it
    // with only the chosen lines. Anything else becomes a plain change to
    // the same path.
    if whole || (file.status == 'A' && dir == Direction::Forward) {
        for h in &file.header {
            if !h.starts_with("index ") {
                out.push_str(h);
                out.push('\n');
            }
        }
    } else {
        let a = quote_path("a/", &file.path);
        let b = quote_path("b/", &file.path);
        out.push_str(&format!("diff --git {a} {b}\n"));
        let tab = if file.path.contains(' ') && !a.starts_with('"') {
            "\t"
        } else {
            ""
        };
        out.push_str(&format!("--- {a}{tab}\n+++ {b}{tab}\n"));
    }
    let mut delta: i64 = 0;
    for (hi, h) in file.hunks.iter().enumerate() {
        if !h
            .lines
            .iter()
            .enumerate()
            .any(|(li, l)| (l.k == '+' || l.k == '-') && picked(hi, li))
        {
            continue;
        }
        let mut body = String::new();
        let (mut old_n, mut new_n) = (0u32, 0u32);
        let mut kept_prev = false;
        for (li, l) in h.lines.iter().enumerate() {
            let chosen = picked(hi, li);
            let k = match (l.k, dir, chosen) {
                (' ', _, _) => Some(' '),
                ('+' | '-', _, true) => Some(l.k),
                ('-', Direction::Forward, false) => Some(' '),
                ('+', Direction::Forward, false) => None,
                ('+', Direction::Reverse, false) => Some(' '),
                ('-', Direction::Reverse, false) => None,
                ('\\', _, _) => {
                    if kept_prev {
                        body.push('\\');
                        body.push_str(&l.t);
                        body.push('\n');
                    }
                    continue;
                }
                _ => None,
            };
            kept_prev = k.is_some();
            let Some(k) = k else { continue };
            match k {
                ' ' => {
                    old_n += 1;
                    new_n += 1;
                }
                '-' => old_n += 1,
                _ => new_n += 1,
            }
            body.push(k);
            body.push_str(&l.t);
            body.push('\n');
        }
        let (old_start, new_start) = match dir {
            Direction::Forward => {
                let ns = i64::from(h.old_start) + delta;
                (h.old_start, start_for(ns, new_n))
            }
            Direction::Reverse => {
                let os = i64::from(h.new_start) - delta;
                (start_for(os, old_n), h.new_start)
            }
        };
        delta += i64::from(new_n) - i64::from(old_n);
        out.push_str(&format!(
            "@@ -{old_start},{old_n} +{new_start},{new_n} @@\n"
        ));
        out.push_str(&body);
    }
    Ok(out)
}

/// A path as git writes it in patch headers: C-quoted when it holds a
/// quote, backslash or control character.
fn quote_path(prefix: &str, path: &str) -> String {
    let needs = path
        .chars()
        .any(|c| c == '"' || c == '\\' || c.is_control());
    if !needs {
        return format!("{prefix}{path}");
    }
    let mut out = String::from("\"");
    out.push_str(prefix);
    for c in path.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\{:03o}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn start_for(start: i64, len: u32) -> u32 {
    // A side with no lines names the line before it, and never below 0.
    let s = if len == 0 { start.max(0) } else { start.max(1) };
    u32::try_from(s).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW_AND_PATCH: &[u8] = b":100644 100644 587be6b 587be6b R100\0b.bin\0c.bin\0\
:100644 100644 de98044 0000000 M\0sp ace.txt\0\0\
diff --git a/b.bin b/c.bin\nsimilarity index 100%\nrename from b.bin\nrename to c.bin\n\
diff --git a/sp ace.txt b/sp ace.txt\nindex de98044..f8f7a32 100644\n--- a/sp ace.txt\t\n+++ b/sp ace.txt\t\n\
@@ -1,3 +1,4 @@\n a\n-b\n+B\n c\n+d\n\\ No newline at end of file\n";

    #[test]
    fn raw_paths_and_patches_pair_up() {
        let files = parse_diff(RAW_AND_PATCH).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].status, 'R');
        assert_eq!(files[0].orig.as_deref(), Some("b.bin"));
        assert_eq!(files[0].path, "c.bin");
        assert!(files[0].hunks.is_empty());
        let f = &files[1];
        assert_eq!(f.path, "sp ace.txt");
        assert_eq!(f.hunks.len(), 1);
        let h = &f.hunks[0];
        assert_eq!(
            (h.old_start, h.old_lines, h.new_start, h.new_lines),
            (1, 3, 1, 4)
        );
        let kinds: String = h.lines.iter().map(|l| l.k).collect();
        assert_eq!(kinds, " -+ +\\");
        assert_eq!(h.lines[2].n, Some(2));
        assert_eq!(h.lines[1].o, Some(2));
        assert_eq!(h.lines[4].n, Some(4));
    }

    /// git before 2.51 lists a file in the raw part even when ignoring
    /// whitespace leaves it no patch.
    #[test]
    fn patches_pair_with_files_by_path_not_by_position() {
        let out = b":100644 100644 aaaaaaa 0000000 M\0a.txt\0\
:100644 100644 bbbbbbb 0000000 M\0sp ace.txt\0\
:100644 100644 ccccccc ddddddd R090\0old.txt\0new.txt\0\
:100644 000000 eeeeeee 0000000 D\0q\"uote.txt\0\
:000000 100644 0000000 e69de29 A\0empty \"one\".txt\0\0\
diff --git a/sp ace.txt b/sp ace.txt\nindex bbbbbbb..1111111 100644\n--- a/sp ace.txt\t\n+++ b/sp ace.txt\t\n@@ -1 +1 @@\n-x\n+y\n\
diff --git a/old.txt b/new.txt\nsimilarity index 90%\nrename from old.txt\nrename to new.txt\nindex ccccccc..ddddddd 100644\n--- a/old.txt\n+++ b/new.txt\n@@ -1 +1 @@\n-1\n+2\n\
diff --git \"a/q\\\"uote.txt\" \"b/q\\\"uote.txt\"\ndeleted file mode 100644\nindex eeeeeee..0000000\n--- \"a/q\\\"uote.txt\"\n+++ /dev/null\n@@ -1 +0,0 @@\n-gone\n\
diff --git \"a/empty \\\"one\\\".txt\" \"b/empty \\\"one\\\".txt\"\nnew file mode 100644\nindex 0000000..e69de29\n";
        let files = parse_diff(out).unwrap();
        let first = |i: usize| -> Option<&str> {
            files[i]
                .hunks
                .first()
                .map(|h| h.lines.last().unwrap().t.as_str())
        };
        assert_eq!(files.len(), 5);
        assert!(files[0].hunks.is_empty(), "nothing but whitespace changed");
        assert_eq!(first(1), Some("y"));
        assert_eq!((files[2].path.as_str(), first(2)), ("new.txt", Some("2")));
        assert_eq!(first(3), Some("gone"));
        assert_eq!(files[4].header.len(), 3, "an empty file has a header only");
    }

    #[test]
    fn binary_files_are_marked() {
        let raw = b":000000 100644 0000000 8876 A\0raw.dat\0\0diff --git a/raw.dat b/raw.dat\nnew file mode 100644\nindex 0000000..8876\nBinary files /dev/null and b/raw.dat differ\n";
        let files = parse_diff(raw).unwrap();
        assert!(files[0].binary);
        assert_eq!(files[0].old_mode, None);
        assert_eq!(files[0].new_mode.as_deref(), Some("100644"));
    }

    fn file(lines: &[(char, &str)]) -> DiffFile {
        let mut o = 1;
        let mut n = 1;
        let mut ls = Vec::new();
        for (k, t) in lines {
            let (lo, ln) = match k {
                ' ' => {
                    o += 1;
                    n += 1;
                    (Some(o - 1), Some(n - 1))
                }
                '-' => {
                    o += 1;
                    (Some(o - 1), None)
                }
                _ => {
                    n += 1;
                    (None, Some(n - 1))
                }
            };
            ls.push(DiffLine {
                k: *k,
                o: lo,
                n: ln,
                t: t.to_string(),
            });
        }
        DiffFile {
            path: "f.txt".into(),
            orig: None,
            status: 'M',
            binary: false,
            image: false,
            old_mode: None,
            new_mode: None,
            old_size: None,
            new_size: None,
            submodule: None,
            hunks: vec![Hunk {
                header: String::new(),
                old_start: 1,
                old_lines: o - 1,
                new_start: 1,
                new_lines: n - 1,
                lines: ls,
            }],
            truncated: false,
            key: String::new(),
            header: vec![
                "diff --git a/f.txt b/f.txt".into(),
                "--- a/f.txt".into(),
                "+++ b/f.txt".into(),
            ],
            blobs: [None, None],
        }
    }

    #[test]
    fn staging_one_of_two_changes_keeps_the_other_out() {
        let f = file(&[(' ', "a"), ('-', "b"), ('+', "B"), (' ', "c"), ('+', "d")]);
        // Stage only the new line `d`.
        let p = partial_patch(&f, &[(0, 4)], Direction::Forward).unwrap();
        assert_eq!(
            p,
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,4 @@\n a\n b\n c\n+d\n"
        );
    }

    #[test]
    fn unstaging_one_line_keeps_the_rest_as_context() {
        let f = file(&[(' ', "a"), ('-', "b"), ('+', "B"), (' ', "c"), ('+', "d")]);
        // Unstage only `+B`: reversed, `-b` drops and `+d` becomes context.
        let p = partial_patch(&f, &[(0, 2)], Direction::Reverse).unwrap();
        assert_eq!(
            p,
            "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1,3 +1,4 @@\n a\n+B\n c\n d\n"
        );
    }

    #[test]
    fn nothing_chosen_is_refused() {
        let f = file(&[(' ', "a"), ('+', "b")]);
        assert!(partial_patch(&f, &[(0, 0)], Direction::Forward).is_err());
    }

    #[test]
    fn keys_change_with_the_text() {
        assert_ne!(fnv("a"), fnv("b"));
        assert_eq!(fnv("same"), fnv("same"));
    }
}
