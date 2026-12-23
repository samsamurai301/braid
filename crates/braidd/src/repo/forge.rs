//! The forge behind a repo and its pull or merge requests (G7), through the
//! person's own `gh` or `glab`. Braid holds no tokens: the CLI signs in.
//! Nothing here reaches the network unless the person asks: listing,
//! creating and checking out requests, or checking sign-in.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::run::{Exec, Live, run_program};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::tools::on_path;
use super::undo::Plan;
use super::{At, Write, err, read, run_write, target};
use crate::state::AppState;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub pattern: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct Forge {
    pub kind: Option<String>,
    pub host: Option<String>,
    pub owner: Option<String>,
    pub name: Option<String>,
    pub web_url: Option<String>,
    pub remote: Option<String>,
    pub cli: Option<String>,
    pub installed: bool,
    pub signed_in: Option<bool>,
    pub links: Vec<Link>,
}

/// `git@host:owner/name.git`, `https://host/owner/name`, `ssh://git@host:22/a/b/c.git`
/// → (host, owner path, name).
pub fn parse_remote(url: &str) -> Option<(String, String, String)> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let (host, path) = if let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .or_else(|| url.strip_prefix("ssh://"))
        .or_else(|| url.strip_prefix("git://"))
    {
        let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
        let (host, path) = rest.split_once('/')?;
        (host.split(':').next()?.to_string(), path.to_string())
    } else {
        // scp-like: user@host:path
        let (left, path) = url.split_once(':')?;
        if path.starts_with("//") {
            return None;
        }
        let host = left.rsplit_once('@').map_or(left, |(_, h)| h);
        (host.to_string(), path.to_string())
    };
    let (owner, name) = path.rsplit_once('/')?;
    if host.is_empty() || owner.is_empty() || name.is_empty() {
        return None;
    }
    Some((host.to_lowercase(), owner.to_string(), name.to_string()))
}

/// The forge from the repo's remotes (origin first) and the repo's own
/// `.braid/links.toml` issue patterns.
pub fn detect(remotes: &[(String, String)], links_toml: Option<&str>) -> Forge {
    let pick = remotes
        .iter()
        .find(|(n, _)| n == "origin")
        .or_else(|| remotes.first());
    let mut f = Forge::default();
    if let Some((remote, url)) = pick
        && let Some((host, owner, name)) = parse_remote(url)
    {
        let kind = if host.contains("github") {
            "github"
        } else if host.contains("gitlab") {
            "gitlab"
        } else {
            "other"
        };
        let web = format!("https://{host}/{owner}/{name}");
        f.cli = match kind {
            "github" => Some("gh".into()),
            "gitlab" => Some("glab".into()),
            _ => None,
        };
        match kind {
            "github" => f.links.push(Link {
                pattern: r"#(\d+)\b".into(),
                url: format!("{web}/issues/$1"),
            }),
            "gitlab" => f.links.push(Link {
                pattern: r"#(\d+)\b".into(),
                url: format!("{web}/-/issues/$1"),
            }),
            _ => {}
        }
        f.kind = Some(kind.into());
        f.host = Some(host);
        f.owner = Some(owner);
        f.name = Some(name);
        f.web_url = Some(web);
        f.remote = Some(remote.clone());
    }
    if let Some(text) = links_toml {
        f.links.extend(parse_links(text));
    }
    f
}

#[derive(Deserialize, Default)]
struct LinksFile {
    #[serde(default, rename = "link")]
    links: Vec<RawLink>,
}

#[derive(Deserialize)]
struct RawLink {
    pattern: String,
    url: String,
}

/// `[[link]] pattern = "JIRA-(\\d+)"  url = "https://…/browse/JIRA-$1"`,
/// http and https only.
pub fn parse_links(text: &str) -> Vec<Link> {
    toml::from_str::<LinksFile>(text)
        .map(|f| {
            f.links
                .into_iter()
                .filter(|l| {
                    !l.pattern.is_empty()
                        && (l.url.starts_with("https://") || l.url.starts_with("http://"))
                })
                .map(|l| Link {
                    pattern: l.pattern,
                    url: l.url,
                })
                .collect()
        })
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub head: String,
    pub base: String,
    pub author: String,
    pub state: String,
    pub draft: bool,
    pub url: String,
    pub updated: String,
    pub review: Option<String>,
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// `gh pr list --json …` output.
pub fn parse_gh(json: &[u8]) -> Result<Vec<PullRequest>, String> {
    let v: Vec<Value> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    Ok(v.iter()
        .map(|p| PullRequest {
            number: p.get("number").and_then(Value::as_u64).unwrap_or(0),
            title: s(p, "title"),
            head: s(p, "headRefName"),
            base: s(p, "baseRefName"),
            author: p.get("author").map(|a| s(a, "login")).unwrap_or_default(),
            state: s(p, "state").to_lowercase(),
            draft: p.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
            url: s(p, "url"),
            updated: s(p, "updatedAt"),
            review: Some(s(p, "reviewDecision"))
                .filter(|r| !r.is_empty())
                .map(|r| r.to_lowercase()),
        })
        .collect())
}

/// `glab mr list --output json` output.
pub fn parse_glab(json: &[u8]) -> Result<Vec<PullRequest>, String> {
    let v: Vec<Value> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    Ok(v.iter()
        .map(|p| PullRequest {
            number: p.get("iid").and_then(Value::as_u64).unwrap_or(0),
            title: s(p, "title"),
            head: s(p, "source_branch"),
            base: s(p, "target_branch"),
            author: p
                .get("author")
                .map(|a| s(a, "username"))
                .unwrap_or_default(),
            state: s(p, "state"),
            draft: p
                .get("draft")
                .or_else(|| p.get("work_in_progress"))
                .and_then(Value::as_bool)
                .unwrap_or(false),
            url: s(p, "web_url"),
            updated: s(p, "updated_at"),
            review: None,
        })
        .collect())
}

/// Settings so the forge CLIs never prompt, colour or nag.
const QUIET_ENV: [(&str, &str); 5] = [
    ("GH_PROMPT_DISABLED", "1"),
    ("GH_NO_UPDATE_NOTIFIER", "1"),
    ("NO_COLOR", "1"),
    ("GLAB_NO_PROMPT", "1"),
    ("GLAB_CHECK_UPDATE", "false"),
];

/// A forge's command line, which signs in for Braid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Cli {
    Gh,
    Glab,
}

impl Cli {
    fn of(name: &str) -> Cli {
        if name == "gh" { Cli::Gh } else { Cli::Glab }
    }

    fn name(self) -> &'static str {
        match self {
            Cli::Gh => "gh",
            Cli::Glab => "glab",
        }
    }

    /// Where it is on this machine, or how to get it.
    fn find(self) -> braid_git::Result<String> {
        let missing = match self {
            Cli::Gh => "Install the GitHub CLI (gh), then run `gh auth login`.",
            Cli::Glab => "Install the GitLab CLI (glab), then run `glab auth login`.",
        };
        match on_path(self.name()) {
            Some(bin) => Ok(bin.display().to_string()),
            None => Err(braid_git::Error::Invalid(missing.into())),
        }
    }
}

fn forge_of(repo: &braid_git::Repo) -> Forge {
    let remotes: Vec<(String, String)> = repo
        .remotes()
        .unwrap_or_default()
        .into_iter()
        .map(|r| (r.name, r.fetch_url))
        .collect();
    let links = std::fs::read_to_string(repo.root().join(".braid").join("links.toml")).ok();
    let mut f = detect(&remotes, links.as_deref());
    f.installed = f.cli.as_deref().is_some_and(|c| on_path(c).is_some());
    f
}

#[derive(Deserialize, Default)]
pub struct ForgeIn {
    wt: Option<String>,
    /// Also ask the CLI whether it's signed in (may reach the network).
    check: Option<String>,
}

pub async fn forge(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<ForgeIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let check = matches!(p.check.as_deref(), Some("1" | "true"));
    read(&t, move |r| {
        let mut f = forge_of(r);
        if check
            && f.installed
            && let (Some(cli), Some(host)) = (f.cli.clone(), f.host.clone())
            && let Some(bin) = on_path(&cli)
        {
            // Both CLIs take the same words.
            let args = ["auth", "status", "--hostname", host.as_str()];
            let out = run_program(
                &bin.display().to_string(),
                &args,
                r.root(),
                Exec {
                    env: &QUIET_ENV,
                    ..Exec::default()
                },
            )?;
            f.signed_in = Some(out.code == 0);
        }
        Ok(f)
    })
    .await
}

/// The CLI for this repo's forge, or why there is none.
fn cli_for(repo: &braid_git::Repo) -> Result<(Forge, String), braid_git::Error> {
    let f = forge_of(repo);
    let Some(cli) = f.cli.clone() else {
        return Err(braid_git::Error::Invalid(
            "Braid knows pull requests on GitHub and GitLab; this repo's remote is elsewhere."
                .into(),
        ));
    };
    let bin = Cli::of(&cli).find()?;
    Ok((f, bin))
}

fn run_cli(
    bin: &str,
    args: &[&str],
    dir: &Path,
    live: Live<'_>,
) -> braid_git::Result<braid_git::run::Output> {
    run_cli_at(bin, args, dir, None, live)
}

/// The same for the forge at `host`, when it isn't the one the CLI goes to
/// by itself.
fn run_cli_at(
    bin: &str,
    args: &[&str],
    dir: &Path,
    host: Option<&str>,
    live: Live<'_>,
) -> braid_git::Result<braid_git::run::Output> {
    let mut env = QUIET_ENV.to_vec();
    if let Some(h) = host {
        env.extend([("GH_HOST", h), ("GITLAB_HOST", h)]);
    }
    let out = run_program(
        bin,
        args,
        dir,
        Exec {
            env: &env,
            live,
            ..Exec::default()
        },
    )?;
    if out.cancelled {
        return Err(braid_git::Error::Cancelled);
    }
    if out.code != 0 {
        let text = out.text.trim().to_string();
        let msg = if text.contains("auth login")
            || text.contains("not logged")
            || text.contains("authentication")
            || text.contains("401 Unauthorized")
        {
            let cli = Path::new(bin).file_name().unwrap_or_default();
            let cli = cli.to_string_lossy();
            format!("{cli} isn't signed in. Run `{cli} auth login`, then try again.")
        } else {
            text.lines()
                .last()
                .unwrap_or("The forge CLI failed.")
                .to_string()
        };
        return Err(braid_git::Error::Invalid(msg));
    }
    Ok(out)
}

/// A repo the person can reach on a forge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ForgeRepo {
    /// `owner/name`; GitLab's owners can be folders in folders.
    pub name: String,
    pub about: Option<String>,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
}

/// One page of `gh api user/repos` or `glab api projects`.
pub fn parse_repos(json: &[u8]) -> Result<Vec<ForgeRepo>, String> {
    let v: Vec<Value> = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let is = |r: &Value, k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);
    Ok(v.iter()
        .map(|r| ForgeRepo {
            name: [s(r, "full_name"), s(r, "path_with_namespace")].concat(),
            about: Some(s(r, "description")).filter(|d| !d.is_empty()),
            private: is(r, "private") || s(r, "visibility") == "private",
            fork: is(r, "fork") || r.get("forked_from_project").is_some_and(Value::is_object),
            archived: is(r, "archived"),
        })
        .filter(|r| !r.name.is_empty())
        .collect())
}

/// How many repos a page holds, and how many pages are asked for.
const REPOS: (usize, usize) = (100, 5);

#[derive(Deserialize)]
pub struct ReposIn {
    cli: Cli,
    host: Option<String>,
}

/// The repos the person can clone, the last ones pushed to first: their own
/// and those of the organisations and groups they're in.
pub async fn repos(Query(p): Query<ReposIn>) -> Response {
    let work = move || {
        let bin = p.cli.find()?;
        let host = p.host.as_deref().filter(|h| !h.is_empty());
        let mut repos = Vec::new();
        for page in 1..=REPOS.1 {
            let list = match p.cli {
                Cli::Gh => "user/repos?sort=pushed",
                Cli::Glab => "projects?membership=true&order_by=last_activity_at",
            };
            let ask = format!("{list}&per_page={}&page={page}", REPOS.0);
            let dir = std::env::temp_dir();
            let out = run_cli_at(&bin, &["api", &ask], &dir, host, Live::quiet())?;
            let got = parse_repos(&out.stdout)
                .map_err(|e| braid_git::Error::Unexpected(format!("repos: {e}")))?;
            let last = got.len() < REPOS.0;
            repos.extend(got);
            if last {
                return Ok((repos, false));
            }
        }
        Ok((repos, true))
    };
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok((repos, more))) => Json(json!({ "repos": repos, "more": more })).into_response(),
        Ok(Err(e)) => super::git_err(e, None),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    }
}

/// Clones `owner/name` through the CLI, so a private repo needs no sign-in
/// of git's own, and a fork knows where it came from.
pub fn clone(
    cli: Cli,
    host: Option<&str>,
    repo: &str,
    into: &Path,
    name: Option<&str>,
    live: Live<'_>,
) -> braid_git::Result<PathBuf> {
    if !repo.contains('/') || repo.contains(':') {
        let what = format!("{repo} isn't a repo's full name, like owner/name.");
        return Err(braid_git::Error::Invalid(what));
    }
    let dest = braid_git::remote::clone_folder(repo, into, name)?;
    let bin = cli.find()?;
    let to = dest.display().to_string();
    let args = ["repo", "clone", repo, &to, "--", "--progress"];
    let out = run_cli_at(&bin, &args, into, host, live);
    if matches!(out, Err(braid_git::Error::Cancelled)) {
        // The CLI can end before the git it runs has cleaned up. The
        // folder wasn't there before.
        let _ = std::fs::remove_dir_all(&dest);
    }
    out.map(|_| dest)
}

#[derive(Deserialize, Default)]
pub struct PrsIn {
    wt: Option<String>,
    state: Option<String>,
}

pub async fn prs(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(p): Query<PrsIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, p.wt.clone()).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let state = match p.state.as_deref() {
        Some(s @ ("closed" | "merged" | "all")) => s.to_string(),
        _ => "open".to_string(),
    };
    read(&t, move |r| {
        let (f, bin) = cli_for(r)?;
        let prs = if f.cli.as_deref() == Some("gh") {
            let out = run_cli(
                &bin,
                &[
                    "pr",
                    "list",
                    "--state",
                    &state,
                    "--limit",
                    "50",
                    "--json",
                    "number,title,headRefName,baseRefName,author,state,isDraft,url,updatedAt,reviewDecision",
                ],
                r.root(),
                Live::quiet(),
            )?;
            parse_gh(&out.stdout)
        } else {
            let mut args = vec!["mr", "list", "--output", "json"];
            match state.as_str() {
                "closed" => args.push("--closed"),
                "merged" => args.push("--merged"),
                "all" => args.push("--all"),
                _ => {}
            }
            let out = run_cli(&bin, &args, r.root(), Live::quiet())?;
            parse_glab(&out.stdout)
        }
        .map_err(|e| braid_git::Error::Unexpected(format!("pull requests: {e}")))?;
        Ok(json!({ "prs": prs }))
    })
    .await
}

#[derive(Deserialize)]
pub struct CreateIn {
    title: String,
    #[serde(default)]
    body: String,
    base: String,
    head: String,
    #[serde(default)]
    draft: bool,
}

pub async fn create(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<CreateIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    if b.title.trim().is_empty() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Give the pull request a title.",
        );
    }
    for name in [&b.base, &b.head] {
        if name.trim().is_empty() || name.starts_with('-') {
            return err(StatusCode::UNPROCESSABLE_ENTITY, "Name both branches.");
        }
    }
    let title = format!("Open a pull request for {}", b.head);
    let write = Write {
        title,
        command: "gh pr create".into(),
        plan: Plan::None,
    };
    // Its URL comes back as the outcome's output; the handler below turns
    // it into `url`.
    let res = run_write(app, t, write, move |r, live| {
        let (f, bin) = cli_for(r)?;
        let out = if f.cli.as_deref() == Some("gh") {
            let mut args = vec![
                "pr",
                "create",
                "--title",
                b.title.trim(),
                "--body",
                &b.body,
                "--base",
                b.base.trim(),
                "--head",
                b.head.trim(),
            ];
            if b.draft {
                args.push("--draft");
            }
            run_cli(&bin, &args, r.root(), live)?
        } else {
            let mut args = vec![
                "mr",
                "create",
                "--title",
                b.title.trim(),
                "--description",
                &b.body,
                "--target-branch",
                b.base.trim(),
                "--source-branch",
                b.head.trim(),
                "--yes",
            ];
            if b.draft {
                args.push("--draft");
            }
            run_cli(&bin, &args, r.root(), live)?
        };
        let url = String::from_utf8_lossy(&out.stdout)
            .lines()
            .rev()
            .find(|l| l.trim().starts_with("http"))
            .map(|l| l.trim().to_string())
            .unwrap_or_default();
        super::tools::done(r, url)
    })
    .await;
    with_url(res).await
}

/// Copies a successful write's output (a URL) into `url`.
async fn with_url(res: Response) -> Response {
    if !res.status().is_success() {
        return res;
    }
    let (parts, body) = res.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 1 << 20).await else {
        return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid lost the answer.");
    };
    let mut v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    if let Some(obj) = v.as_object_mut() {
        let url = obj
            .get("output")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        obj.insert("url".into(), Value::String(url));
    }
    (parts.status, Json(v)).into_response()
}

#[derive(Deserialize)]
pub struct CheckoutIn {
    number: u64,
}

pub async fn checkout(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<CheckoutIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let title = format!("Check out pull request #{}", b.number);
    let write = Write {
        title,
        command: "gh pr checkout".into(),
        plan: Plan::Repo,
    };
    run_write(app, t, write, move |r, live| {
        let (f, bin) = cli_for(r)?;
        let n = b.number.to_string();
        let args: Vec<&str> = if f.cli.as_deref() == Some("gh") {
            vec!["pr", "checkout", &n]
        } else {
            vec!["mr", "checkout", &n]
        };
        let out = run_cli(&bin, &args, r.root(), live)?;
        super::tools::done(r, out.text)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_name_their_forge() {
        assert_eq!(
            parse_remote("git@github.com:samsamurai301/braid.git").unwrap(),
            ("github.com".into(), "samsamurai301".into(), "braid".into())
        );
        assert_eq!(
            parse_remote("https://gitlab.example.com/group/sub/app").unwrap(),
            (
                "gitlab.example.com".into(),
                "group/sub".into(),
                "app".into()
            )
        );
        assert_eq!(
            parse_remote("ssh://git@github.com:22/a/b.git").unwrap().0,
            "github.com"
        );
        assert!(parse_remote("/srv/repos/x.git").is_none());
        let f = detect(
            &[
                ("upstream".into(), "https://gitlab.com/x/y".into()),
                ("origin".into(), "git@github.com:a/b.git".into()),
            ],
            Some(
                "[[link]]\npattern = 'JIRA-(\\d+)'\nurl = 'https://jira.example.com/browse/JIRA-$1'\n[[link]]\npattern = 'x'\nurl = 'javascript:alert(1)'\n",
            ),
        );
        assert_eq!(f.kind.as_deref(), Some("github"));
        assert_eq!(f.cli.as_deref(), Some("gh"));
        assert_eq!(f.web_url.as_deref(), Some("https://github.com/a/b"));
        assert_eq!(f.links.len(), 2, "the forge's issues and one safe link");
        assert_eq!(f.links[0].url, "https://github.com/a/b/issues/$1");
    }

    #[test]
    fn pull_request_lists_parse_from_both_clis() {
        let gh = br#"[{"number":7,"title":"Fix cart","headRefName":"fix","baseRefName":"main","author":{"login":"ana"},"state":"OPEN","isDraft":true,"url":"https://github.com/a/b/pull/7","updatedAt":"2026-12-18T10:00:00Z","reviewDecision":"APPROVED"}]"#;
        let p = parse_gh(gh).unwrap();
        assert_eq!(
            (p[0].number, p[0].state.as_str(), p[0].draft),
            (7, "open", true)
        );
        assert_eq!(p[0].review.as_deref(), Some("approved"));
        let glab = br#"[{"iid":3,"title":"Add x","source_branch":"x","target_branch":"main","author":{"username":"bo"},"state":"opened","draft":false,"web_url":"https://gitlab.com/a/b/-/merge_requests/3","updated_at":"2026-12-18"}]"#;
        let m = parse_glab(glab).unwrap();
        assert_eq!((m[0].number, m[0].author.as_str()), (3, "bo"));
        assert!(parse_gh(b"not json").is_err());
    }
}
