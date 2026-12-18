//! Git Flow on plain git (G6): no `git-flow` binary, the same config keys
//! git-flow uses, so a repo set up with either works with both.
//!
//! Finishing is a list of steps, each skipped when it's already done, so
//! after a merge stops on conflicts the person resolves it and finishes
//! again.

use serde::Serialize;

use crate::ops::{FastForward, Outcome};
use crate::run::Live;
use crate::{Error, Repo, Result};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Prefixes {
    pub feature: String,
    pub release: String,
    pub hotfix: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FlowBranch {
    /// `feature`, `release` or `hotfix`.
    pub kind: String,
    pub name: String,
    pub branch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Flow {
    pub initialized: bool,
    pub main: String,
    pub develop: String,
    pub prefixes: Prefixes,
    pub version_tag: String,
    pub active: Vec<FlowBranch>,
}

/// What `flow_init` writes.
#[derive(Debug, Clone)]
pub struct FlowSetup {
    pub main: String,
    pub develop: String,
    pub feature: String,
    pub release: String,
    pub hotfix: String,
    pub version_tag: String,
}

impl Repo {
    pub fn flow(&self) -> Result<Flow> {
        let get = |k: &str| -> Result<Option<String>> {
            Ok(self
                .config(&format!("gitflow.{k}"))?
                .filter(|v| !v.is_empty()))
        };
        let main = get("branch.master")?;
        let develop = get("branch.develop")?;
        let initialized = main.is_some() && develop.is_some();
        let default_main = self.default_branch()?.unwrap_or_else(|| "main".into());
        let prefixes = Prefixes {
            feature: get("prefix.feature")?.unwrap_or_else(|| "feature/".into()),
            release: get("prefix.release")?.unwrap_or_else(|| "release/".into()),
            hotfix: get("prefix.hotfix")?.unwrap_or_else(|| "hotfix/".into()),
        };
        let version_tag = self
            .config("gitflow.prefix.versiontag")?
            .unwrap_or_default();
        let mut active = Vec::new();
        if initialized {
            for b in self.branches()? {
                for (kind, prefix) in [
                    ("feature", &prefixes.feature),
                    ("release", &prefixes.release),
                    ("hotfix", &prefixes.hotfix),
                ] {
                    if let Some(name) = b.name.strip_prefix(prefix.as_str()) {
                        active.push(FlowBranch {
                            kind: kind.into(),
                            name: name.to_string(),
                            branch: b.name.clone(),
                        });
                    }
                }
            }
        }
        Ok(Flow {
            initialized,
            main: main.unwrap_or(default_main),
            develop: develop.unwrap_or_else(|| "develop".into()),
            prefixes,
            version_tag,
            active,
        })
    }

    /// Writes git-flow's config and makes `develop` from `main` if needed.
    pub fn flow_init(&self, s: &FlowSetup, live: Live<'_>) -> Result<Outcome> {
        self.check_branch_name(&s.main)?;
        self.check_branch_name(&s.develop)?;
        if s.main == s.develop {
            return Err(Error::Invalid(
                "Main and develop must be different branches.".into(),
            ));
        }
        for p in [&s.feature, &s.release, &s.hotfix] {
            if p.is_empty() || p.starts_with('-') || p.contains(char::is_whitespace) {
                return Err(Error::Invalid(format!("{p} isn't a valid prefix.")));
            }
        }
        if s.version_tag.starts_with('-') || s.version_tag.contains(char::is_whitespace) {
            return Err(Error::Invalid(
                "The version tag prefix can't have spaces.".into(),
            ));
        }
        if !self.local_branch_exists(&s.main)? {
            return Err(Error::Invalid(format!(
                "There is no branch {}: make a first commit, or choose another main branch.",
                s.main
            )));
        }
        let mut text = String::new();
        if !self.local_branch_exists(&s.develop)? {
            text.push_str(&self.branch_create(&s.develop, &s.main, false, live)?.output);
        }
        for (k, v) in [
            ("gitflow.branch.master", s.main.as_str()),
            ("gitflow.branch.develop", s.develop.as_str()),
            ("gitflow.prefix.feature", s.feature.as_str()),
            ("gitflow.prefix.release", s.release.as_str()),
            ("gitflow.prefix.hotfix", s.hotfix.as_str()),
            ("gitflow.prefix.support", "support/"),
            ("gitflow.prefix.versiontag", s.version_tag.as_str()),
        ] {
            self.exec_checked(&["config", "--local", k, v], live)?;
        }
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }

    fn flow_ready(&self) -> Result<Flow> {
        let f = self.flow()?;
        if !f.initialized {
            return Err(Error::Invalid("Set up Git Flow first.".into()));
        }
        Ok(f)
    }

    fn flow_prefix<'a>(f: &'a Flow, kind: &str) -> Result<&'a str> {
        Ok(match kind {
            "feature" => &f.prefixes.feature,
            "release" => &f.prefixes.release,
            "hotfix" => &f.prefixes.hotfix,
            _ => return Err(Error::Invalid(format!("Git Flow has no {kind} branches."))),
        })
    }

    /// Starts a feature (from develop), release (from develop) or hotfix
    /// (from main), and checks it out.
    pub fn flow_start(
        &self,
        kind: &str,
        name: &str,
        base: Option<&str>,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let f = self.flow_ready()?;
        let prefix = Self::flow_prefix(&f, kind)?;
        let name = name.trim();
        let branch = format!("{prefix}{name}");
        self.check_branch_name(&branch)?;
        if self.local_branch_exists(&branch)? {
            return Err(Error::Invalid(format!("{branch} already exists.")));
        }
        let from = match base.map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => b.to_string(),
            None if kind == "hotfix" => f.main.clone(),
            None => f.develop.clone(),
        };
        self.checkout(&from, Some(&branch), false, live)
    }

    /// Finishes a flow branch: a feature merges into develop; a release or
    /// hotfix merges into main, is tagged, then merges into develop. Each
    /// step is skipped when already done. Ends on develop.
    pub fn flow_finish(
        &self,
        kind: &str,
        name: &str,
        tag_message: Option<&str>,
        keep_branch: bool,
        live: Live<'_>,
    ) -> Result<Outcome> {
        let f = self.flow_ready()?;
        let prefix = Self::flow_prefix(&f, kind)?;
        let branch = format!("{prefix}{}", name.trim());
        self.check_branch_name(&branch)?;
        if !self.local_branch_exists(&branch)? {
            return Err(Error::Invalid(format!("There is no branch {branch}.")));
        }
        if self.op_state()?.is_some() {
            return Err(Error::Invalid(
                "Finish the merge in progress first, then finish again.".into(),
            ));
        }
        let mut text = String::new();
        // Merges `source` (named `label` in the message) into `target`,
        // unless it's already there.
        let merge_into = |source: &str,
                          label: &str,
                          target: &str,
                          text: &mut String|
         -> Result<Option<Outcome>> {
            let tip = self.commit_sha(source)?;
            let at = self.commit_sha(target)?;
            if self.is_ancestor(&tip, &at)? {
                return Ok(None);
            }
            text.push_str(&self.checkout(target, None, false, live)?.output);
            let msg = format!("Merge {label} into {target}");
            let out = self.merge(source, FastForward::Never, false, false, Some(&msg), live)?;
            text.push_str(&out.output);
            Ok((!out.ok).then_some(out))
        };
        let branch_label = format!("branch '{branch}'");
        // A release or hotfix comes back to develop as the tagged commit on
        // main, as git-flow does, so main stays inside develop's history.
        let mut back = (branch.clone(), branch_label.clone());
        let release_like = kind == "release" || kind == "hotfix";
        if release_like {
            if let Some(stopped) = merge_into(&branch, &branch_label, &f.main, &mut text)? {
                return Ok(stopped);
            }
            let tag = format!("{}{}", f.version_tag, name.trim());
            let tagged = self.run_ok(&[
                "show-ref",
                "--verify",
                "--quiet",
                &format!("refs/tags/{tag}"),
            ])?;
            if tagged.is_none() {
                let message = tag_message
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map_or_else(|| format!("Release {}", name.trim()), str::to_string);
                text.push_str(
                    &self
                        .tag_create(&tag, &f.main, Some(&message), false, live)?
                        .output,
                );
            }
            back = (format!("refs/tags/{tag}"), format!("tag '{tag}'"));
        }
        if let Some(stopped) = merge_into(&back.0, &back.1, &f.develop, &mut text)? {
            return Ok(stopped);
        }
        if self.head()?.branch.as_deref() != Some(f.develop.as_str()) {
            text.push_str(&self.checkout(&f.develop, None, false, live)?.output);
        }
        if !keep_branch {
            text.push_str(
                &self
                    .branch_delete(std::slice::from_ref(&branch), false, live)?
                    .output,
            );
        }
        Ok(Outcome {
            ok: true,
            output: text,
            conflicts: Vec::new(),
            sha: self.head()?.sha,
        })
    }
}
