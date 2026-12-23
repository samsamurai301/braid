//! Changes as patch text: made from anything the client can diff, and
//! applied to the files on disk after a check.

use serde::Serialize;

use crate::diff::DiffSpec;
use crate::history::EMPTY_TREE;
use crate::parse::{NumstatEntry, parse_numstat};
use crate::run::{Exec, Live};
use crate::{Error, Repo, Result};

/// Written so that `git apply` takes it anywhere, whatever this person's
/// diff settings are.
const DIFF: [&str; 11] = [
    "diff",
    "--binary",
    "--full-index",
    "-M",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--submodule=short",
    "--src-prefix=a/",
    "--dst-prefix=b/",
    "--no-relative",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatchFile {
    pub path: String,
    /// None for binary changes.
    pub added: Option<u64>,
    pub removed: Option<u64>,
}

/// What applying a patch would do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PatchCheck {
    pub files: Vec<PatchFile>,
    /// Git's words when it doesn't fit the files here.
    pub problem: Option<String>,
    /// It doesn't fit because its changes are here already.
    pub here: bool,
}

impl Repo {
    /// The changes of `spec` as a patch, limited to `paths` if any. One
    /// commit comes with its author and message, as `git am` takes it;
    /// everything else is a plain diff. It's bytes: files needn't be UTF-8.
    pub fn patch(&self, spec: &DiffSpec, paths: &[String]) -> Result<Vec<u8>> {
        if let DiffSpec::Commit { sha, parent } = spec
            && *parent <= 1
        {
            let sha = self.commit_sha(sha)?;
            if self.resolve(&format!("{sha}^2"))?.is_none() {
                let only = format!("{sha}^!");
                let args = [
                    "format-patch",
                    "--stdout",
                    "--no-signature",
                    "--root",
                    "--binary",
                    "--full-index",
                    "-M",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--submodule=short",
                    "--src-prefix=a/",
                    "--dst-prefix=b/",
                ];
                return self.run(&with_paths(&args, &[&only], paths));
            }
        }
        let out = self.raw_diff(&DIFF, spec, paths)?;
        // The diff of a conflict has two old sides: no patch.
        if *spec == DiffSpec::Work
            && out
                .split(|b| *b == b'\n')
                .any(|l| l.starts_with(b"diff --cc "))
        {
            return Err(Error::Invalid(
                "Resolve the conflicts first: a file with conflicts makes no patch.".into(),
            ));
        }
        Ok(out)
    }

    /// What git prints for the diff of `spec` with these options.
    fn raw_diff(&self, args: &[&str], spec: &DiffSpec, paths: &[String]) -> Result<Vec<u8>> {
        let diff = |revs: &[&str]| self.run(&with_paths(args, revs, paths));
        match spec {
            DiffSpec::Commit { sha, parent } => {
                let sha = self.commit_sha(sha)?;
                diff(&[&self.parent_of(&sha, *parent)?, &sha])
            }
            DiffSpec::Range { base, sha } => {
                diff(&[&self.commit_sha(base)?, &self.commit_sha(sha)?])
            }
            DiffSpec::Index => diff(&["--cached"]),
            DiffSpec::Work => self.diff_with_untracked(args, &[], paths),
            DiffSpec::Tree { base } => {
                self.diff_with_untracked(args, &[&self.commit_sha(base)?], paths)
            }
            DiffSpec::Stash { index } => {
                let tip = self.commit_sha(&format!("stash@{{{index}}}"))?;
                let mut out = diff(&[&self.parent_of(&tip, 1)?, &tip])?;
                if let Some(untracked) = self.resolve(&format!("{tip}^3"))? {
                    out.extend(diff(&[EMPTY_TREE, &untracked])?);
                }
                Ok(out)
            }
            DiffSpec::StashWork { index } => self.stash_against_disk(*index, args, paths),
        }
    }

    /// How many lines `spec` changes in each file.
    pub fn changed_lines(&self, spec: &DiffSpec) -> Result<Vec<NumstatEntry>> {
        self.changed_lines_in(spec, &[])
    }

    pub(crate) fn changed_lines_in(
        &self,
        spec: &DiffSpec,
        paths: &[String],
    ) -> Result<Vec<NumstatEntry>> {
        let args = [
            "diff",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
            "--no-relative",
        ];
        parse_numstat(&self.raw_diff(&args, spec, paths)?)
    }

    /// Whether a patch fits the files on disk, and which it changes.
    pub fn check_patch(&self, patch: &[u8]) -> Result<PatchCheck> {
        let apply = |args: &[&str]| -> Result<crate::run::Output> {
            let mut argv = vec!["apply", "--whitespace=nowarn"];
            argv.extend(args);
            argv.push("-");
            let exec = Exec {
                input: Some(patch),
                ..Exec::default()
            };
            self.exec(&argv, exec)
        };
        let counted = apply(&["--numstat", "-z"])?;
        if !counted.ok() {
            return Err(Error::Invalid("That isn't a patch git can read.".into()));
        }
        let files = numstat(&counted.stdout);
        let fits = apply(&["--check"])?;
        let problem = (!fits.ok()).then(|| fits.text.trim().to_string());
        let here = problem.is_some() && apply(&["--check", "--reverse"])?.ok();
        Ok(PatchCheck {
            files,
            problem,
            here,
        })
    }

    /// Every path a patch touches, on either side of a rename.
    pub fn patch_paths(&self, patch: &[u8]) -> Result<Vec<String>> {
        let mut out = Vec::new();
        for way in [None, Some("--reverse")] {
            let mut args = vec!["apply", "--numstat", "-z"];
            args.extend(way);
            args.push("-");
            let list = self.run_with_input(&args, patch, &[0])?;
            out.extend(numstat(&list).into_iter().map(|f| f.path));
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Changes the files on disk as the patch says: all of it or nothing.
    pub fn apply_patch(&self, patch: &[u8], live: Live<'_>) -> Result<String> {
        let args = ["apply", "--whitespace=nowarn", "-"];
        let out = self.write(&args, Some(patch), live)?;
        Ok(out.check(self, &args)?.text)
    }
}

fn with_paths<'a>(args: &[&'a str], revs: &[&'a str], paths: &'a [String]) -> Vec<&'a str> {
    let mut argv = args.to_vec();
    argv.extend(revs);
    argv.push("--");
    argv.extend(paths.iter().map(String::as_str));
    argv
}

fn numstat(out: &[u8]) -> Vec<PatchFile> {
    out.split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .filter_map(|r| {
            let text = String::from_utf8_lossy(r).into_owned();
            let mut p = text.splitn(3, '\t');
            let (added, removed) = (p.next()?.parse().ok(), p.next()?.parse().ok());
            Some(PatchFile {
                path: p.next()?.to_string(),
                added,
                removed,
            })
        })
        .collect()
}
