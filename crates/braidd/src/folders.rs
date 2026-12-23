//! Adding a workspace from the app, as `braid init <folder>` does: folders
//! worth suggesting, a look at what a folder holds before anything is
//! written, mapping it, and forgetting it again.
//!
//! Suggestions look only where code usually lives. macOS asks the person
//! before an app reads Documents, Desktop or Downloads, so Braid never looks
//! there uninvited; the person can still name such a folder.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::state::AppState;

/// Folders under the home folder where code usually lives.
const CODE_DIRS: &[&str] = &[
    "code",
    "Code",
    "src",
    "dev",
    "Developer",
    "projects",
    "Projects",
    "repos",
    "git",
    "GitHub",
    "github",
    "work",
    "workspace",
    "Workspace",
    "Sites",
];

/// How deep a suggestion looks for repos: enough for `~/code/acme/web`.
const SUGGEST_DEPTH: usize = 3;
/// Repo names shown with a suggestion, so the person knows the folder.
const SAMPLE: usize = 5;

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Suggestion {
    pub path: String,
    /// `~/code`.
    pub display: String,
    pub repos: usize,
    pub sample: Vec<String>,
}

/// Folders of repos under `home` worth offering, most repos first. Folders
/// that overlap a workspace already served (`mapped`) are left out.
pub fn suggest(home: &Path, mapped: &[PathBuf]) -> Vec<Suggestion> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for name in CODE_DIRS {
        // Case-insensitive disks make `code` and `Code` the same folder.
        let Ok(dir) = home.join(name).canonicalize() else {
            continue;
        };
        if !dir.is_dir() || !seen.insert(dir.clone()) {
            continue;
        }
        if mapped
            .iter()
            .any(|m| dir.starts_with(m) || m.starts_with(&dir))
        {
            continue;
        }
        let Ok(found) = braid_ws::discover_repos(&dir, SUGGEST_DEPTH) else {
            continue;
        };
        if found.is_empty() {
            continue;
        }
        out.push(Suggestion {
            path: dir.display().to_string(),
            display: tilde(home, &dir),
            repos: found.len(),
            sample: found.iter().take(SAMPLE).map(|r| r.name.clone()).collect(),
        });
    }
    out.sort_by(|a, b| b.repos.cmp(&a.repos).then_with(|| a.path.cmp(&b.path)));
    out
}

/// `/Users/sam/code` → `~/code`.
fn tilde(home: &Path, path: &Path) -> String {
    let home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    match path.strip_prefix(&home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The path the person typed, `~` opened up. It may not exist yet.
fn expand(input: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Name a folder.".into());
    }
    let path = if input == "~" {
        home.map(Path::to_path_buf)
    } else if let Some(rest) = input.strip_prefix("~/") {
        home.map(|h| h.join(rest))
    } else {
        Some(PathBuf::from(input))
    };
    let Some(path) = path else {
        return Err("HOME isn't set, so name the folder by its full path.".into());
    };
    if !path.is_absolute() {
        return Err(
            "Name the folder by its full path, or start it with ~ for your home folder.".into(),
        );
    }
    Ok(path)
}

/// A folder to make something in, as the person typed it.
pub fn typed_path(input: &str) -> Result<PathBuf, String> {
    expand(input, user_home().as_deref())
}

/// The folder the person named: a full path, or one starting `~`. Returns
/// it canonical, or what to tell them.
pub fn resolve(input: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let input = input.trim();
    let path = expand(input, home)?;
    let canon = path.canonicalize().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("There's no folder at {input}."),
        std::io::ErrorKind::PermissionDenied => format!("Braid isn't allowed to read {input}."),
        _ => format!("Can't open {input}: {e}"),
    })?;
    if !canon.is_dir() {
        return Err(format!(
            "{input} is a file. Name the folder that holds your repos."
        ));
    }
    if canon.parent().is_none() {
        return Err("Name the folder that holds your repos, not the whole disk.".into());
    }
    let home = home.and_then(|h| h.canonicalize().ok());
    if home.as_deref() == Some(canon.as_path()) {
        return Err(
            "Name the folder inside your home folder that holds your repos, like ~/code.".into(),
        );
    }
    Ok(canon)
}

fn user_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

struct Served {
    id: String,
    name: String,
    root: PathBuf,
}

/// The workspaces being served, with their roots.
async fn served(app: &AppState) -> Vec<Served> {
    let handles = app.workspaces.read().await.clone();
    tokio::task::spawn_blocking(move || {
        handles
            .iter()
            .map(|h| {
                let inner = h.lock();
                let root = &inner.ws.root;
                Served {
                    id: h.id.clone(),
                    name: inner.ws.name.clone(),
                    root: root.canonicalize().unwrap_or_else(|_| root.clone()),
                }
            })
            .collect()
    })
    .await
    .unwrap_or_default()
}

pub async fn suggestions(State(app): State<Arc<AppState>>) -> Response {
    let Some(home) = user_home() else {
        return Json(Vec::<Suggestion>::new()).into_response();
    };
    let mapped: Vec<PathBuf> = served(&app).await.into_iter().map(|s| s.root).collect();
    let found = tokio::task::spawn_blocking(move || suggest(&home, &mapped))
        .await
        .unwrap_or_default();
    Json(found).into_response()
}

#[derive(Deserialize)]
pub struct FolderIn {
    path: String,
}

#[derive(Serialize)]
struct RepoOut {
    path: String,
    name: String,
    group: String,
}

#[derive(Serialize)]
struct PreviewOut {
    path: String,
    display: String,
    /// The workspace's name: from its `braid.toml`, else the folder's.
    name: String,
    /// It has a `braid.toml` already; Braid keeps its names and groups.
    has_manifest: bool,
    /// The ID of the served workspace with this root.
    mapped: Option<String>,
    /// A served workspace this folder is inside, or that is inside it.
    overlaps: Option<String>,
    repos: Vec<RepoOut>,
}

/// What mapping a folder would find. Writes nothing.
pub async fn preview(State(app): State<Arc<AppState>>, Json(body): Json<FolderIn>) -> Response {
    let home = user_home();
    let root = match resolve(&body.path, home.as_deref()) {
        Ok(r) => r,
        Err(msg) => return error(StatusCode::BAD_REQUEST, &msg),
    };
    let served = served(&app).await;
    let mapped = served.iter().find(|s| s.root == root).map(|s| s.id.clone());
    let overlaps = served
        .iter()
        .find(|s| s.root != root && (root.starts_with(&s.root) || s.root.starts_with(&root)))
        .map(|s| s.name.clone());
    let r = root.clone();
    let looked = tokio::task::spawn_blocking(move || {
        let found = braid_ws::discover_repos(&r, braid_ws::DEFAULT_DEPTH)?;
        let manifest = r.join(braid_ws::MANIFEST_FILE);
        let name = if manifest.is_file() {
            braid_ws::Manifest::load(&manifest)
                .ok()
                .map(|m| m.workspace.name)
        } else {
            None
        };
        Ok::<_, braid_ws::Error>((found, manifest.is_file(), name))
    })
    .await;
    let (found, has_manifest, name) = match looked {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return error(StatusCode::BAD_REQUEST, &unreadable(&e)),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Looking failed."),
    };
    let folder = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Json(PreviewOut {
        path: root.display().to_string(),
        display: home.map_or_else(|| root.display().to_string(), |h| tilde(&h, &root)),
        name: name.unwrap_or(folder),
        has_manifest,
        mapped,
        overlaps,
        repos: found
            .into_iter()
            .map(|r| RepoOut {
                path: r.path,
                name: r.name,
                group: r.group,
            })
            .collect(),
    })
    .into_response()
}

fn unreadable(e: &braid_ws::Error) -> String {
    match e {
        braid_ws::Error::Io { path, source }
            if source.kind() == std::io::ErrorKind::PermissionDenied =>
        {
            format!("Braid isn't allowed to read {}.", path.display())
        }
        other => other.to_string(),
    }
}

/// Maps a folder: writes or updates its `braid.toml`, registers it and
/// starts serving it. A folder already served just answers with its ID.
pub async fn add(State(app): State<Arc<AppState>>, Json(body): Json<FolderIn>) -> Response {
    let root = match resolve(&body.path, user_home().as_deref()) {
        Ok(r) => r,
        Err(msg) => return error(StatusCode::BAD_REQUEST, &msg),
    };
    if let Some(s) = served(&app).await.into_iter().find(|s| s.root == root) {
        return Json(json!({ "id": s.id, "name": s.name, "created": false, "already": true }))
            .into_response();
    }
    let home = app.home.clone();
    let r = root.clone();
    let report = tokio::task::spawn_blocking(move || {
        braid_ws::init_workspace(&r, braid_ws::DEFAULT_DEPTH, &home)
    })
    .await;
    let report = match report {
        Ok(Ok(rep)) => rep,
        Ok(Err(e @ braid_ws::Error::NoRepos(_))) => {
            return error(StatusCode::BAD_REQUEST, &e.to_string());
        }
        Ok(Err(e)) => return error(StatusCode::INTERNAL_SERVER_ERROR, &unreadable(&e)),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Mapping failed."),
    };
    app.load_registry().await;
    let id = report.manifest.workspace.id.clone();
    if app.find(&id).await.is_none() {
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Braid wrote braid.toml but couldn't open the workspace. braidd's log says why.",
        );
    }
    let repos: usize = report.manifest.groups.iter().map(|g| g.repos.len()).sum();
    (
        StatusCode::CREATED,
        Json(json!({
            "id": id,
            "name": report.manifest.workspace.name,
            "created": report.created,
            "already": false,
            "repos": repos,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub struct ForgetIn {
    ws: String,
}

/// Stops mapping a workspace. Its folder, repos and `braid.toml` stay as
/// they are, so adding the folder again brings back the same workspace.
pub async fn forget(State(app): State<Arc<AppState>>, Json(body): Json<ForgetIn>) -> Response {
    let Some(h) = app.find(&body.ws).await else {
        return error(StatusCode::NOT_FOUND, "No such workspace.");
    };
    // The registry first: if it can't be saved, nothing has changed.
    let home = app.home.clone();
    let id = h.id.clone();
    let saved = tokio::task::spawn_blocking(move || {
        let mut reg = braid_ws::Registry::load(&home)?;
        reg.workspaces.retain(|w| w.id != id);
        reg.save(&home)
    })
    .await;
    match saved {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "Forgetting failed."),
    }
    app.workspaces.write().await.retain(|w| w.id != h.id);
    h.close();
    app.worktrees.forget(&h.id);
    Json(json!({ "forgotten": h.id })).into_response()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir.join(".git")).unwrap();
    }

    #[test]
    fn suggests_folders_of_repos_where_code_lives_and_nowhere_else() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        repo(&home.join("code/web"));
        repo(&home.join("code/api"));
        repo(&home.join("code/acme/sdk"));
        repo(&home.join("projects/site"));
        std::fs::create_dir_all(home.join("src/empty")).unwrap();
        // Never looked into uninvited.
        repo(&home.join("Documents/secret"));
        repo(&home.join("Desktop/demo"));

        let got = suggest(&home, &[]);
        let shown: Vec<(&str, usize)> = got.iter().map(|s| (s.display.as_str(), s.repos)).collect();
        assert_eq!(shown, vec![("~/code", 3), ("~/projects", 1)]);
        assert_eq!(got[0].sample, vec!["sdk", "api", "web"]);

        // A folder already mapped, or overlapping one, isn't offered.
        let got = suggest(&home, &[home.join("code/acme")]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].display, "~/projects");
    }

    #[test]
    fn resolves_what_the_person_typed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        std::fs::create_dir_all(home.join("code")).unwrap();
        std::fs::write(home.join("notes.txt"), "x").unwrap();
        let h = Some(home.as_path());

        assert_eq!(resolve(" ~/code ", h).unwrap(), home.join("code"));
        let full = home.join("code").display().to_string();
        assert_eq!(resolve(&full, h).unwrap(), home.join("code"));

        for (input, says) in [
            ("", "Name a folder."),
            ("code", "full path"),
            ("~/nope", "no folder at ~/nope"),
            ("~/notes.txt", "is a file"),
            ("~", "inside your home folder"),
            ("/", "not the whole disk"),
        ] {
            let err = resolve(input, h).unwrap_err();
            assert!(err.contains(says), "{input}: {err}");
        }
        assert!(resolve("~/code", None).unwrap_err().contains("HOME"));
    }

    #[test]
    fn shortens_paths_under_home() {
        let home = Path::new("/no/such/home");
        assert_eq!(tilde(home, Path::new("/no/such/home/code")), "~/code");
        assert_eq!(tilde(home, Path::new("/elsewhere")), "/elsewhere");
    }
}
