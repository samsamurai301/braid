//! AI steps for the git client (G7, ADR-008): a commit message or a review
//! written by the person's own agent CLI, on their machine and account.
//! Braid holds no keys and sends nothing itself. The agent runs with its
//! tools off (Claude Code) or in a read-only sandbox (Codex), and with
//! BRAID_NO_CAPTURE=1 so Braid's hooks don't record it as a session. The
//! text comes back for the person to read and edit; nothing is committed.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::run::{Exec, Live, run_program};
use serde::Deserialize;
use serde_json::json;

use super::tools::on_path;
use super::{At, err, git_err, target};
use crate::state::AppState;

/// Diffs longer than this are cut before they go to the agent.
const DIFF_MAX: usize = 60_000;

const AGENTS: [(&str, &str); 2] = [("claude", "Claude Code"), ("codex", "Codex")];

pub async fn agents() -> Response {
    let list: Vec<_> = AGENTS
        .iter()
        .map(|(id, name)| json!({ "id": id, "name": name, "installed": on_path(id).is_some() }))
        .collect();
    Json(json!({ "agents": list })).into_response()
}

fn name_of(agent: &str) -> &'static str {
    AGENTS
        .iter()
        .find(|(id, _)| *id == agent)
        .map_or("the agent", |(_, n)| n)
}

/// The arguments for an agent CLI in print mode, prompt on stdin. `plain`
/// leaves out the newer flags, for an older CLI that refuses them.
pub fn agent_args(agent: &str, plain: bool) -> Option<Vec<&'static str>> {
    match (agent, plain) {
        ("claude", false) => Some(vec!["-p", "--output-format", "text", "--tools", ""]),
        ("claude", true) => Some(vec!["-p"]),
        ("codex", false) => Some(vec![
            "exec",
            "--sandbox",
            "read-only",
            "--skip-git-repo-check",
            "--ephemeral",
            "-",
        ]),
        ("codex", true) => Some(vec!["exec", "--sandbox", "read-only", "-"]),
        _ => None,
    }
}

/// The agent's answer without fences or quotes around it.
pub fn clean(text: &str) -> String {
    let t = text.trim();
    let t = t
        .strip_prefix("```")
        .map(|r| r.split_once('\n').map_or(r, |(_, rest)| rest))
        .unwrap_or(t);
    let t = t.strip_suffix("```").unwrap_or(t).trim();
    let t = t
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .unwrap_or(t);
    t.trim().to_string()
}

fn cut(diff: &str) -> String {
    if diff.len() <= DIFF_MAX {
        return diff.to_string();
    }
    let mut end = DIFF_MAX;
    while !diff.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n[The rest of the diff, {} more bytes, is left out.]\n",
        &diff[..end],
        diff.len() - end
    )
}

pub fn message_prompt(subjects: &str, diff: &str) -> String {
    format!(
        "Write a git commit message for the change below.\n\
         Follow the style of this repository's recent commit subjects.\n\
         First line: at most 72 characters, imperative mood, no full stop at the end.\n\
         Then, only if it adds something, a blank line and a short body that explains why, wrapped at 72 columns.\n\
         Output only the commit message: no quotes, no code fences, nothing else.\n\n\
         Recent commit subjects:\n{subjects}\n\nThe change:\n{}",
        cut(diff)
    )
}

pub fn review_prompt(base: &str, diff: &str) -> String {
    format!(
        "Review this change (compared with {base}) as a careful senior engineer.\n\
         List concrete problems first, most important first: bugs, missing tests, risky or surprising changes, \
         with the file and line where you can. Then any smaller suggestions.\n\
         If you find nothing serious, say so plainly. Be brief and specific; plain text, no preamble.\n\n\
         The change:\n{}",
        cut(diff)
    )
}

/// Runs the agent with `prompt` on stdin as an activity, and returns its
/// cleaned answer.
async fn ask(
    app: Arc<AppState>,
    ws: &str,
    repo: &str,
    at: std::path::PathBuf,
    agent: String,
    title: String,
    prompt: String,
) -> Response {
    let Some(bin) = on_path(&agent) else {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("{} isn't installed on this machine.", name_of(&agent)),
        );
    };
    let bin = bin.display().to_string();
    let act = app.repos.activities.start(
        &app.repos.events,
        ws,
        repo,
        &title,
        &format!("{agent} (prompt on stdin)"),
    );
    let worker = act.clone();
    let done = tokio::task::spawn_blocking(move || {
        let line = |l: &str| worker.line(l);
        let env = [("BRAID_NO_CAPTURE", "1"), ("NO_COLOR", "1")];
        let attempt = |plain: bool| -> braid_git::Result<braid_git::run::Output> {
            let args = agent_args(&agent, plain).unwrap_or_default();
            run_program(
                &bin,
                &args,
                &at,
                Exec {
                    input: Some(prompt.as_bytes()),
                    env: &env,
                    live: Live {
                        line: Some(&line),
                        cancel: Some(&worker.cancel),
                    },
                },
            )
        };
        let mut out = attempt(false)?;
        let refused = |t: &str| {
            let t = t.to_lowercase();
            t.contains("unknown option")
                || t.contains("unexpected argument")
                || t.contains("unrecognized")
        };
        if out.code != 0 && !out.cancelled && refused(&out.text) {
            out = attempt(true)?;
        }
        Ok::<_, braid_git::Error>(out)
    })
    .await;
    let id = act.id();
    match done {
        Ok(Ok(out)) if out.cancelled => {
            act.finish("cancelled", None);
            git_err(braid_git::Error::Cancelled, Some(id))
        }
        Ok(Ok(out)) if out.code == 0 => {
            let text = clean(&String::from_utf8_lossy(&out.stdout));
            act.finish("ok", None);
            if text.is_empty() {
                return err(StatusCode::BAD_GATEWAY, "The agent answered with nothing.");
            }
            Json(json!({ "text": text, "activity": id })).into_response()
        }
        Ok(Ok(out)) => {
            act.finish("failed", Some(&out.text));
            let last = out.text.trim().lines().last().unwrap_or("").to_string();
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({
                    "error": format!("The agent stopped with an error: {last}"),
                    "output": out.text,
                    "activity": id,
                })),
            )
                .into_response()
        }
        Ok(Err(e)) => {
            act.finish("failed", Some(&e.to_string()));
            git_err(e, Some(id))
        }
        Err(_) => {
            act.finish("failed", None);
            err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped.")
        }
    }
}

/// Renames `text` to `key` in a successful answer.
async fn rename(res: Response, key: &str) -> Response {
    if !res.status().is_success() {
        return res;
    }
    let (parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 4 << 20).await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid lost the answer.");
    };
    let mut v: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if let Some(o) = v.as_object_mut()
        && let Some(t) = o.remove("text")
    {
        o.insert(key.into(), t);
    }
    (parts.status, Json(v)).into_response()
}

#[derive(Deserialize)]
pub struct MessageIn {
    agent: String,
    #[serde(default)]
    amend: bool,
}

pub async fn message(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<MessageIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    if agent_args(&b.agent, false).is_none() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Braid knows Claude Code and Codex.",
        );
    }
    let at_path = t.at.clone();
    let amend = b.amend;
    let gathered = tokio::task::spawn_blocking(move || -> braid_git::Result<(String, String)> {
        let r = braid_git::Repo::open(&at_path)?;
        let patch = if amend {
            // The last commit's change plus what's staged now.
            let base = r
                .resolve("HEAD^1")?
                .unwrap_or_else(|| braid_git::EMPTY_TREE.to_string());
            let files = r.diff(
                &braid_git::diff::DiffSpec::Range {
                    base,
                    sha: "HEAD".into(),
                },
                &braid_git::diff::DiffOpts::default(),
            )?;
            format!("{}{}", render(&files), render(&staged(&r)?))
        } else {
            render(&staged(&r)?)
        };
        let subjects = r
            .log(&braid_git::log::LogQuery {
                limit: 12,
                refs: Some(Vec::new()),
                ..braid_git::log::LogQuery::default()
            })
            .map(|(c, _)| {
                c.into_iter()
                    .map(|c| format!("- {}", c.subject))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        Ok((subjects, patch))
    })
    .await;
    let (subjects, patch) = match gathered {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return git_err(e, None),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    };
    if patch.trim().is_empty() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Stage some changes first: the message describes what's staged.",
        );
    }
    let title = format!("Write a commit message with {}", name_of(&b.agent));
    let res = ask(
        app,
        &t.ws,
        &t.repo,
        t.at.clone(),
        b.agent,
        title,
        message_prompt(&subjects, &patch),
    )
    .await;
    rename(res, "message").await
}

fn staged(r: &braid_git::Repo) -> braid_git::Result<Vec<braid_git::diff::DiffFile>> {
    r.diff(
        &braid_git::diff::DiffSpec::Index,
        &braid_git::diff::DiffOpts::default(),
    )
}

/// A structured diff back to patch text, for the prompt; binary files are
/// named, not sent.
fn render(files: &[braid_git::diff::DiffFile]) -> String {
    let mut out = String::new();
    for f in files {
        out.push_str(&format!(
            "--- {}\n+++ {}\n",
            f.orig.as_deref().unwrap_or(&f.path),
            f.path
        ));
        if f.binary {
            out.push_str("(binary file)\n");
            continue;
        }
        for h in &f.hunks {
            out.push_str(&h.header);
            out.push('\n');
            for l in &h.lines {
                out.push(l.k);
                out.push_str(&l.t);
                out.push('\n');
            }
        }
    }
    out
}

#[derive(Deserialize)]
pub struct ReviewIn {
    agent: String,
    /// What to compare with; the default branch when not given.
    #[serde(default)]
    base: Option<String>,
    /// The branch to review; the one checked out when not given.
    #[serde(default)]
    branch: Option<String>,
}

pub async fn review(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<ReviewIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    if agent_args(&b.agent, false).is_none() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Braid knows Claude Code and Codex.",
        );
    }
    let at_path = t.at.clone();
    let base_in = b.base.clone().filter(|s| !s.trim().is_empty());
    let branch_in = b.branch.clone().filter(|s| !s.trim().is_empty());
    let gathered =
        tokio::task::spawn_blocking(move || -> braid_git::Result<(String, String, String)> {
            let r = braid_git::Repo::open(&at_path)?;
            let base = match base_in {
                Some(b) => b,
                None => r.default_branch()?.ok_or_else(|| {
                    braid_git::Error::Invalid("Name the branch to review against.".into())
                })?,
            };
            let base_sha = r.commit_sha(&base)?;
            let head = r.commit_sha(branch_in.as_deref().unwrap_or("HEAD"))?;
            let fork = r.merge_base(&base_sha, &head)?.unwrap_or(base_sha);
            let files = r.diff(
                &braid_git::diff::DiffSpec::Range {
                    base: fork,
                    sha: head,
                },
                &braid_git::diff::DiffOpts::default(),
            )?;
            let branch = match branch_in {
                Some(b) => b,
                None => r.head()?.branch.unwrap_or_else(|| "HEAD".into()),
            };
            Ok((base, branch, render(&files)))
        })
        .await;
    let (base, branch, patch) = match gathered {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return git_err(e, None),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    };
    if patch.trim().is_empty() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("{branch} has nothing that {base} doesn't."),
        );
    }
    let title = format!("Review {branch} with {}", name_of(&b.agent));
    let res = ask(
        app,
        &t.ws,
        &t.repo,
        t.at.clone(),
        b.agent,
        title,
        review_prompt(&base, &patch),
    )
    .await;
    rename(res, "review").await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_run_read_only_and_fall_back_to_plain_flags() {
        let c = agent_args("claude", false).unwrap();
        assert!(
            c.windows(2).any(|w| w == ["--tools", ""]),
            "no tools: it can't edit anything"
        );
        assert!(
            agent_args("codex", false)
                .unwrap()
                .windows(2)
                .any(|w| w == ["--sandbox", "read-only"])
        );
        assert!(
            agent_args("codex", true).unwrap().contains(&"read-only"),
            "even the plain form stays read-only"
        );
        assert!(
            !agent_args("claude", true)
                .unwrap()
                .contains(&"--dangerously-skip-permissions")
        );
        assert!(agent_args("gpt", false).is_none());
    }

    #[test]
    fn answers_lose_their_fences_and_quotes() {
        assert_eq!(
            clean("```\nFix the cart total\n```\n"),
            "Fix the cart total"
        );
        assert_eq!(clean("\"Fix it\""), "Fix it");
        assert_eq!(clean("  Add x\n\nBecause y.  "), "Add x\n\nBecause y.");
    }

    #[test]
    fn long_diffs_are_cut_and_said_so() {
        let big = "x".repeat(DIFF_MAX + 10);
        let p = message_prompt("- one", &big);
        assert!(p.contains("is left out"));
        assert!(p.len() < DIFF_MAX + 2_000);
    }
}
