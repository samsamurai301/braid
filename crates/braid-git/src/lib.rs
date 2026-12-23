//! Braid's git reads and writes, through the git CLI (ADR-011), and the git
//! client built on them (ADR-013).
//!
//! Every read uses `-z` output where git has it, so paths with spaces,
//! quotes or newlines parse correctly, and `GIT_OPTIONAL_LOCKS=0` with
//! `diff.autoRefreshIndex` off, so the daemon never takes the index lock
//! from under a person or an agent.
//! Writes run through [`run::Live`] so their output can be shown as it
//! arrives and they can be cancelled.

pub mod diff;
pub mod extra;
mod find;
pub mod flow;
mod history;
pub mod ignore;
mod index;
pub mod lanes;
pub mod lfs;
pub mod log;
pub mod message;
pub mod ops;
pub mod overlap;
mod parse;
pub mod patch;
pub mod predict;
pub mod rebase;
pub mod refs;
pub mod remote;
pub mod run;
pub mod show;
pub mod stash;
pub mod status;
pub mod submodule;
pub mod version;
pub mod work;
mod worktree;

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub use history::{
    AddedLines, BlameLine, CommitMeta, EMPTY_TREE, LiveCommit, NOT_COMMITTED, parse_added,
    parse_blame, unquote_c,
};
pub use parse::{NumstatEntry, parse_numstat};
pub use worktree::{WorktreeEntry, parse_status, parse_worktrees};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("can't run git: {0}. Is git installed?")]
    Spawn(#[source] std::io::Error),
    #[error("`git {args}` failed in {repo}: {stderr}")]
    Failed {
        repo: PathBuf,
        args: String,
        stderr: String,
    },
    #[error("{0} is not a git repo")]
    NotARepo(PathBuf),
    #[error("git printed something Braid can't read: {0}")]
    Unexpected(String),
    /// A request Braid refuses before running git: the message says why,
    /// in words for the person.
    #[error("{0}")]
    Invalid(String),
    /// The file changed since the selection was made.
    #[error("The file changed since you looked at it. Look again, then choose the lines.")]
    Stale,
    /// Branches whose commits no other branch has, with how many: deleting
    /// them would lose work, so Braid deletes nothing unless told to.
    #[error("{}. Nothing was deleted.", unmerged(.0))]
    Unmerged(Vec<(String, usize)>),
    /// A checkout would write over local changes to these files, and leaves
    /// all as it was. Stashing them around it helps.
    #[error("Your changes to {} would be overwritten. Commit or stash them first.", files(.0))]
    InTheWay(Vec<String>),
    /// The same for files git doesn't have; stashing doesn't help, since
    /// they couldn't be put back over the branch's own.
    #[error("There is a {} on the other side too, and yours isn't in git: checking it out would overwrite yours. Move it, delete it or commit it first.", files(.0))]
    Untracked(Vec<String>),
    #[error("Cancelled.")]
    Cancelled,
}

/// "a.ts", "a.ts and b.ts", "a.ts, b.ts and 3 more files".
fn files(paths: &[String]) -> String {
    match paths {
        [] => "some files".into(),
        [a] => a.clone(),
        [a, b] => format!("{a} and {b}"),
        [a, b, more @ ..] => {
            let s = if more.len() == 1 { "" } else { "s" };
            format!("{a}, {b} and {} more file{s}", more.len())
        }
    }
}

fn unmerged(branches: &[(String, usize)]) -> String {
    let each: Vec<String> = branches
        .iter()
        .map(|(name, n)| format!("{name} has {n} commit{}", if *n == 1 { "" } else { "s" }))
        .collect();
    format!("{} that no other branch has", each.join(", "))
}

pub type Result<T> = std::result::Result<T, Error>;

/// A file in the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Repo-relative path with `/` separators.
    pub path: String,
    /// False for untracked files that aren't ignored.
    pub tracked: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Head {
    /// None when HEAD is detached.
    pub branch: Option<String>,
    /// None in a repo with no commits yet.
    pub sha: Option<String>,
}

/// Lines added and removed for one path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LineChange {
    pub added: u64,
    pub removed: u64,
    /// Binary files report no line counts.
    pub binary: bool,
}

impl LineChange {
    pub fn lines(&self) -> u64 {
        self.added + self.removed
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub from: String,
    pub to: String,
    /// Git's similarity score, 0–100.
    pub similarity: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub author: String,
    /// Unix seconds.
    pub time: i64,
    pub subject: String,
}

static COMMANDS: AtomicU64 = AtomicU64::new(0);

/// How many git commands this process has run. Each is a process of its own,
/// so what an answer takes is mostly how many it needs: the budgets watch it.
pub fn commands_run() -> u64 {
    COMMANDS.load(Ordering::Relaxed)
}

/// One git repository, read through the CLI.
#[derive(Debug, Clone)]
pub struct Repo {
    root: PathBuf,
    /// Commits asked for by SHA before, and their parents: what a SHA names
    /// doesn't change, and asking git takes a process each time.
    known: Arc<Mutex<HashMap<String, String>>>,
}

impl Repo {
    /// Opens the repo whose top level is `path`.
    pub fn open(path: &Path) -> Result<Self> {
        let probe = Self::at(path);
        match probe.run(&["rev-parse", "--show-toplevel"]) {
            Ok(out) => {
                let top = String::from_utf8_lossy(&out).trim().to_string();
                Ok(Self::at(Path::new(&top)))
            }
            Err(Error::Failed { .. }) => Err(Error::NotARepo(path.to_path_buf())),
            Err(e) => Err(e),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// A handle on `path` without checking it is a repo, for commands
    /// that make one (`clone`, `init`).
    pub(crate) fn at(path: &Path) -> Self {
        Self {
            root: path.to_path_buf(),
            known: Arc::default(),
        }
    }

    /// Tracked files (still on disk or not) and untracked files that aren't
    /// ignored, sorted by path.
    pub fn list_files(&self) -> Result<Vec<FileEntry>> {
        let tracked = self.run(&["ls-files", "-z", "--cached"])?;
        let untracked = self.run(&["ls-files", "-z", "--others", "--exclude-standard"])?;
        let mut seen = HashSet::new();
        let mut files = Vec::new();
        for (bytes, is_tracked) in [(tracked, true), (untracked, false)] {
            for path in split_z(&bytes) {
                if seen.insert(path.clone()) {
                    files.push(FileEntry {
                        path,
                        tracked: is_tracked,
                    });
                }
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    pub fn head(&self) -> Result<Head> {
        // Both in one go, unless there's no commit yet.
        if let Some(out) = self.run_ok(&["rev-parse", "HEAD", "--symbolic-full-name", "HEAD"])? {
            let text = String::from_utf8_lossy(&out);
            if let Some((sha, name)) = text.trim().split_once('\n') {
                return Ok(Head {
                    branch: name.strip_prefix("refs/heads/").map(str::to_string),
                    sha: Some(sha.to_string()),
                });
            }
        }
        let branch = self
            .run_ok(&["symbolic-ref", "-q", "--short", "HEAD"])?
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|b| !b.is_empty());
        let sha = self
            .run_ok(&["rev-parse", "-q", "--verify", "HEAD"])?
            .map(|s| String::from_utf8_lossy(&s).trim().to_string())
            .filter(|s| !s.is_empty());
        Ok(Head { branch, sha })
    }

    /// The branch the repo integrates into: `origin/HEAD` if set, else
    /// the first of `main`, `master`, `trunk` and `develop` that exists,
    /// else the current branch.
    pub fn default_branch(&self) -> Result<Option<String>> {
        if let Some(out) =
            self.run_ok(&["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"])?
        {
            let name = String::from_utf8_lossy(&out).trim().to_string();
            if let Some(branch) = name.strip_prefix("origin/") {
                return Ok(Some(branch.to_string()));
            }
        }
        for candidate in ["main", "master", "trunk", "develop"] {
            let r = format!("refs/heads/{candidate}");
            if self.run_ok(&["show-ref", "--verify", "-q", &r])?.is_some() {
                return Ok(Some(candidate.to_string()));
            }
        }
        Ok(self.head()?.branch)
    }

    /// Lines changed per path in commits since `since` (any date git
    /// understands, e.g. `24 hours ago`) plus uncommitted changes to tracked
    /// files. Untracked files aren't included; callers count them as new.
    /// Renames are reported under the new path.
    pub fn changes_since(&self, since: &str) -> Result<HashMap<String, LineChange>> {
        let mut out: HashMap<String, LineChange> = HashMap::new();
        if self.head()?.sha.is_none() {
            return Ok(out);
        }
        let since_arg = format!("--since={since}");
        let committed = self.run(&["log", "--numstat", "-z", "-M", "--format=", &since_arg])?;
        let mut add = |entries: Vec<NumstatEntry>| {
            for e in entries {
                let slot = out.entry(e.path).or_default();
                slot.added += e.change.added;
                slot.removed += e.change.removed;
                slot.binary |= e.change.binary;
            }
        };
        add(parse_numstat(&committed)?);
        let uncommitted = self.run(&["diff", "--numstat", "-z", "-M", "HEAD"])?;
        add(parse_numstat(&uncommitted)?);
        Ok(out)
    }

    /// Renames between two revisions, by git's rename detection at 50%
    /// similarity or more.
    pub fn renames(&self, from: &str, to: &str) -> Result<Vec<Rename>> {
        let out = self.run(&["diff", "-z", "--name-status", "-M50%", from, to])?;
        parse::parse_renames(&out)
    }

    /// The newest `limit` commits touching `path`.
    pub fn log_path(&self, path: &str, limit: usize) -> Result<Vec<Commit>> {
        if self.head()?.sha.is_none() {
            return Ok(Vec::new());
        }
        let n = format!("-n{limit}");
        let out = self.run(&[
            "log",
            &n,
            "-z",
            "--format=%H%x1f%an%x1f%at%x1f%s",
            "--",
            path,
        ])?;
        parse::parse_log(&out)
    }

    /// The content of `path` at `rev`, or None if it doesn't exist there.
    pub fn show_file(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>> {
        let spec = format!("{rev}:{path}");
        self.run_ok(&["cat-file", "blob", &spec])
    }

    /// Whether `path` exists at `rev`; false when `rev` doesn't resolve.
    pub fn exists_at(&self, rev: &str, path: &str) -> Result<bool> {
        let spec = format!("{rev}:{path}");
        Ok(self.run_ok(&["cat-file", "-e", &spec])?.is_some())
    }

    /// Every file path in the tree at `rev`, or None when `rev` doesn't
    /// resolve (a repo with no commits yet).
    pub fn tree_paths(&self, rev: &str) -> Result<Option<HashSet<String>>> {
        let Some(out) = self.run_ok(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", rev])?
        else {
            return Ok(None);
        };
        Ok(Some(split_z(&out).into_iter().collect()))
    }

    /// Which of `paths` git ignores.
    pub fn ignored(&self, paths: &[String]) -> Result<HashSet<String>> {
        if paths.is_empty() {
            return Ok(HashSet::new());
        }
        let mut input = Vec::new();
        for p in paths {
            input.extend_from_slice(p.as_bytes());
            input.push(0);
        }
        // Exit code 1 means "none ignored".
        let out = self.run_with_input(&["check-ignore", "-z", "--stdin"], &input, &[0, 1])?;
        Ok(split_z(&out).into_iter().collect())
    }

    /// A write: git as the person's shell starts it, for the hooks it runs.
    fn command(&self, args: &[&str]) -> Command {
        self.command_of(Path::new("git"), &[], args)
    }

    /// A read, which runs no hooks. `git diff` writes the index whatever
    /// `GIT_OPTIONAL_LOCKS` says, unless told not to; a write isn't told,
    /// as its hooks would be too.
    fn read_command(&self, args: &[&str]) -> Command {
        self.command_of(program(), &["-c", "diff.autoRefreshIndex=false"], args)
    }

    fn command_of(&self, git: &Path, config: &[&str], args: &[&str]) -> Command {
        COMMANDS.fetch_add(1, Ordering::Relaxed);
        let mut cmd = Command::new(git);
        cmd.arg("-C")
            .arg(&self.root)
            .args(config)
            .args(args)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if names_paths(args) {
            cmd.env("GIT_LITERAL_PATHSPECS", "1");
        }
        cmd
    }

    /// Runs git and returns stdout; any non-zero exit is an error.
    fn run(&self, args: &[&str]) -> Result<Vec<u8>> {
        self.run_with_input(args, &[], &[0])
    }

    /// Runs git; exit 0 gives stdout, any other exit gives None.
    fn run_ok(&self, args: &[&str]) -> Result<Option<Vec<u8>>> {
        let out = self.read_command(args).output().map_err(Error::Spawn)?;
        Ok(out.status.success().then_some(out.stdout))
    }

    fn run_with_input(&self, args: &[&str], input: &[u8], ok_codes: &[i32]) -> Result<Vec<u8>> {
        self.run_env(args, input, ok_codes, &[])
    }

    fn run_env(
        &self,
        args: &[&str],
        input: &[u8],
        ok_codes: &[i32],
        env: &[(&'static str, std::ffi::OsString)],
    ) -> Result<Vec<u8>> {
        let mut cmd = self.read_command(args);
        cmd.envs(env.iter().map(|(k, v)| (k, v)));
        if !input.is_empty() {
            cmd.stdin(Stdio::piped());
        }
        let mut child = cmd.spawn().map_err(Error::Spawn)?;
        // Feed stdin from a thread: git may fill its stdout pipe before it
        // has read all of its input.
        let writer = child.stdin.take().map(|mut stdin| {
            let input = input.to_vec();
            std::thread::spawn(move || stdin.write_all(&input))
        });
        let out = child.wait_with_output().map_err(Error::Spawn)?;
        if let Some(writer) = writer {
            match writer.join() {
                Ok(result) => result.map_err(Error::Spawn)?,
                Err(_) => return Err(Error::Unexpected("stdin writer panicked".into())),
            }
        }
        let code = out.status.code().unwrap_or(-1);
        if ok_codes.contains(&code) {
            Ok(out.stdout)
        } else {
            Err(Error::Failed {
                repo: self.root.clone(),
                args: args.join(" "),
                stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            })
        }
    }
}

/// The git to start for reads. On macOS `/usr/bin/git` is a launcher that
/// looks up the real one each time, which takes as long as git itself does
/// for a small read; so ask it once where that is.
fn program() -> &'static Path {
    static REAL: OnceLock<Option<PathBuf>> = OnceLock::new();
    REAL.get_or_init(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let path = std::env::var_os("PATH")?;
        let found = std::env::split_paths(&path)
            .map(|d| d.join("git"))
            .find(|p| p.is_file())?;
        if found != Path::new("/usr/bin/git") {
            return None;
        }
        let out = Command::new(&found).arg("--exec-path").output().ok()?;
        let dir = String::from_utf8(out.stdout).ok()?;
        Some(Path::new(dir.trim()).join("git"))
    })
    .as_deref()
    // It moves when Xcode is updated or removed under a running daemon.
    .filter(|p| p.is_file())
    .unwrap_or(Path::new("git"))
}

/// Whether git is given paths, which are always files the person picked and
/// never patterns: `[id].ts` must not take `i.ts` along. Not said to every
/// command, because git hands it on to hooks and tools it starts, whose own
/// patterns would stop working. The log's path filter is typed, so that may
/// be a pattern; a file's history names one file.
fn names_paths(args: &[&str]) -> bool {
    let end = args.iter().position(|a| *a == "--").unwrap_or(args.len());
    let (opts, paths) = args.split_at(end);
    let typed = opts.contains(&"log") && !opts.contains(&"--follow");
    (paths.len() > 1 || opts.iter().any(|a| a.starts_with("--pathspec-from-file")))
        && !opts
            .iter()
            .any(|a| matches!(*a, "clone" | "lfs" | "submodule"))
        && !typed
}

/// `rev` when it is a whole SHA, or a parent of one: always the same commit.
fn fixed(rev: &str) -> bool {
    let hex = rev.bytes().take_while(u8::is_ascii_hexdigit).count();
    let rest = &rev.as_bytes()[hex..];
    (hex == 40 || hex == 64)
        && (rest.is_empty() || (rest[0] == b'^' && rest[1..].iter().all(u8::is_ascii_digit)))
}

fn split_z(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect()
}
