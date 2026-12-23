//! G6 routes: Git LFS, Git Flow, statistics, stale branches, conflict
//! prediction, stash rename, external tools, open in, and init.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::Repo;
use braid_git::flow::FlowSetup;
use braid_git::ops::Outcome;
use braid_git::predict::Ask;
use serde::Deserialize;
use serde_json::json;

use super::editor;
use super::undo::Plan;
use super::{At, OPENING, Target, Write, err, git_err, read, run_beside, run_write, target};
use crate::state::AppState;

type Ids = UrlPath<(String, String)>;

async fn tgt(app: &AppState, ids: Ids, wt: Option<String>) -> Result<Target, Response> {
    let (ws, repo) = ids.0;
    target(app, &ws, &repo, wt).await
}

macro_rules! resolve {
    ($app:expr, $ids:expr, $wt:expr) => {
        match tgt(&$app, $ids, $wt).await {
            Ok(t) => t,
            Err(r) => return r,
        }
    };
}

fn w(title: impl Into<String>, command: impl Into<String>, plan: Plan) -> Write {
    Write {
        title: title.into(),
        command: command.into(),
        plan,
    }
}

// Git LFS ----------------------------------------------------------------

pub async fn lfs(State(app): State<Arc<AppState>>, ids: Ids, Query(at): Query<At>) -> Response {
    let t = resolve!(app, ids, at.wt);
    read(&t, |r| r.lfs_info()).await
}

pub async fn lfs_locks(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    read(&t, |r| {
        Ok(json!({ "locks": r.lfs_locks(braid_git::run::Live::quiet())? }))
    })
    .await
}

#[derive(Deserialize)]
pub struct LfsIn {
    action: String,
    #[serde(default)]
    pattern: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    force: bool,
}

pub async fn lfs_write(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<LfsIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let title = match b.action.as_str() {
        "install" => "Set up Git LFS".to_string(),
        "track" => format!("Track {} with Git LFS", b.pattern.as_deref().unwrap_or("")),
        "untrack" => format!("Stop tracking {}", b.pattern.as_deref().unwrap_or("")),
        "lock" => format!("Lock {}", b.path.as_deref().unwrap_or("")),
        "unlock" => format!("Unlock {}", b.path.as_deref().unwrap_or("")),
        "prune" => "Prune old Git LFS files".to_string(),
        "pull" => "Download Git LFS files".to_string(),
        other => format!("Git LFS: {other}"),
    };
    let plan = match b.action.as_str() {
        "track" | "untrack" => Plan::Files(vec![".gitattributes".into()]),
        _ => Plan::None,
    };
    run_write(app, t, w(title, "git lfs", plan), move |r, live| {
        r.lfs(
            &b.action,
            b.pattern.as_deref(),
            b.path.as_deref(),
            b.force,
            live,
        )
    })
    .await
}

// Git Flow -----------------------------------------------------------------

pub async fn flow(State(app): State<Arc<AppState>>, ids: Ids, Query(at): Query<At>) -> Response {
    let t = resolve!(app, ids, at.wt);
    read(&t, |r| r.flow()).await
}

#[derive(Deserialize)]
pub struct FlowInitIn {
    main: String,
    develop: String,
    #[serde(default = "feature")]
    feature: String,
    #[serde(default = "release")]
    release: String,
    #[serde(default = "hotfix")]
    hotfix: String,
    #[serde(default)]
    version_tag: String,
}

fn feature() -> String {
    "feature/".into()
}
fn release() -> String {
    "release/".into()
}
fn hotfix() -> String {
    "hotfix/".into()
}

pub async fn flow_init(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<FlowInitIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let setup = FlowSetup {
        main: b.main.trim().into(),
        develop: b.develop.trim().into(),
        feature: b.feature.trim().into(),
        release: b.release.trim().into(),
        hotfix: b.hotfix.trim().into(),
        version_tag: b.version_tag.trim().into(),
    };
    run_write(
        app,
        t,
        w("Set up Git Flow", "git config gitflow.*", Plan::Repo),
        move |r, live| r.flow_init(&setup, live),
    )
    .await
}

#[derive(Deserialize)]
pub struct FlowStartIn {
    kind: String,
    name: String,
    #[serde(default)]
    base: Option<String>,
}

pub async fn flow_start(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<FlowStartIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let title = format!("Start {} {}", b.kind, b.name.trim());
    run_write(
        app,
        t,
        w(title, "git switch -c", Plan::Repo),
        move |r, live| r.flow_start(&b.kind, &b.name, b.base.as_deref(), live),
    )
    .await
}

#[derive(Deserialize)]
pub struct FlowFinishIn {
    kind: String,
    name: String,
    #[serde(default)]
    tag_message: Option<String>,
    #[serde(default)]
    keep_branch: bool,
}

pub async fn flow_finish(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<FlowFinishIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let title = format!("Finish {} {}", b.kind, b.name.trim());
    run_write(
        app,
        t,
        w(title, "git merge --no-ff", Plan::Repo),
        move |r, live| {
            r.flow_finish(
                &b.kind,
                &b.name,
                b.tag_message.as_deref(),
                b.keep_branch,
                live,
            )
        },
    )
    .await
}

// Statistics, stale branches, prediction ----------------------------------

#[derive(Deserialize, Default)]
pub struct StatsIn {
    wt: Option<String>,
    days: Option<u32>,
}

pub async fn stats(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(p): Query<StatsIn>,
) -> Response {
    let t = resolve!(app, ids, p.wt);
    let app2 = app.clone();
    let days = p.days.filter(|d| *d > 0);
    read(&t, move |r| {
        let marks = app2.repos.ai_marks(r);
        r.stats(days, |sha| marks.contains(sha))
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct StaleIn {
    wt: Option<String>,
    into: Option<String>,
}

pub async fn stale(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(p): Query<StaleIn>,
) -> Response {
    let t = resolve!(app, ids, p.wt);
    let into = p.into.filter(|i| !i.trim().is_empty());
    read(&t, move |r| {
        let into = match into {
            Some(i) => i,
            None => r.default_branch()?.ok_or_else(|| {
                braid_git::Error::Invalid("Name the branch to compare with.".into())
            })?,
        };
        r.stale_branches(&into)
    })
    .await
}

#[derive(Deserialize, Default)]
pub struct PredictIn {
    wt: Option<String>,
    op: String,
    /// None for several commits, and for a rebase from the first one.
    rev: Option<String>,
    /// SHAs with commas between them.
    revs: Option<String>,
    mainline: Option<u32>,
}

pub async fn predict(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(p): Query<PredictIn>,
) -> Response {
    let t = resolve!(app, ids, p.wt);
    let revs: Vec<String> = p
        .revs
        .unwrap_or_default()
        .split(',')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    let rev = p.rev.filter(|r| !r.trim().is_empty());
    read(&t, move |r| {
        r.predict(&Ask {
            op: &p.op,
            rev: rev.as_deref(),
            revs: &revs,
            mainline: p.mainline,
        })
    })
    .await
}

#[derive(Deserialize)]
pub struct PushSubmodulesIn {
    wt: Option<String>,
    remote: String,
    /// With commas between them.
    branches: String,
}

/// The submodules to push before these branches go to `remote`.
pub async fn push_submodules(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(p): Query<PushSubmodulesIn>,
) -> Response {
    let t = resolve!(app, ids, p.wt);
    let names = p.branches.split(',').filter(|b| !b.is_empty());
    let names: Vec<String> = names.map(str::to_string).collect();
    read(&t, move |r| {
        let submodules = r.submodules_not_pushed(&p.remote, &names)?;
        Ok(json!({ "submodules": submodules }))
    })
    .await
}

#[derive(Deserialize)]
pub struct SubmoduleOpenIn {
    path: String,
}

/// Makes a submodule a repo of the workspace, unless it's one already, and
/// answers which. It's the repo's own checkout that has it, also when asked
/// from a linked worktree: that one goes away again.
pub async fn submodule_open(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Json(b): Json<SubmoduleOpenIn>,
) -> Response {
    let ws = ids.0.0.clone();
    let t = resolve!(app, ids, None);
    let (at, path) = (t.at.clone(), b.path.clone());
    let known = move || Repo::open(&at)?.submodules();
    let list = match tokio::task::spawn_blocking(known).await {
        Ok(Ok(list)) => list,
        Ok(Err(e)) => return git_err(e, None),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    };
    if !list.iter().any(|s| s.path == path) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("This repo has no submodule {path}."),
        );
    }
    let dir = t.at.join(&path);
    if !dir.join(".git").exists() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("{path} isn't checked out yet. Update it first."),
        );
    }
    let added = super::writes::add_to_workspace(&app, &ws, &dir).await;
    let dir = super::canonical(&dir);
    let repos = match app.find(&ws).await {
        Some(h) => h.lock().ws.repos(),
        None => Vec::new(),
    };
    match repos.iter().find(|r| super::canonical(&r.root) == dir) {
        Some(r) => Json(json!({ "repo": r.id.to_string(), "name": r.name, "added": added }))
            .into_response(),
        None => err(
            StatusCode::UNPROCESSABLE_ENTITY,
            &format!("Braid couldn't add {path} to this workspace."),
        ),
    }
}

#[derive(Deserialize)]
pub struct StashRenameIn {
    index: u32,
    message: String,
}

pub async fn stash_rename(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<StashRenameIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let title = format!("Rename stash {}", b.index);
    run_write(
        app,
        t,
        w(title, "git stash store", Plan::StashList),
        move |r, live| r.stash_rename(b.index, &b.message, live),
    )
    .await
}

// External tools and open in -------------------------------------------------

#[derive(Deserialize)]
pub struct ExternalIn {
    kind: String,
    path: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    sha: Option<String>,
}

pub async fn external(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<ExternalIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    if !super::reads::safe_rel(&b.path) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That path isn't inside the repo.",
        );
    }
    let kind = if b.kind == "merge" { "merge" } else { "diff" };
    let title = format!("Open {} in the {kind} tool", b.path);
    let command = format!("git {kind}tool");
    // Said at once, not from an activity that ends straight away.
    let at = t.at.clone();
    let set = tokio::task::spawn_blocking(move || Repo::open(&at)?.external_tool_set(kind)).await;
    match set {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return git_err(e, None),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    }
    run_beside(
        app,
        t,
        w(title, command, Plan::None),
        Some(OPENING),
        move |r, live| {
            r.external_tool(
                kind,
                &b.path,
                b.from.as_deref().unwrap_or("work"),
                b.sha.as_deref(),
                live,
            )
        },
    )
    .await
}

#[derive(Deserialize)]
pub struct OpenIn {
    what: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    line: Option<u32>,
}

/// What `open` runs on this machine, found or not. For an editor, only the
/// system's own way: `editor` looks for a better one first.
pub fn open_plan(
    what: &str,
    target: &Path,
    dir: &Path,
    mac: bool,
    has: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let p = target.display().to_string();
    let d = dir.display().to_string();
    match what {
        "files" if mac => Some(if target.is_dir() {
            vec!["open".into(), p]
        } else {
            vec!["open".into(), "-R".into(), p]
        }),
        "files" => has("xdg-open").then(|| vec!["xdg-open".into(), d]),
        "terminal" if mac => {
            let app = std::env::var("BRAID_TERMINAL").unwrap_or_else(|_| "Terminal".into());
            Some(vec!["open".into(), "-a".into(), app, d])
        }
        "terminal" => {
            if let Ok(t) = std::env::var("TERMINAL")
                && has(&t)
            {
                return Some(vec![t]);
            }
            if has("gnome-terminal") {
                Some(vec![
                    "gnome-terminal".into(),
                    format!("--working-directory={d}"),
                ])
            } else if has("konsole") {
                Some(vec!["konsole".into(), "--workdir".into(), d])
            } else if has("x-terminal-emulator") {
                Some(vec!["x-terminal-emulator".into()])
            } else {
                None
            }
        }
        "editor" => {
            if mac {
                Some(vec!["open".into(), "-t".into(), p])
            } else if has("xdg-open") {
                Some(vec!["xdg-open".into(), p])
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Whether `bin` is on PATH or in the usual install folders.
pub fn on_path(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        let p = PathBuf::from(bin);
        return p.is_file().then_some(p);
    }
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join(".claude/local"));
        dirs.push(home.join(".cargo/bin"));
    }
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    dirs.into_iter().map(|d| d.join(bin)).find(|p| p.is_file())
}

pub async fn open(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<OpenIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    // A path in the checkout, or the folder of one of the repo's worktrees.
    let target = match b.path.as_deref().filter(|p| !p.is_empty()) {
        None => t.at.clone(),
        Some(p) if super::reads::safe_rel(p) => t.at.join(p),
        Some(p) => match super::target(&app, &t.ws, &t.repo, Some(p.to_string())).await {
            Ok(wt) if Path::new(p).is_absolute() => wt.at,
            _ => {
                return err(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "That path isn't inside the repo.",
                );
            }
        },
    };
    let dir = if target.is_dir() {
        target.clone()
    } else {
        target
            .parent()
            .map_or_else(|| t.at.clone(), Path::to_path_buf)
    };
    let mut opened = "Opened.".to_string();
    let mut argv = None;
    if b.what == "editor" {
        let (home, at, file, line) = (app.home.clone(), t.at.clone(), target.clone(), b.line);
        let chosen = tokio::task::spawn_blocking(move || {
            let repo = Repo::open(&at).map_err(|e| e.to_string())?;
            let said = editor::said(&home, &repo)?;
            editor::choose(&said, &file, line, editor::locate)
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
        match chosen {
            Ok(c) => {
                if let Some(c) = c {
                    opened = format!("Opened in {}.", c.name);
                    argv = Some(c.argv);
                }
            }
            Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
        }
    }
    let argv = argv.or_else(|| {
        let mac = cfg!(target_os = "macos");
        open_plan(&b.what, &target, &dir, mac, |bin| on_path(bin).is_some())
    });
    let Some(argv) = argv else {
        let msg = match b.what.as_str() {
            "terminal" => "Braid can't find a terminal to open. Set TERMINAL to one.",
            "editor" => {
                "Braid can't find an editor. Install VS Code, Cursor, Zed or Sublime Text, or set one up to open text files."
            }
            _ => "Braid can't open that here.",
        };
        return err(StatusCode::UNPROCESSABLE_ENTITY, msg);
    };
    let program = on_path(&argv[0]).unwrap_or_else(|| PathBuf::from(&argv[0]));
    let spawned = std::process::Command::new(program)
        .args(&argv[1..])
        .current_dir(&dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match spawned {
        Ok(_) => Json(json!({ "ok": true, "message": opened })).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Braid couldn't run {}: {e}", argv[0]),
        ),
    }
}

// Ignore-file templates -------------------------------------------------------

pub async fn ignore_templates() -> Response {
    let list: Vec<_> = braid_git::ignore::templates()
        .iter()
        .map(|t| json!({ "id": t.id, "name": t.name, "lines": t.lines }))
        .collect();
    Json(json!({ "templates": list })).into_response()
}

#[derive(Deserialize)]
pub struct TemplateIn {
    id: String,
    #[serde(default, rename = "where")]
    place: Option<String>,
}

pub async fn ignore_template(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<TemplateIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let local = b.place.as_deref() == Some("exclude");
    let name = braid_git::ignore::templates()
        .iter()
        .find(|x| x.id == b.id)
        .map_or(b.id.as_str(), |x| x.name)
        .to_string();
    let title = format!("Ignore what {name} leaves behind");
    // A .gitignore edit can be undone like a discard.
    let plan = if local {
        Plan::None
    } else {
        Plan::Files(vec![".gitignore".into()])
    };
    run_write(
        app,
        t,
        w(title, "edit .gitignore", plan),
        move |r, _live| {
            let n = r.ignore_template(&b.id, local)?;
            let words = match n {
                0 => "Nothing to add: every line is there already.".to_string(),
                1 => "Added 1 line.".to_string(),
                n => format!("Added {n} lines."),
            };
            done(r, words)
        },
    )
    .await
}

// Init ------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct InitIn {
    path: String,
    #[serde(default)]
    ws: Option<String>,
}

pub async fn init(State(app): State<Arc<AppState>>, Json(b): Json<InitIn>) -> Response {
    let path = match crate::folders::typed_path(&b.path) {
        Ok(p) => p,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    if path.join(".git").exists() {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That folder is already a repository.",
        );
    }
    let act = app.repos.activities.start_fixed(
        &app.repos.events,
        b.ws.as_deref().unwrap_or_default(),
        "",
        &format!("Create a repository in {}", path.display()),
    );
    let (p, worker) = (path.clone(), act.clone());
    let made =
        tokio::task::spawn_blocking(move || worker.watch(|| braid_git::remote::init(&p))).await;
    let id = act.id();
    match made {
        Ok(Ok(())) => {
            act.finish("ok", None);
            let path = path.canonicalize().unwrap_or(path);
            let added = match b.ws {
                Some(ws) => super::writes::add_to_workspace(&app, &ws, &path).await,
                None => false,
            };
            Json(json!({ "ok": true, "path": path.display().to_string(), "added": added }))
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

/// A finished outcome with only output, for writes that don't run git.
pub fn done(repo: &Repo, output: String) -> braid_git::Result<Outcome> {
    Ok(Outcome {
        ok: true,
        output,
        conflicts: Vec::new(),
        sha: repo.head()?.sha,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_picks_what_this_machine_has() {
        let file = Path::new("/w/web/src/a.ts");
        let dir = Path::new("/w/web/src");
        let none = |_: &str| false;
        assert_eq!(
            open_plan("editor", file, dir, true, none).unwrap(),
            vec!["open", "-t", "/w/web/src/a.ts"]
        );
        assert_eq!(
            open_plan("files", file, dir, true, none).unwrap(),
            vec!["open", "-R", "/w/web/src/a.ts"]
        );
        assert!(open_plan("editor", file, dir, false, none).is_none());
        let gnome = |b: &str| b == "gnome-terminal";
        assert_eq!(
            open_plan("terminal", file, dir, false, gnome).unwrap(),
            vec!["gnome-terminal", "--working-directory=/w/web/src"]
        );
        assert!(open_plan("explode", file, dir, true, none).is_none());
    }
}

// Tags ---------------------------------------------------------------------

#[derive(Deserialize)]
pub struct TagIn {
    wt: Option<String>,
    name: String,
}

pub async fn tag(State(app): State<Arc<AppState>>, ids: Ids, Query(p): Query<TagIn>) -> Response {
    let t = resolve!(app, ids, p.wt);
    read(&t, move |r| r.tag_info(&p.name)).await
}
