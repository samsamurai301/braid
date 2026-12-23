//! Rebase, plain and interactive. For an interactive rebase Braid writes
//! the todo list and hands it to `git rebase -i` through
//! `GIT_SEQUENCE_EDITOR`, so git does the rebase; new messages for reword
//! and squash become `exec git commit --amend` lines, so no editor opens.

use std::fmt::Write as _;

use crate::log::LogCommit;
use crate::ops::Outcome;
use crate::run::{Exec, Live};
use crate::{Error, Repo, Result, log::parse_log_records};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepAction {
    Pick,
    Reword,
    Edit,
    Squash,
    Fixup,
    Drop,
}

impl StepAction {
    pub fn parse(s: &str) -> Option<StepAction> {
        Some(match s {
            "pick" => StepAction::Pick,
            "reword" => StepAction::Reword,
            "edit" => StepAction::Edit,
            "squash" => StepAction::Squash,
            "fixup" => StepAction::Fixup,
            "drop" => StepAction::Drop,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub sha: String,
    pub action: StepAction,
    /// A new message, for reword and squash.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct RebaseOpts {
    /// Rebase onto this; None with `root` rebases from the first commit.
    pub onto: Option<String>,
    pub root: bool,
    /// The interactive plan; None for a plain rebase.
    pub steps: Option<Vec<Step>>,
    pub autostash: bool,
    pub update_refs: bool,
    pub autosquash: bool,
}

const FORMAT: &str = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s%x1f%D";

impl Repo {
    /// The commits a rebase onto `onto` would replay, oldest first; merges
    /// are left out, as `git rebase` leaves them out.
    pub fn rebase_plan(&self, onto: Option<&str>) -> Result<(String, Vec<LogCommit>)> {
        let head = self.commit_sha("HEAD")?;
        let (base, range) = match onto {
            Some(o) => {
                let sha = self.commit_sha(o)?;
                let range = format!("{sha}..{head}");
                (sha, range)
            }
            None => (String::new(), head.clone()),
        };
        let out = self.run(&[
            "log",
            "-z",
            "--reverse",
            "--topo-order",
            "--no-merges",
            "--decorate=full",
            "--no-notes",
            FORMAT,
            &range,
            "--",
        ])?;
        Ok((base, parse_log_records(&out)))
    }

    /// Whether replaying the plan just as it is would change the branch:
    /// `onto` isn't behind its commits already, or there are merges among
    /// them, which a rebase leaves out.
    pub fn rebase_moves(&self, onto: Option<&str>) -> Result<bool> {
        let range = match onto {
            Some(o) if !self.is_ancestor(o, "HEAD")? => return Ok(true),
            Some(o) => format!("{}..HEAD", self.commit_sha(o)?),
            None => "HEAD".to_string(),
        };
        let merges = self.run(&["rev-list", "--merges", "--max-count=1", &range, "--"])?;
        Ok(!merges.is_empty())
    }

    pub fn rebase(&self, opts: &RebaseOpts, live: Live<'_>) -> Result<Outcome> {
        if self.op_state()?.is_some() {
            return Err(Error::Invalid(
                "Finish or abort the operation in progress first.".into(),
            ));
        }
        let onto = match (&opts.onto, opts.root) {
            (Some(o), _) => Some(self.commit_sha(o)?),
            (None, true) => None,
            (None, false) => return Err(Error::Invalid("Choose what to rebase onto.".into())),
        };
        // The person chose, so git's own `rebase.updateRefs` doesn't.
        let mut args: Vec<String> = if opts.update_refs {
            vec!["rebase".into(), "--update-refs".into()]
        } else {
            vec![
                "-c".into(),
                "rebase.updateRefs=false".into(),
                "rebase".into(),
            ]
        };
        if opts.autostash {
            args.push("--autostash".into());
        }
        let mut env: Vec<(&str, String)> = Vec::new();
        let interactive = opts.steps.is_some() || opts.autosquash;
        if interactive {
            args.push("-i".into());
        }
        if let Some(steps) = &opts.steps {
            let (_, plan) = self.rebase_plan(onto.as_deref())?;
            let branches = if opts.update_refs {
                self.branches_in_head()?
            } else {
                Vec::new()
            };
            let todo = self.write_todo(steps, &plan, &branches)?;
            env.push(("GIT_SEQUENCE_EDITOR", format!("cp {}", sh_quote(&todo))));
        } else if opts.autosquash {
            args.push("--autosquash".into());
            env.push(("GIT_SEQUENCE_EDITOR", "true".into()));
        }
        match &onto {
            Some(o) => {
                args.push("--end-of-options".into());
                args.push(o.clone());
            }
            None => args.push("--root".into()),
        }
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut all_env: Vec<(&str, &str)> = vec![("GIT_EDITOR", "true")];
        all_env.extend(env.iter().map(|(k, v)| (*k, v.as_str())));
        let out = self.exec(
            &argv,
            Exec {
                input: None,
                env: &all_env,
                live,
            },
        )?;
        self.settle_rebase(out, &argv)
    }

    fn settle_rebase(&self, out: crate::run::Output, args: &[&str]) -> Result<Outcome> {
        if out.cancelled {
            return Err(Error::Cancelled);
        }
        let op = self.op_state()?;
        let conflicts: Vec<String> = self
            .status()?
            .files
            .into_iter()
            .filter(|f| f.conflict.is_some())
            .map(|f| f.path)
            .collect();
        // Stopped on purpose (edit) or on conflicts: not an error.
        if out.code != 0 && op.is_none() {
            return Err(Error::Failed {
                repo: self.root().to_path_buf(),
                args: args.join(" "),
                stderr: out.text.trim().to_string(),
            });
        }
        Ok(Outcome {
            ok: op.is_none(),
            output: out.text,
            conflicts,
            sha: self.head()?.sha,
        })
    }

    /// Writes the todo list and message files under the git directory and
    /// returns the todo's path. `branches` (full ref, SHA) move along: git
    /// only does what the list says, so each gets an `update-ref` line
    /// after the commit its own commit ends up in, folded ones included; a
    /// branch on a dropped commit moves to the one before.
    fn write_todo(
        &self,
        steps: &[Step],
        plan: &[LogCommit],
        branches: &[(String, String)],
    ) -> Result<String> {
        if steps.is_empty() {
            return Err(Error::Invalid("The plan is empty.".into()));
        }
        let first = steps
            .iter()
            .find(|s| s.action != StepAction::Drop)
            .map(|s| s.action);
        if matches!(first, Some(StepAction::Squash | StepAction::Fixup)) {
            return Err(Error::Invalid(
                "The first commit can't be squashed or fixed up: there is nothing before it."
                    .into(),
            ));
        }
        let dir = self.git_dir()?.join("braid-rebase");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| Error::Invalid(e.to_string()))?;
        let mut todo = String::new();
        let mut follow: Vec<&str> = Vec::new();
        let settle = |todo: &mut String, follow: &mut Vec<&str>| {
            for r in follow.drain(..) {
                let _ = writeln!(todo, "update-ref {r}");
            }
        };
        for (i, step) in steps.iter().enumerate() {
            let Some(commit) = plan
                .iter()
                .find(|c| c.sha.starts_with(&step.sha) && step.sha.len() >= 7)
            else {
                return Err(Error::Invalid(format!(
                    "{} isn't one of the commits this rebase replays.",
                    step.sha
                )));
            };
            if matches!(
                step.action,
                StepAction::Pick | StepAction::Reword | StepAction::Edit
            ) {
                settle(&mut todo, &mut follow);
            }
            follow.extend(
                branches
                    .iter()
                    .filter(|(_, sha)| *sha == commit.sha)
                    .map(|(r, _)| r.as_str()),
            );
            let word = match step.action {
                StepAction::Pick | StepAction::Reword => "pick",
                StepAction::Edit => "edit",
                StepAction::Squash => "squash",
                StepAction::Fixup => "fixup",
                StepAction::Drop => "drop",
            };
            let _ = writeln!(
                todo,
                "{word} {} {}",
                commit.sha,
                commit.subject.replace('\n', " ")
            );
            let message = step
                .message
                .as_deref()
                .map(str::trim)
                .filter(|m| !m.is_empty());
            if let (Some(m), StepAction::Reword | StepAction::Squash) = (message, step.action) {
                let file = dir.join(format!("message-{i}"));
                std::fs::write(&file, format!("{m}\n"))
                    .map_err(|e| Error::Invalid(e.to_string()))?;
                let path = file.display().to_string();
                let _ = writeln!(
                    todo,
                    "exec git commit --amend --no-verify --allow-empty --cleanup=whitespace -F {}",
                    sh_quote(&path)
                );
            }
        }
        settle(&mut todo, &mut follow);
        let path = dir.join("todo");
        std::fs::write(&path, todo).map_err(|e| Error::Invalid(e.to_string()))?;
        Ok(path.display().to_string())
    }
}

/// Quotes a string for `sh`.
fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(sh_quote("/a b/it's"), "'/a b/it'\\''s'");
    }

    #[test]
    fn actions_parse() {
        assert_eq!(StepAction::parse("fixup"), Some(StepAction::Fixup));
        assert_eq!(StepAction::parse("nope"), None);
    }
}
