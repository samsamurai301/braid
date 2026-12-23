//! Whether a merge, rebase, cherry-pick or revert would conflict, worked
//! out with `git merge-tree`: no ref, index or file changes. A series of
//! commits is replayed one by one the way git would do it, each on the
//! result of the one before, up to the first that conflicts.

use serde::Serialize;

use crate::run::Exec;
use crate::{Error, Repo, Result, split_z};

/// The most commits a prediction replays; a longer series says how far it
/// looked.
const MAX: usize = 100;

/// What to foresee.
#[derive(Debug, Clone, Default)]
pub struct Ask<'a> {
    /// `merge`, `rebase`, `cherry-pick` or `revert`.
    pub op: &'a str,
    /// What's merged, picked or reverted, or what a rebase lands on; a
    /// rebase without one starts from the first commit.
    pub rev: Option<&'a str>,
    /// Several commits to pick or revert, in any order; for a rebase, the
    /// ones its plan keeps, in the plan's order.
    pub revs: &'a [String],
    /// The parent whose side is kept, for the merges among them.
    pub mainline: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prediction {
    /// This git can predict (`merge-tree --merge-base`, git 2.40 or later).
    pub supported: bool,
    pub clean: bool,
    pub conflicts: Vec<String>,
    /// The commit that conflicts, when several are replayed.
    pub at: Option<Stop>,
    /// How many commits it replays, and how many of them were tried.
    pub total: usize,
    pub checked: usize,
}

/// The commit a series stops at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stop {
    pub sha: String,
    pub subject: String,
    /// 1 for the first.
    pub step: usize,
}

/// One commit to replay.
struct Step {
    sha: String,
    parents: Vec<String>,
    subject: String,
}

enum Merged {
    Clean(String),
    Conflicts(Vec<String>),
    /// This git can't tell.
    Unknown,
}

impl Repo {
    pub fn predict(&self, ask: &Ask<'_>) -> Result<Prediction> {
        let mut found = Prediction {
            supported: true,
            clean: true,
            conflicts: Vec::new(),
            at: None,
            total: 0,
            checked: 0,
        };
        let (mut on, steps) = match ask.op {
            "merge" => {
                let theirs = self.commit_sha(ask.rev.unwrap_or_default())?;
                match self.merge_trees(None, &self.commit_sha("HEAD")?, &theirs)? {
                    Merged::Clean(_) => {}
                    Merged::Conflicts(files) => {
                        found.clean = false;
                        found.conflicts = files;
                    }
                    Merged::Unknown => {
                        found.supported = false;
                        found.clean = false;
                    }
                }
                return Ok(found);
            }
            "rebase" => {
                let onto = match ask.rev {
                    Some(o) => self.commit_sha(o)?,
                    None => self.empty_commit()?,
                };
                let shas = if ask.revs.is_empty() {
                    self.rebased(ask.rev.map(|_| onto.as_str()))?
                } else {
                    ask.revs
                        .iter()
                        .map(|r| self.commit_sha(r))
                        .collect::<Result<_>>()?
                };
                (onto, shas)
            }
            "cherry-pick" | "revert" => {
                let one = ask.rev.map(|r| vec![r.to_string()]);
                let revs = one.as_deref().unwrap_or(ask.revs);
                let shas = self.in_order(revs, ask.op == "revert")?;
                (self.commit_sha("HEAD")?, shas)
            }
            op => return Err(Error::Invalid(format!("Braid can't predict a {op}."))),
        };
        found.total = steps.len();
        for step in self.steps(&steps[..steps.len().min(MAX)])? {
            // Several commits with a mainline may have plain ones among
            // them; those have only one side.
            let side = match (step.parents.len(), ask.mainline) {
                (0 | 1, _) => 0,
                (_, Some(m)) => m.saturating_sub(1) as usize,
                (_, None) => {
                    found.supported = false;
                    found.clean = false;
                    return Ok(found);
                }
            };
            let parent = match step.parents.get(side) {
                Some(p) => p.clone(),
                None => self.empty_commit()?,
            };
            let (base, theirs) = if ask.op == "revert" {
                (&step.sha, &parent)
            } else {
                (&parent, &step.sha)
            };
            found.checked += 1;
            match self.merge_trees(Some(base), &on, theirs)? {
                Merged::Clean(tree) => {
                    if found.checked < found.total {
                        on = self.scratch_commit(&tree, Some(&on))?;
                    }
                }
                Merged::Conflicts(files) => {
                    found.clean = false;
                    found.conflicts = files;
                    if found.total > 1 {
                        found.at = Some(Stop {
                            sha: step.sha,
                            subject: step.subject,
                            step: found.checked,
                        });
                    }
                    return Ok(found);
                }
                Merged::Unknown => {
                    found.supported = false;
                    found.clean = false;
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }

    /// The commits `git rebase` replays onto `onto`, oldest first: no
    /// merges, and none whose change is there already.
    fn rebased(&self, onto: Option<&str>) -> Result<Vec<String>> {
        let range = onto.map_or_else(|| "HEAD".to_string(), |o| format!("{o}...HEAD"));
        let mut args = vec!["rev-list", "--reverse", "--topo-order", "--no-merges"];
        if onto.is_some() {
            args.extend(["--right-only", "--cherry-pick"]);
        }
        args.extend([range.as_str(), "--"]);
        let out = self.run(&args)?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect())
    }

    fn steps(&self, shas: &[String]) -> Result<Vec<Step>> {
        if shas.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec![
            "log",
            "--no-walk=unsorted",
            "-z",
            "--no-show-signature",
            "--format=%H%x1f%P%x1f%s",
        ];
        args.extend(shas.iter().map(String::as_str));
        args.push("--");
        let out = self.run(&args)?;
        split_z(&out)
            .into_iter()
            .map(|rec| {
                let mut f = rec.splitn(3, '\u{1f}');
                match (f.next(), f.next(), f.next()) {
                    (Some(sha), Some(parents), Some(subject)) => Ok(Step {
                        sha: sha.to_string(),
                        parents: parents.split_whitespace().map(str::to_string).collect(),
                        subject: subject.to_string(),
                    }),
                    _ => Err(Error::Unexpected(rec.clone())),
                }
            })
            .collect()
    }

    fn merge_trees(&self, base: Option<&str>, on: &str, theirs: &str) -> Result<Merged> {
        let base = base.map(|b| format!("--merge-base={b}"));
        let mut args = vec![
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            "-z",
        ];
        args.extend(base.as_deref());
        args.extend([on, theirs]);
        let out = self.exec(&args, Exec::default())?;
        let mut fields = split_z(&out.stdout).into_iter();
        Ok(match (out.code, fields.next()) {
            (0, Some(tree)) => Merged::Clean(tree),
            (1, Some(_)) => {
                let mut files: Vec<String> = fields.collect();
                files.dedup();
                Merged::Conflicts(files)
            }
            // An older git, without --write-tree or --merge-base.
            _ => Merged::Unknown,
        })
    }

    /// A commit nothing points at, with no files: what a first commit is
    /// compared with.
    fn empty_commit(&self) -> Result<String> {
        let empty = ["hash-object", "-t", "tree", "--stdin"];
        let nothing = Exec {
            input: Some(b""),
            ..Exec::default()
        };
        let tree = self.exec(&empty, nothing)?.check(self, &empty)?.out();
        self.scratch_commit(&tree, None)
    }

    /// A commit nothing points at, for the next step to build on. Always
    /// the same one for the same files, so asking again adds nothing.
    fn scratch_commit(&self, tree: &str, parent: Option<&str>) -> Result<String> {
        let mut args = vec!["commit-tree", tree, "-m", "Braid prediction"];
        if let Some(p) = parent {
            args.extend(["-p", p]);
        }
        let env = [
            ("GIT_AUTHOR_NAME", "Braid"),
            ("GIT_AUTHOR_EMAIL", "braid@localhost"),
            ("GIT_AUTHOR_DATE", "@0 +0000"),
            ("GIT_COMMITTER_NAME", "Braid"),
            ("GIT_COMMITTER_EMAIL", "braid@localhost"),
            ("GIT_COMMITTER_DATE", "@0 +0000"),
        ];
        let opts = Exec {
            env: &env,
            ..Exec::default()
        };
        Ok(self.exec(&args, opts)?.check(self, &args)?.out())
    }
}
