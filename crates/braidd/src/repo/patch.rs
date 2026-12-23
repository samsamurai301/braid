//! Patches: any diff the client shows as text to copy or a file to save,
//! and a patch from elsewhere checked and applied to the files on disk.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use braid_git::Repo;
use braid_git::diff::DiffSpec;
use serde::Deserialize;
use serde_json::json;

use super::reads::spec_of;
use super::undo::Plan;
use super::{At, Write, err, git_err, read, run_write, target};
use crate::state::AppState;

type Ids = UrlPath<(String, String)>;

macro_rules! resolve {
    ($app:expr, $ids:expr, $wt:expr) => {{
        let UrlPath((ws, repo)) = $ids;
        match target(&$app, &ws, &repo, $wt).await {
            Ok(t) => t,
            Err(r) => return r,
        }
    }};
}

#[derive(Deserialize)]
pub struct PatchParams {
    wt: Option<String>,
    from: Option<String>,
    sha: Option<String>,
    base: Option<String>,
    index: Option<u32>,
    parent: Option<usize>,
    /// The files to keep, as a JSON list: a name can hold any character.
    paths: Option<String>,
}

fn made(repo: &Repo, spec: &DiffSpec, paths: &[String]) -> braid_git::Result<Vec<u8>> {
    let patch = repo.patch(spec, paths)?;
    if patch.is_empty() {
        return Err(braid_git::Error::Invalid(
            "There's nothing to put in a patch: no file changes here.".into(),
        ));
    }
    Ok(patch)
}

pub async fn get(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(p): Query<PatchParams>,
) -> Response {
    let t = resolve!(app, ids, p.wt);
    let from = p.from.as_deref().unwrap_or("work");
    let spec = match spec_of(from, p.sha, p.base, p.index, p.parent) {
        Ok(s) => s,
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let paths: Vec<String> = match p.paths.as_deref().map(serde_json::from_str) {
        None => Vec::new(),
        Some(Ok(list)) => list,
        Some(Err(_)) => return err(StatusCode::UNPROCESSABLE_ENTITY, "`paths` is a JSON list."),
    };
    let at = t.at.clone();
    let text =
        tokio::task::spawn_blocking(move || Repo::open(&at).and_then(|r| made(&r, &spec, &paths)))
            .await;
    match text {
        Ok(Ok(bytes)) => {
            let plain = HeaderValue::from_static("text/plain; charset=utf-8");
            ([(header::CONTENT_TYPE, plain)], bytes).into_response()
        }
        Ok(Err(e)) => git_err(e, None),
        Err(_) => err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    }
}

#[derive(Deserialize)]
pub struct SaveIn {
    from: String,
    sha: Option<String>,
    base: Option<String>,
    index: Option<u32>,
    parent: Option<usize>,
    #[serde(default)]
    paths: Vec<String>,
    /// The file to write, `~` for home allowed. It must not exist yet.
    to: String,
}

pub async fn save(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<SaveIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let refuse = |e: &str| err(StatusCode::UNPROCESSABLE_ENTITY, e);
    let to = match crate::folders::typed_path(&b.to) {
        Ok(p) => p,
        Err(e) => return refuse(&e),
    };
    // A patch is all this may write, and only as a new file.
    if !to.extension().is_some_and(|e| e == "patch" || e == "diff") {
        return refuse("Give the file a name that ends in .patch or .diff.");
    }
    let spec = match spec_of(&b.from, b.sha, b.base, b.index, b.parent) {
        Ok(s) => s,
        Err(e) => return refuse(&e),
    };
    read(&t, move |r| {
        let patch = made(r, &spec, &b.paths)?;
        write_new(&to, &patch).map_err(braid_git::Error::Invalid)?;
        Ok(json!({ "ok": true, "file": to, "bytes": patch.len() }))
    })
    .await
}

fn write_new(to: &PathBuf, bytes: &[u8]) -> Result<(), String> {
    use std::io::{ErrorKind, Write};
    let shown = to.display();
    let mut file = std::fs::File::create_new(to).map_err(|e| match e.kind() {
        ErrorKind::AlreadyExists => format!("{shown} exists already. Choose another name."),
        ErrorKind::NotFound => format!("There's no folder to put {shown} in."),
        _ => format!("Braid can't write {shown}: {e}"),
    })?;
    file.write_all(bytes)
        .map_err(|e| format!("Braid can't write {shown}: {e}"))
}

/// A patch as text or, when it isn't UTF-8, as base64.
#[derive(Deserialize)]
pub struct PatchIn {
    #[serde(default)]
    patch: Option<String>,
    #[serde(default)]
    base64: Option<String>,
}

impl PatchIn {
    fn bytes(self) -> Result<Vec<u8>, &'static str> {
        let bytes = match (self.patch, self.base64) {
            (Some(text), _) => text.into_bytes(),
            (None, Some(b)) => base64::engine::general_purpose::STANDARD
                .decode(b)
                .map_err(|_| "That isn't base64.")?,
            (None, None) => Vec::new(),
        };
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Err("There's no patch there: it's empty.");
        }
        Ok(bytes)
    }
}

pub async fn check(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PatchIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    match b.bytes() {
        Ok(patch) => read(&t, move |r| r.check_patch(&patch)).await,
        Err(e) => err(StatusCode::UNPROCESSABLE_ENTITY, e),
    }
}

pub async fn apply(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PatchIn>,
) -> Response {
    let t = resolve!(app, ids, at.wt);
    let patch = match b.bytes() {
        Ok(p) => Arc::new(p),
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, e),
    };
    // Undo needs to know which files to keep a copy of.
    let (dir, text) = (t.at.clone(), patch.clone());
    let paths =
        tokio::task::spawn_blocking(move || Repo::open(&dir).and_then(|r| r.patch_paths(&text)))
            .await;
    let paths = match paths {
        Ok(Ok(p)) => p,
        Ok(Err(e)) => return git_err(e, None),
        Err(_) => return err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped."),
    };
    let write = Write {
        title: "Apply a patch".into(),
        command: "git apply".into(),
        plan: Plan::Files(paths),
    };
    run_write(app, t, write, move |r, live| {
        let text = r.apply_patch(&patch, live)?;
        super::tools::done(r, text)
    })
    .await
}
