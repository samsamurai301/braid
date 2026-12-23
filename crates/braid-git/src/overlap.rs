//! Whether two checkouts of a repo are changing the same code (ADR-014),
//! from cheap to certain: what each changed since they parted
//! ([`Repo::footprint`]), where those changes touch ([`shared`]), and
//! whether git could still merge them ([`trial_merge`]).
//!
//! All of it counts work that isn't committed, and none of it touches a
//! checkout, an index, a ref or the repo's object store.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;

use crate::history::{header_path, hunk_ranges};
use crate::{Error, Repo, Result, split_z};

/// A trial merge leaves uncommitted files larger than this out.
const MAX_TRIAL_BYTES: u64 = 16 << 20;

/// Lines `start..=start + len - 1`, 1-based. A length of 0 is the place
/// after line `start`.
pub type Span = (u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Change {
    /// In the version both checkouts started from.
    pub old: Span,
    /// In the checkout's file as it is now.
    pub new: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Touched {
    Lines(Vec<Change>),
    /// Created, deleted, or not text: all of it.
    Whole {
        gone: bool,
    },
}

/// What a checkout changed since a commit, by path, uncommitted and
/// untracked files included.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Footprint {
    pub files: BTreeMap<String, Touched>,
}

/// A file both checkouts changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shared {
    pub path: String,
    /// Where the two touch, in each one's own current lines; empty when
    /// they changed different places, or when it isn't about lines.
    pub a: Vec<Span>,
    pub b: Vec<Span>,
    /// They changed the same or adjoining lines, or the whole file.
    pub touching: bool,
}

impl Repo {
    /// What this checkout changed since `base`.
    pub fn footprint(&self, base: &str) -> Result<Footprint> {
        let args = [
            "-c",
            "core.quotePath=false",
            "diff",
            "-U0",
            // A person's `diff.interHunkContext` joins hunks around lines
            // nobody changed.
            "--inter-hunk-context=0",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            "--",
        ];
        let (changed, new) = both(
            || self.run(&args),
            || self.run(&["ls-files", "-z", "--others", "--exclude-standard"]),
        )?;
        let mut files = parse_changes(&changed?);
        for path in split_z(&new?) {
            // A folder that is a repo of its own.
            if !path.is_empty() && !path.ends_with('/') {
                files.insert(path, Touched::Whole { gone: false });
            }
        }
        Ok(Footprint { files })
    }
}

/// Two reads that don't need each other, at the same time.
fn both<A, B: Send>(a: impl FnOnce() -> A, b: impl FnOnce() -> B + Send) -> Result<(A, B)> {
    std::thread::scope(|s| {
        let b = s.spawn(b);
        let a = a();
        let b = b
            .join()
            .map_err(|_| Error::Unexpected("a git read panicked".into()))?;
        Ok((a, b))
    })
}

/// The files both changed, and where they touch.
pub fn shared(a: &Footprint, b: &Footprint) -> Vec<Shared> {
    let mut out = Vec::new();
    for (path, in_a) in &a.files {
        let Some(in_b) = b.files.get(path) else {
            continue;
        };
        let mut s = Shared {
            path: path.clone(),
            a: Vec::new(),
            b: Vec::new(),
            touching: true,
        };
        if let (Touched::Lines(xs), Touched::Lines(ys)) = (in_a, in_b) {
            for x in xs {
                for y in ys.iter().filter(|y| touch(x.old, y.old)) {
                    if !s.a.contains(&x.new) {
                        s.a.push(x.new);
                    }
                    if !s.b.contains(&y.new) {
                        s.b.push(y.new);
                    }
                }
            }
            s.b.sort_unstable();
            s.touching = !s.a.is_empty();
        }
        out.push(s);
    }
    out
}

/// Whether two changes meet: git can't merge changes to the same lines, or
/// to lines right next to each other.
fn touch(x: Span, y: Span) -> bool {
    let edges = |(start, len): Span| match len {
        0 => (start + 1, start + 1),
        n => (start, start + n),
    };
    let ((xs, xe), (ys, ye)) = (edges(x), edges(y));
    xs.max(ys) <= xe.min(ye)
}

/// One checkout in a trial merge.
pub struct Side<'a> {
    pub repo: &'a Repo,
    pub head: &'a str,
    pub print: &'a Footprint,
}

/// Merges two checkouts as they are now, uncommitted work in `shared`
/// files included, and returns the files git couldn't merge. None when this
/// git can't try (before 2.38), or a checkout is in the middle of a
/// conflict of its own.
///
/// Everything git writes for it goes to a folder that is deleted after.
pub fn trial_merge(a: &Side<'_>, b: &Side<'_>, shared: &[Shared]) -> Result<Option<Vec<String>>> {
    let tmp = tempfile::tempdir().map_err(Error::Spawn)?;
    let objects = tmp.path().join("objects");
    std::fs::create_dir_all(&objects).map_err(Error::Spawn)?;
    let mut own = a.repo.common_dir()?.join("objects").into_os_string();
    // The list is split at colons, unless an entry is quoted.
    if let Some(s) = own.to_str().filter(|s| s.contains([':', '"'])) {
        own = format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\"")).into();
    }
    let env = |name: &str| -> Vec<(&'static str, OsString)> {
        vec![
            ("GIT_OBJECT_DIRECTORY", objects.clone().into_os_string()),
            ("GIT_ALTERNATE_OBJECT_DIRECTORIES", own.clone()),
            ("GIT_INDEX_FILE", tmp.path().join(name).into_os_string()),
            ("GIT_AUTHOR_NAME", "Braid".into()),
            ("GIT_AUTHOR_EMAIL", "braid@localhost".into()),
            ("GIT_COMMITTER_NAME", "Braid".into()),
            ("GIT_COMMITTER_EMAIL", "braid@localhost".into()),
        ]
    };
    let (env_a, env_b) = (env("a"), env("b"));
    let (rev_a, rev_b) = both(
        || snapshot(a, shared, &env_a, &tmp.path().join("a")),
        || snapshot(b, shared, &env_b, &tmp.path().join("b")),
    )?;
    let (Some(rev_a), Some(rev_b)) = (rev_a?, rev_b?) else {
        return Ok(None);
    };
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
        &rev_a,
        &rev_b,
    ];
    match a.repo.run_env(&args, &[], &[0, 1], &env_a) {
        Ok(out) => Ok(Some(
            split_z(&out)
                .into_iter()
                .skip(1)
                .filter(|p| !p.is_empty())
                .collect(),
        )),
        Err(Error::Failed { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// A commit of the checkout as it is on disk, in the shared files: its HEAD
/// when they have nothing uncommitted.
fn snapshot(
    side: &Side<'_>,
    shared: &[Shared],
    env: &[(&'static str, OsString)],
    index: &Path,
) -> Result<Option<String>> {
    let repo = side.repo;
    let mut paths: Vec<&str> = shared.iter().map(|s| s.path.as_str()).collect();
    // A file gone from here may have been renamed, which git can follow.
    let gone = |p: &&str| {
        matches!(
            side.print.files.get(*p),
            Some(Touched::Whole { gone: true })
        )
    };
    if paths.iter().any(gone) {
        for (path, t) in &side.print.files {
            if matches!(t, Touched::Whole { gone: false }) && !paths.contains(&path.as_str()) {
                paths.push(path);
            }
        }
    }
    paths.retain(|p| {
        std::fs::symlink_metadata(repo.root().join(p)).map_or(true, |m| m.len() <= MAX_TRIAL_BYTES)
    });
    let own = repo.git_dir()?.join("index");
    if crate::index::copy(&own, index).is_err() {
        return Ok(Some(side.head.to_string()));
    }
    let mut input = Vec::new();
    for p in paths {
        input.extend_from_slice(p.as_bytes());
        input.push(0);
    }
    let staged = repo.run_env(
        &[
            "update-index",
            "--add",
            "--remove",
            "--replace",
            // Outside a sparse checkout a file isn't on disk, and isn't gone.
            "--ignore-skip-worktree-entries",
            "-z",
            "--stdin",
        ],
        &input,
        &[0],
        env,
    );
    let tree = staged.and_then(|_| repo.run_env(&["write-tree"], &[], &[0], env));
    let tree = match tree {
        Ok(t) => String::from_utf8_lossy(&t).trim().to_string(),
        // Unmerged files: it has a conflict of its own to finish first.
        Err(Error::Failed { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let args = ["commit-tree", &tree, "-p", side.head, "-m", "trial"];
    let commit = repo.run_env(&args, &[], &[0], env)?;
    Ok(Some(String::from_utf8_lossy(&commit).trim().to_string()))
}

/// Parses `diff -U0` into what each file changed.
fn parse_changes(bytes: &[u8]) -> BTreeMap<String, Touched> {
    struct File {
        header: String,
        old: Option<String>,
        new: Option<String>,
        created: bool,
        deleted: bool,
        binary: bool,
        changes: Vec<Change>,
    }
    let mut files: Vec<File> = Vec::new();
    // Content lines of the current hunk still to come: they may look like
    // headers.
    let mut left = 0u32;
    for line in bytes.split(|b| *b == b'\n') {
        if left > 0 {
            if matches!(line.first(), Some(b'+' | b'-')) {
                left -= 1;
            }
            continue;
        }
        let line = String::from_utf8_lossy(line);
        if let Some(rest) = line.strip_prefix("diff --git ") {
            files.push(File {
                header: rest.to_string(),
                old: None,
                new: None,
                created: false,
                deleted: false,
                binary: false,
                changes: Vec::new(),
            });
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if let Some(rest) = line.strip_prefix("--- ") {
            f.old = header_path(rest, "a/");
        } else if let Some(rest) = line.strip_prefix("+++ ") {
            f.new = header_path(rest, "b/");
        } else if let Some(rest) = line.strip_prefix("@@ ") {
            if let Some((old, new)) = hunk_ranges(rest) {
                f.changes.push(Change { old, new });
                left = old.1 + new.1;
            }
        } else if line.starts_with("new file mode") {
            f.created = true;
        } else if line.starts_with("deleted file mode") {
            f.deleted = true;
        } else if line.starts_with("Binary files ") {
            f.binary = true;
        }
    }
    files
        .into_iter()
        .filter_map(|f| {
            let path = f.new.or(f.old).or_else(|| same_path(&f.header))?;
            let what = if f.created || f.deleted || f.binary {
                Touched::Whole { gone: f.deleted }
            } else {
                Touched::Lines(f.changes)
            };
            Some((path, what))
        })
        .collect()
}

/// The path in `a/x b/x`, for a file without `---` and `+++` lines (binary,
/// empty, or only a new mode). Both halves name the same file: there are no
/// renames.
fn same_path(header: &str) -> Option<String> {
    let half = header.len().checked_sub(1)? / 2;
    let (a, b) = (header.get(..half)?, header.get(half + 1..)?);
    let a = header_path(a, "a/")?;
    (Some(&a) == header_path(b, "b/").as_ref()).then_some(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(changes: &[(Span, Span)]) -> Touched {
        Touched::Lines(
            changes
                .iter()
                .map(|&(old, new)| Change { old, new })
                .collect(),
        )
    }

    #[test]
    fn reads_every_kind_of_change() {
        let diff = b"diff --git a/a b.ts b/a b.ts\nindex 1..2 100644\n--- a/a b.ts\t\n+++ b/a b.ts\t\n\
@@ -3 +3,2 @@ fn\n--- looks like a header\n+++ so does this\n+@@ -1 +1 @@\n@@ -9,0 +11 @@\n+x\n\
diff --git a/new.ts b/new.ts\nnew file mode 100644\nindex 0..1\n--- /dev/null\n+++ b/new.ts\n@@ -0,0 +1 @@\n+a\n\
diff --git a/old.ts b/old.ts\ndeleted file mode 100644\nindex 1..0\n--- a/old.ts\n+++ /dev/null\n@@ -1 +0,0 @@\n-a\n\
diff --git a/logo.png b/logo.png\nindex 1..2 100644\nBinary files a/logo.png and b/logo.png differ\n\
diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n";
        let f = parse_changes(diff);
        assert_eq!(f["a b.ts"], lines(&[((3, 1), (3, 2)), ((9, 0), (11, 1))]));
        assert_eq!(f["new.ts"], Touched::Whole { gone: false });
        assert_eq!(f["old.ts"], Touched::Whole { gone: true });
        assert_eq!(f["logo.png"], Touched::Whole { gone: false });
        assert_eq!(f["run.sh"], lines(&[]));
        assert_eq!(f.len(), 5);
    }

    #[test]
    fn changes_touch_when_git_couldnt_merge_them() {
        // The same line, and the line after.
        assert!(touch((5, 1), (5, 3)));
        assert!(touch((5, 1), (6, 1)));
        assert!(!touch((5, 1), (7, 1)));
        // Lines put in at the same place, or beside a changed line.
        assert!(touch((5, 0), (5, 0)));
        assert!(touch((5, 0), (6, 1)));
        assert!(touch((5, 1), (5, 0)));
        assert!(!touch((5, 0), (8, 1)));
        assert!(!touch((5, 0), (6, 0)));
    }
}
