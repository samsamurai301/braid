//! What helps to write a commit message: the template git is set up with
//! and the messages this branch was written with.

use std::collections::HashSet;

use serde::Serialize;

use crate::{Repo, Result};

/// Messages of past commits offered.
const RECENT: &str = "--max-count=30";
/// A template longer than this isn't one.
const TEMPLATE_MAX: u64 = 64 << 10;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Template {
    /// The file `commit.template` names, as git resolves it.
    pub path: String,
    /// What the message starts as: the template without its comments.
    pub text: String,
    /// Its comment lines, without their mark: advice for the writer, which
    /// git takes out of the message.
    pub notes: String,
    /// Why it can't be used.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MessageHelp {
    pub template: Option<Template>,
    /// Whole messages, newest first, each once, merges left out.
    pub recent: Vec<String>,
}

impl Repo {
    pub fn message_help(&self) -> Result<MessageHelp> {
        let log = self
            .run_ok(&[
                "-c",
                "log.showSignature=false",
                "log",
                "-z",
                "--no-merges",
                "--format=%B",
                RECENT,
                "HEAD",
                "--",
            ])?
            .unwrap_or_default();
        let mut seen = HashSet::new();
        let recent = String::from_utf8_lossy(&log)
            .split('\0')
            .map(|m| m.trim().to_string())
            .filter(|m| !m.is_empty() && seen.insert(m.clone()))
            .collect();
        Ok(MessageHelp {
            template: self.commit_template()?,
            recent,
        })
    }

    fn commit_template(&self) -> Result<Option<Template>> {
        // `--type=path` opens up `~`; a relative path is from the top of the
        // checkout, where git runs.
        let Some(out) = self.run_ok(&["config", "--type=path", "--get", "commit.template"])? else {
            return Ok(None);
        };
        let path = String::from_utf8_lossy(&out).trim().to_string();
        if path.is_empty() {
            return Ok(None);
        }
        let file = self.root().join(&path);
        let mut t = Template {
            path,
            ..Template::default()
        };
        let read = match std::fs::metadata(&file) {
            Ok(m) if m.len() > TEMPLATE_MAX => Err("it's too long to be a message".to_string()),
            Ok(_) => std::fs::read(&file).map_err(|e| e.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match read {
            Ok(bytes) => {
                let mark = self.comment_mark()?;
                let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                let (notes, lines): (Vec<&str>, Vec<&str>) =
                    text.lines().partition(|l| l.starts_with(&mark));
                t.text = lines.join("\n").trim_end_matches('\n').to_string();
                t.notes = notes
                    .iter()
                    .map(|l| l[mark.len()..].trim_end())
                    .map(|l| l.strip_prefix(' ').unwrap_or(l))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .trim_matches('\n')
                    .to_string();
            }
            Err(e) => t.problem = Some(e),
        }
        Ok(Some(t))
    }

    /// What starts a comment line in a message.
    fn comment_mark(&self) -> Result<String> {
        for key in ["core.commentString", "core.commentChar"] {
            if let Some(mark) = self.config(key)?
                && !mark.is_empty()
                && mark != "auto"
            {
                return Ok(mark);
            }
        }
        Ok("#".into())
    }
}
