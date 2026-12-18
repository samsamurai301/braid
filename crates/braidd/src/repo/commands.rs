//! Custom commands (G6): the person's own in `~/.braid/commands.toml`, and a
//! repo's in `.braid/commands.toml`, which run only after the person has
//! read and trusted that exact file. Any change to the file withdraws the
//! trust until they read it again.
//!
//! ```toml
//! [[command]]
//! name = "Run the tests"
//! run = "pnpm test -- ${input:filter}"
//! on = "repo"            # repo, commit, branch or file
//! confirm = false
//! [[command.input]]
//! id = "filter"
//! label = "Only tests matching"
//! ```

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::run::{Exec, run_program};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::undo::Plan;
use super::{At, Write, err, read, run_write, target};
use crate::state::AppState;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct Input {
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default = "text")]
    pub kind: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub default: String,
}

fn text() -> String {
    "text".into()
}

#[derive(Debug, Clone, Deserialize)]
struct RawCommand {
    name: String,
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    on: Option<String>,
    #[serde(default)]
    confirm: bool,
    #[serde(default, rename = "input")]
    inputs: Vec<Input>,
}

#[derive(Debug, Deserialize, Default)]
struct File {
    #[serde(default, rename = "command")]
    commands: Vec<RawCommand>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Command {
    pub id: String,
    pub name: String,
    pub run: Option<String>,
    pub url: Option<String>,
    pub on: String,
    pub confirm: bool,
    pub inputs: Vec<Input>,
    pub source: String,
}

/// Parses a commands file. Bad entries are reported, the rest kept.
pub fn parse(text: &str, source: &str, errors: &mut Vec<String>) -> Vec<Command> {
    let file: File = match toml::from_str(text) {
        Ok(f) => f,
        Err(e) => {
            errors.push(format!("{source} commands: {}", e.message()));
            return Vec::new();
        }
    };
    let mut out = Vec::new();
    for c in file.commands {
        let name = c.name.trim().to_string();
        if name.is_empty() {
            errors.push(format!("A {source} command has no name."));
            continue;
        }
        let run = c.run.filter(|r| !r.trim().is_empty());
        let url = c.url.filter(|u| !u.trim().is_empty());
        if run.is_some() == url.is_some() {
            errors.push(format!("“{name}” needs either `run` or `url`, not both."));
            continue;
        }
        if url
            .as_deref()
            .is_some_and(|u| !(u.starts_with("https://") || u.starts_with("http://")))
        {
            errors.push(format!(
                "“{name}”: a URL command opens http or https links only."
            ));
            continue;
        }
        let on = c.on.unwrap_or_else(|| "repo".into());
        if !["repo", "commit", "branch", "file"].contains(&on.as_str()) {
            errors.push(format!("“{name}”: `on` is repo, commit, branch or file."));
            continue;
        }
        out.push(Command {
            id: braid_git::diff::fnv(&format!("{source}\u{1f}{name}")),
            name,
            run,
            url,
            on,
            confirm: c.confirm,
            inputs: c.inputs,
            source: source.to_string(),
        });
    }
    out
}

/// Single-quotes a value for `sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Fills `${name}` variables: shell-quoted for `run`, URL-encoded for
/// `url`. Unknown variables are an error, never left for the shell.
pub fn fill(template: &str, vars: &HashMap<String, String>, shell: bool) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = template;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        let Some(j) = after.find('}') else {
            return Err("A `${` has no closing `}`.".into());
        };
        let name = &after[..j];
        let Some(value) = vars.get(name) else {
            return Err(format!("There is no ${{{name}}} here."));
        };
        out.push_str(&if shell {
            sh_quote(value)
        } else {
            url_encode(value)
        });
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Where trust is kept: checkout → hash of the file trusted.
fn trust_file(home: &Path) -> PathBuf {
    home.join("trusted-commands.json")
}

fn trusted(home: &Path) -> HashMap<String, String> {
    std::fs::read_to_string(trust_file(home))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

struct Loaded {
    user: Vec<Command>,
    repo: Vec<Command>,
    user_file: PathBuf,
    repo_file: Option<PathBuf>,
    repo_text: Option<String>,
    repo_hash: Option<String>,
    repo_trusted: bool,
    errors: Vec<String>,
}

fn load(home: &Path, at: &Path) -> Loaded {
    let mut errors = Vec::new();
    let user_file = home.join("commands.toml");
    let user = std::fs::read_to_string(&user_file)
        .map(|t| parse(&t, "user", &mut errors))
        .unwrap_or_default();
    let repo_path = at.join(".braid").join("commands.toml");
    let repo_text = std::fs::read_to_string(&repo_path).ok();
    let repo_hash = repo_text.as_deref().map(braid_git::diff::fnv);
    let repo = repo_text
        .as_deref()
        .map(|t| parse(t, "repo", &mut errors))
        .unwrap_or_default();
    let key = at.display().to_string();
    let repo_trusted = repo_hash
        .as_ref()
        .is_some_and(|h| trusted(home).get(&key) == Some(h));
    Loaded {
        user,
        repo,
        user_file,
        repo_file: repo_text.is_some().then_some(repo_path),
        repo_text,
        repo_hash,
        repo_trusted,
        errors,
    }
}

pub async fn list(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let home = app.home.clone();
    let here = t.at.clone();
    read(&t, move |_| {
        let l = load(&home, &here);
        Ok(json!({
            "user": l.user,
            "repo": l.repo,
            "user_file": l.user_file.display().to_string(),
            "repo_file": l.repo_file.map(|p| p.display().to_string()),
            "repo_trusted": l.repo_trusted,
            "repo_hash": l.repo_hash,
            "repo_text": l.repo_text,
            "errors": l.errors,
        }))
    })
    .await
}

#[derive(Deserialize)]
pub struct TrustIn {
    hash: String,
}

pub async fn trust(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<TrustIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let l = load(&app.home, &t.at);
    if l.repo_hash.as_deref() != Some(b.hash.as_str()) {
        return err(
            StatusCode::CONFLICT,
            "The repo's commands file changed since you read it. Read it again before trusting it.",
        );
    }
    let mut all = trusted(&app.home);
    all.insert(t.at.display().to_string(), b.hash);
    let saved = serde_json::to_string_pretty(&all)
        .ok()
        .and_then(|text| std::fs::write(trust_file(&app.home), text).ok());
    if saved.is_none() {
        return err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Braid couldn't save the trust.",
        );
    }
    Json(json!({ "ok": true })).into_response()
}

#[derive(Deserialize)]
pub struct RunIn {
    id: String,
    source: String,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    inputs: HashMap<String, String>,
}

pub async fn run(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<RunIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let l = load(&app.home, &t.at);
    let list = if b.source == "repo" { &l.repo } else { &l.user };
    let Some(cmd) = list.iter().find(|c| c.id == b.id).cloned() else {
        return err(StatusCode::NOT_FOUND, "No such command.");
    };
    if cmd.source == "repo" && !l.repo_trusted {
        return err(
            StatusCode::FORBIDDEN,
            "This repo's commands aren't trusted. Read them, then trust them, before running one.",
        );
    }
    if b.file
        .as_deref()
        .is_some_and(|f| !super::reads::safe_rel(f))
    {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That path isn't inside the repo.",
        );
    }
    // Variables, read now.
    let at_path = t.at.clone();
    let mut vars: HashMap<String, String> = HashMap::new();
    let repo_name = app
        .workspaces
        .read()
        .await
        .iter()
        .find(|w| w.id == t.ws)
        .and_then(|h| {
            h.lock()
                .ws
                .repos()
                .into_iter()
                .find(|r| r.id.to_string() == t.repo)
                .map(|r| r.name)
        })
        .unwrap_or_default();
    vars.insert("repo".into(), repo_name);
    vars.insert("root".into(), at_path.display().to_string());
    let facts = tokio::task::spawn_blocking({
        let at_path = at_path.clone();
        move || {
            let r = braid_git::Repo::open(&at_path).ok()?;
            let head = r.head().ok()?;
            let remote = r.remotes().ok()?.into_iter().next().map(|x| x.name);
            Some((head, remote))
        }
    })
    .await
    .ok()
    .flatten();
    let (head, remote) = facts.unwrap_or_default();
    vars.insert(
        "branch".into(),
        b.branch.clone().or(head.branch).unwrap_or_default(),
    );
    vars.insert("sha".into(), b.sha.clone().or(head.sha).unwrap_or_default());
    vars.insert("file".into(), b.file.clone().unwrap_or_default());
    vars.insert("remote".into(), remote.unwrap_or_else(|| "origin".into()));
    for input in &cmd.inputs {
        let v = b
            .inputs
            .get(&input.id)
            .cloned()
            .unwrap_or_else(|| input.default.clone());
        vars.insert(format!("input:{}", input.id), v);
    }
    if let Some(url) = &cmd.url {
        return match fill(url, &vars, false) {
            Ok(u) => Json(json!({ "ok": true, "url": u, "activity": null })).into_response(),
            Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, &e),
        };
    }
    let script = match fill(cmd.run.as_deref().unwrap_or_default(), &vars, true) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let write = Write {
        title: cmd.name.clone(),
        command: script.clone(),
        plan: Plan::None,
    };
    run_write(app, t, write, move |repo, live| {
        let out = run_program(
            "sh",
            &["-c", &script],
            repo.root(),
            Exec {
                live,
                ..Exec::default()
            },
        )?;
        if out.cancelled {
            return Err(braid_git::Error::Cancelled);
        }
        if out.code != 0 {
            return Err(braid_git::Error::Failed {
                repo: repo.root().to_path_buf(),
                args: script.clone(),
                stderr: out.text,
            });
        }
        super::tools::done(repo, out.text)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_parse_and_bad_entries_are_reported() {
        let mut errors = Vec::new();
        let list = parse(
            r#"
[[command]]
name = "Run the tests"
run = "pnpm test"

[[command]]
name = "Open on the forge"
url = "https://example.com/c/${sha}"
on = "commit"

[[command]]
name = "Both"
run = "x"
url = "https://x"

[[command]]
name = "Script link"
url = "javascript:alert(1)"
"#,
            "user",
            &mut errors,
        );
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].on, "commit");
        assert_eq!(errors.len(), 2);
        let mut errors = Vec::new();
        assert!(parse("not toml [", "repo", &mut errors).is_empty());
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn variables_are_quoted_for_the_shell_and_encoded_for_urls() {
        let vars: HashMap<String, String> = [
            ("branch".to_string(), "feat/x'; rm -rf ~".to_string()),
            ("sha".to_string(), "abc".to_string()),
        ]
        .into_iter()
        .collect();
        assert_eq!(
            fill("git log ${branch}", &vars, true).unwrap(),
            "git log 'feat/x'\\''; rm -rf ~'"
        );
        assert_eq!(
            fill("https://x/${branch}", &vars, false).unwrap(),
            "https://x/feat/x%27%3B%20rm%20-rf%20~"
        );
        assert!(fill("echo ${nope}", &vars, true).is_err());
        assert!(fill("echo ${sha", &vars, true).is_err());
    }
}
