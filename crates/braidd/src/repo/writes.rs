//! Writes for the Repository view. Each one says what it is (for the
//! activity panel) and what it will move (for undo), then runs through
//! [`run_write`].

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use braid_git::Repo;
use braid_git::ops::{
    CommitOpts, FastForward, LinesAction, LinesFrom, LinesRequest, OpAction, Outcome, ResetMode,
    StashOpts, Take,
};
use braid_git::rebase::{RebaseOpts, Step, StepAction};
use braid_git::remote::{BranchPush, Force, PushOpts};
use braid_git::run::Live;
use serde::Deserialize;
use serde_json::json;

use super::undo::Plan;
use super::{At, Target, Write, err, git_err, run_beside, run_write, target};
use crate::state::AppState;

type Ids = UrlPath<(String, String)>;

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

fn ok_outcome(repo: &Repo, output: String) -> braid_git::Result<Outcome> {
    Ok(Outcome {
        ok: true,
        output,
        conflicts: Vec::new(),
        sha: repo.head()?.sha,
    })
}

async fn tgt(app: &AppState, (ws, repo): (String, String), at: At) -> Result<Target, Response> {
    target(app, &ws, &repo, at.wt).await
}

macro_rules! resolve {
    ($app:expr, $ids:expr, $at:expr) => {
        match tgt(&$app, $ids.0, $at).await {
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

/// Reads something before a write decides its plan.
async fn peek<T: Send + 'static>(
    t: &Target,
    f: impl FnOnce(&Repo) -> braid_git::Result<T> + Send + 'static,
) -> Result<T, Response> {
    let (at, opened) = (t.at.clone(), t.opened.clone());
    match tokio::task::spawn_blocking(move || opened.with(&at, f)).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(git_err(e, None)),
        Err(_) => Err(err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Braid's worker stopped.",
        )),
    }
}

// Staging ------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PathsIn {
    paths: Vec<String>,
    all: bool,
}

pub async fn stage(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PathsIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = if b.all {
        "Stage all changes".to_string()
    } else {
        format!("Stage {}", plural(b.paths.len(), "file", "files"))
    };
    run_write(
        app,
        t,
        w(title, "git add -A", Plan::None),
        move |r, live| r.stage(&b.paths, b.all, live),
    )
    .await
}

pub async fn unstage(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PathsIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = if b.all {
        "Unstage everything".to_string()
    } else {
        format!("Unstage {}", plural(b.paths.len(), "file", "files"))
    };
    run_write(
        app,
        t,
        w(title, "git restore --staged", Plan::None),
        move |r, live| r.unstage(&b.paths, b.all, live),
    )
    .await
}

pub async fn discard(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PathsIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let paths = if b.all {
        match peek(&t, |r| {
            Ok(r.status()?
                .files
                .into_iter()
                .filter(|f| f.conflict.is_none() && (f.unstaged() || f.untracked()))
                .map(|f| f.path)
                .collect::<Vec<_>>())
        })
        .await
        {
            Ok(p) => p,
            Err(r) => return r,
        }
    } else {
        b.paths
    };
    let title = format!(
        "Discard changes to {}",
        plural(paths.len(), "file", "files")
    );
    let plan = Plan::Files(paths.clone());
    run_write(
        app,
        t,
        w(title, "git restore --worktree", plan),
        move |r, live| r.discard(&paths, live),
    )
    .await
}

#[derive(Deserialize)]
pub struct LinesIn {
    path: String,
    from: String,
    action: String,
    key: String,
    lines: Vec<(usize, usize)>,
    /// The context lines the diff was shown with.
    #[serde(default)]
    context: Option<u32>,
    /// The whitespace setting it was shown with; only `none` can be staged.
    #[serde(default)]
    ws: Option<String>,
}

pub async fn lines(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<LinesIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let from = match b.from.as_str() {
        "work" => LinesFrom::Work,
        "index" => LinesFrom::Index,
        _ => {
            return err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Lines come from `work` or `index`.",
            );
        }
    };
    let action = match b.action.as_str() {
        "stage" => LinesAction::Stage,
        "unstage" => LinesAction::Unstage,
        "discard" => LinesAction::Discard,
        _ => {
            return err(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Stage, unstage or discard.",
            );
        }
    };
    if b.ws.as_deref().is_some_and(|w| w != "none") {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Show whitespace changes to stage, unstage or discard single lines.",
        );
    }
    let n = b.lines.len();
    let verb = match action {
        LinesAction::Stage => "Stage",
        LinesAction::Unstage => "Unstage",
        LinesAction::Discard => "Discard",
    };
    let title = format!("{verb} {} in {}", plural(n, "line", "lines"), b.path);
    let plan = if action == LinesAction::Discard {
        Plan::Files(vec![b.path.clone()])
    } else {
        Plan::None
    };
    run_write(
        app,
        t,
        w(title, "git apply --cached", plan),
        move |r, live| {
            r.apply_lines(
                &LinesRequest {
                    path: &b.path,
                    from,
                    action,
                    key: &b.key,
                    chosen: &b.lines,
                    context: b.context.unwrap_or(3),
                },
                live,
            )
        },
    )
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct CommitIn {
    message: String,
    amend: bool,
    signoff: bool,
    sign: Option<bool>,
    no_verify: bool,
    allow_empty: bool,
}

pub async fn commit(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<CommitIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let subject = b
        .message
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .to_string();
    let title = if b.amend && subject.is_empty() {
        "Amend the last commit".to_string()
    } else if b.amend {
        format!("Amend: {subject}")
    } else {
        format!("Commit: {subject}")
    };
    let opts = CommitOpts {
        message: b.message,
        amend: b.amend,
        signoff: b.signoff,
        sign: b.sign,
        no_verify: b.no_verify,
        allow_empty: b.allow_empty,
    };
    let plan = Plan::Head {
        soft: true,
        snapshot: false,
    };
    run_write(app, t, w(title, "git commit", plan), move |r, live| {
        r.commit(&opts, live)
    })
    .await
}

// Checkout and branches -------------------------------------------------

#[derive(Deserialize)]
pub struct CheckoutIn {
    rev: String,
    #[serde(default)]
    create: Option<String>,
    #[serde(default)]
    track: bool,
    /// Take local changes along when they're in the way.
    #[serde(default)]
    stash: bool,
}

fn switching(made: Option<String>, stash: bool) -> Plan {
    if stash {
        Plan::Switch { made }
    } else {
        Plan::Checkout { made }
    }
}

pub async fn checkout(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<CheckoutIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let create = b.create.filter(|c| !c.trim().is_empty());
    let title = match &create {
        Some(c) => format!("Check out {} as {c}", b.rev),
        None => format!("Check out {}", b.rev),
    };
    let plan = switching(create.clone(), b.stash);
    run_write(app, t, w(title, "git switch", plan), move |r, live| {
        if b.stash {
            r.checkout_with_changes(&b.rev, create.as_deref(), b.track, live)
        } else {
            r.checkout(&b.rev, create.as_deref(), b.track, live)
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct BranchCreateIn {
    name: String,
    #[serde(default = "head")]
    at: String,
    #[serde(default)]
    checkout: bool,
    /// With `checkout`: take local changes along when they're in the way.
    #[serde(default)]
    stash: bool,
}

fn head() -> String {
    "HEAD".into()
}

pub async fn branch_create(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<BranchCreateIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let name = b.name.trim().to_string();
    let plan = if b.checkout {
        switching(Some(name.clone()), b.stash)
    } else {
        Plan::Refs(vec![format!("refs/heads/{name}")])
    };
    let title = format!("Create branch {name}");
    run_write(app, t, w(title, "git branch", plan), move |r, live| {
        let at = if b.at.trim().is_empty() {
            "HEAD"
        } else {
            b.at.trim()
        };
        match r.branch_create(&name, at, b.checkout, live) {
            Err(braid_git::Error::InTheWay(_)) if b.stash => {
                r.checkout_with_changes(at, Some(&name), false, live)
            }
            done => done,
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct RenameIn {
    from: String,
    to: String,
    /// The branch on a remote it tracks (`origin/feat`), to rename too.
    #[serde(default)]
    on_remote: Option<String>,
}

pub async fn branch_rename(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RenameIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let to = b.to.trim().to_string();
    let title = format!("Rename {} to {to}", b.from);
    let plan = Plan::Rename {
        from: b.from.clone(),
        to: to.clone(),
    };
    let command = match b.on_remote {
        Some(_) => "git push, git branch -m",
        None => "git branch -m",
    };
    run_write(app, t, w(title, command, plan), move |r, live| {
        match &b.on_remote {
            Some(there) => r.branch_rename_both(&b.from, &to, there, live),
            None => r.branch_rename(&b.from, &to, live),
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct NamesIn {
    names: Vec<String>,
    #[serde(default)]
    force: bool,
    /// The branches on remotes that these track (`origin/feat`), to delete
    /// too.
    #[serde(default)]
    on_remotes: Vec<String>,
}

pub async fn branch_delete(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<NamesIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = match b.names.as_slice() {
        [one] => format!("Delete branch {one}"),
        many => format!("Delete {} branches", many.len()),
    };
    let plan = Plan::Refs(b.names.iter().map(|n| format!("refs/heads/{n}")).collect());
    let command = if b.on_remotes.is_empty() {
        "git branch -d"
    } else {
        "git push --delete, git branch -d"
    };
    run_write(app, t, w(title, command, plan), move |r, live| {
        if b.on_remotes.is_empty() {
            r.branch_delete(&b.names, b.force, live)
        } else {
            r.branch_delete_both(&b.names, &b.on_remotes, b.force, live)
        }
    })
    .await
}

#[derive(Deserialize)]
pub struct UpstreamIn {
    branch: String,
    upstream: Option<String>,
}

pub async fn branch_upstream(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<UpstreamIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = match &b.upstream {
        Some(u) => format!("Track {u} from {}", b.branch),
        None => format!("Stop tracking for {}", b.branch),
    };
    run_write(
        app,
        t,
        w(title, "git branch --set-upstream-to", Plan::Config(None)),
        move |r, live| r.branch_upstream(&b.branch, b.upstream.as_deref(), live),
    )
    .await
}

#[derive(Deserialize)]
pub struct FfIn {
    /// One branch, to `to` or its upstream.
    #[serde(default)]
    branch: String,
    #[serde(default)]
    to: Option<String>,
    /// Several, each to its upstream.
    #[serde(default)]
    branches: Vec<String>,
}

pub async fn branch_ff(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<FfIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    if !b.branches.is_empty() {
        let title = format!(
            "Fast-forward {}",
            plural(b.branches.len(), "branch", "branches")
        );
        return run_write(
            app,
            t,
            w(title, "git merge --ff-only", Plan::Repo),
            move |r, live| r.fast_forward_all(&b.branches, live),
        )
        .await;
    }
    let branch = b.branch.clone();
    let current = match peek(&t, move |r| {
        Ok(r.head()?.branch.as_deref() == Some(branch.as_str()))
    })
    .await
    {
        Ok(c) => c,
        Err(r) => return r,
    };
    let plan = if current {
        Plan::Head {
            soft: false,
            snapshot: false,
        }
    } else {
        Plan::Refs(vec![format!("refs/heads/{}", b.branch)])
    };
    let title = format!("Fast-forward {}", b.branch);
    run_write(
        app,
        t,
        w(title, "git merge --ff-only", plan),
        move |r, live| r.branch_fast_forward(&b.branch, b.to.as_deref(), live),
    )
    .await
}

// Tags -----------------------------------------------------------------

#[derive(Deserialize)]
pub struct TagIn {
    name: String,
    #[serde(default = "head")]
    at: String,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    sign: bool,
    /// Push it to this remote straight away.
    #[serde(default)]
    push: Option<String>,
}

pub async fn tag_create(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<TagIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let name = b.name.trim().to_string();
    let title = format!("Create tag {name}");
    let plan = Plan::Refs(vec![format!("refs/tags/{name}")]);
    run_write(app, t, w(title, "git tag", plan), move |r, live| {
        let at = if b.at.trim().is_empty() {
            "HEAD"
        } else {
            b.at.trim()
        };
        let mut out = r.tag_create(&name, at, b.message.as_deref(), b.sign, live)?;
        if let Some(remote) = b.push.filter(|p| !p.is_empty()) {
            let pushed = r.push_tags(&remote, std::slice::from_ref(&name), live)?;
            out.output.push_str(&pushed.output);
        }
        Ok(out)
    })
    .await
}

#[derive(Deserialize)]
pub struct TagsIn {
    names: Vec<String>,
    /// Delete them on this remote too.
    #[serde(default)]
    remote: Option<String>,
}

pub async fn tag_delete(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<TagsIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = match b.names.as_slice() {
        [one] => format!("Delete tag {one}"),
        many => format!("Delete {} tags", many.len()),
    };
    let plan = Plan::Refs(b.names.iter().map(|n| format!("refs/tags/{n}")).collect());
    run_write(app, t, w(title, "git tag -d", plan), move |r, live| {
        // The remote first: when it can't be reached, they stay here too.
        let there = match b.remote.filter(|p| !p.is_empty()) {
            Some(remote) => r.delete_remote_tags(&remote, &b.names, live)?.output,
            None => String::new(),
        };
        let mut out = r.tag_delete(&b.names, live)?;
        out.output.insert_str(0, &there);
        Ok(out)
    })
    .await
}

#[derive(Deserialize)]
pub struct BranchesPushIn {
    branches: Vec<BranchPush>,
}

pub async fn push_branches(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<BranchesPushIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Push {}", plural(b.branches.len(), "branch", "branches"));
    let new: Vec<&str> = b
        .branches
        .iter()
        .filter(|p| p.track)
        .map(|p| p.branch.as_str())
        .collect();
    let plan = if new.is_empty() {
        Plan::None
    } else {
        Plan::Config(Some(format!("Track where {} went", new.join(", "))))
    };
    run_write(app, t, w(title, "git push", plan), move |r, live| {
        r.push_branches(&b.branches, live)
    })
    .await
}

#[derive(Deserialize)]
pub struct TagPushIn {
    remote: String,
    names: Vec<String>,
}

pub async fn tag_push(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<TagPushIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!(
        "Push {} to {}",
        plural(b.names.len(), "tag", "tags"),
        b.remote
    );
    run_write(
        app,
        t,
        w(title, "git push --tags", Plan::None),
        move |r, live| r.push_tags(&b.remote, &b.names, live),
    )
    .await
}

// Merge, rebase, cherry-pick, revert, reset ------------------------------

fn moves_head() -> Plan {
    Plan::Head {
        soft: false,
        snapshot: false,
    }
}

/// Files change and the branch stays.
fn work() -> Plan {
    Plan::Work { untracked: false }
}

fn picks(no_commit: bool) -> Plan {
    if no_commit { work() } else { moves_head() }
}

#[derive(Deserialize)]
pub struct MergeIn {
    rev: String,
    #[serde(default)]
    ff: Option<String>,
    #[serde(default)]
    squash: bool,
    #[serde(default)]
    no_commit: bool,
    #[serde(default)]
    message: Option<String>,
}

pub async fn merge(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<MergeIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let ff = match b.ff.as_deref() {
        Some("no") => FastForward::Never,
        Some("only") => FastForward::Only,
        _ => FastForward::Auto,
    };
    let title = format!("Merge {}", b.rev);
    run_write(
        app,
        t,
        w(
            title,
            "git merge",
            if b.squash { work() } else { moves_head() },
        ),
        move |r, live| {
            r.merge(
                &b.rev,
                ff,
                b.squash,
                b.no_commit,
                b.message.as_deref(),
                live,
            )
        },
    )
    .await
}

#[derive(Deserialize)]
pub struct StepIn {
    sha: String,
    action: String,
    #[serde(default)]
    message: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RebaseIn {
    onto: Option<String>,
    root: bool,
    steps: Option<Vec<StepIn>>,
    autostash: bool,
    update_refs: bool,
    autosquash: bool,
}

pub async fn rebase(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RebaseIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let steps = match b.steps {
        None => None,
        Some(list) => {
            let mut out = Vec::new();
            for s in list {
                let Some(action) = StepAction::parse(&s.action) else {
                    return err(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        &format!("{} isn't a rebase action.", s.action),
                    );
                };
                out.push(Step {
                    sha: s.sha,
                    action,
                    message: s.message,
                });
            }
            Some(out)
        }
    };
    let title = match (&b.onto, steps.is_some()) {
        (Some(o), true) => format!("Rebase interactively onto {o}"),
        (Some(o), false) => format!("Rebase onto {o}"),
        (None, _) => "Rebase from the first commit".to_string(),
    };
    let opts = RebaseOpts {
        onto: b.onto,
        root: b.root,
        steps,
        autostash: b.autostash,
        update_refs: b.update_refs,
        autosquash: b.autosquash,
    };
    run_write(
        app,
        t,
        w(title, "git rebase", Plan::Rebase),
        move |r, live| r.rebase(&opts, live),
    )
    .await
}

#[derive(Deserialize)]
pub struct PickIn {
    shas: Vec<String>,
    #[serde(default)]
    x: bool,
    #[serde(default)]
    mainline: Option<u32>,
    #[serde(default)]
    no_commit: bool,
}

pub async fn cherry_pick(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PickIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Cherry-pick {}", plural(b.shas.len(), "commit", "commits"));
    run_write(
        app,
        t,
        w(title, "git cherry-pick", picks(b.no_commit)),
        move |r, live| r.cherry_pick(&b.shas, b.x, b.mainline, b.no_commit, live),
    )
    .await
}

pub async fn revert(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PickIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Revert {}", plural(b.shas.len(), "commit", "commits"));
    run_write(
        app,
        t,
        w(title, "git revert", picks(b.no_commit)),
        move |r, live| r.revert(&b.shas, b.mainline, b.no_commit, live),
    )
    .await
}

#[derive(Deserialize)]
pub struct ResetIn {
    to: String,
    #[serde(default)]
    mode: Option<String>,
}

pub async fn reset(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<ResetIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let mode = match b.mode.as_deref() {
        Some("soft") => ResetMode::Soft,
        Some("hard") => ResetMode::Hard,
        _ => ResetMode::Mixed,
    };
    let plan = match mode {
        ResetMode::Mixed => Plan::Unstage,
        _ => Plan::Head {
            soft: mode == ResetMode::Soft,
            snapshot: mode == ResetMode::Hard,
        },
    };
    let title = format!("Reset to {}", b.to);
    run_write(app, t, w(title, "git reset", plan), move |r, live| {
        r.reset(&b.to, mode, live)
    })
    .await
}

#[derive(Deserialize)]
pub struct ResetFileIn {
    path: String,
    rev: String,
}

pub async fn reset_file(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<ResetFileIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Reset {} to {}", b.path, b.rev);
    let plan = Plan::Files(vec![b.path.clone()]);
    run_write(
        app,
        t,
        w(title, "git restore --source", plan),
        move |r, live| r.reset_file(&b.path, &b.rev, live),
    )
    .await
}

// Stashes ---------------------------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct StashIn {
    message: Option<String>,
    paths: Option<Vec<String>>,
    untracked: bool,
    keep_index: bool,
}

pub async fn stash_push(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<StashIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let paths = b.paths.unwrap_or_default();
    let title = if paths.is_empty() {
        "Stash changes".to_string()
    } else {
        format!("Stash {}", plural(paths.len(), "file", "files"))
    };
    let opts = StashOpts {
        message: b.message,
        paths,
        untracked: b.untracked,
        keep_index: b.keep_index,
    };
    let plan = Plan::Work {
        untracked: opts.untracked,
    };
    run_write(app, t, w(title, "git stash push", plan), move |r, live| {
        r.stash_push(&opts, live)
    })
    .await
}

#[derive(Deserialize)]
pub struct StashApplyIn {
    index: u32,
    #[serde(default)]
    pop: bool,
    #[serde(default)]
    reinstate_index: bool,
}

pub async fn stash_apply(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<StashApplyIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let verb = if b.pop { "Pop" } else { "Apply" };
    let title = format!("{verb} stash {}", b.index);
    run_write(
        app,
        t,
        w(title, "git stash apply", work()),
        move |r, live| r.stash_apply(b.index, b.pop, b.reinstate_index, live),
    )
    .await
}

#[derive(Deserialize)]
pub struct StashDropIn {
    indexes: Vec<u32>,
    /// The commits these were when they were picked: a stash made since
    /// moves every index.
    #[serde(default)]
    shas: Vec<String>,
}

pub async fn stash_drop(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<StashDropIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Drop {}", plural(b.indexes.len(), "stash", "stashes"));
    run_write(
        app,
        t,
        w(title, "git stash drop", Plan::StashList),
        move |r, live| {
            if !b.shas.is_empty() {
                let now = r.stash_list()?;
                let same = b.indexes.len() == b.shas.len()
                    && b.indexes
                        .iter()
                        .zip(&b.shas)
                        .all(|(i, sha)| now.iter().any(|s| s.index == *i && s.sha == *sha));
                if !same {
                    return Err(braid_git::Error::Invalid(
                        "The stashes have changed since, so nothing was dropped. Look again."
                            .into(),
                    ));
                }
            }
            r.stash_drop(&b.indexes, live)
        },
    )
    .await
}

// The operation in progress and conflicts ---------------------------------

#[derive(Deserialize)]
pub struct OpIn {
    action: String,
    #[serde(default)]
    message: Option<String>,
}

pub async fn op(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<OpIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let action = match b.action.as_str() {
        "continue" => OpAction::Continue,
        "skip" => OpAction::Skip,
        "abort" => OpAction::Abort,
        _ => return err(StatusCode::UNPROCESSABLE_ENTITY, "Continue, skip or abort."),
    };
    let title = match action {
        OpAction::Continue => "Continue",
        OpAction::Skip => "Skip this commit",
        OpAction::Abort => "Abort",
    };
    run_write(
        app,
        t,
        w(title, format!("git … --{}", b.action), Plan::None),
        move |r, live| r.op_control(action, b.message.as_deref(), live),
    )
    .await
}

#[derive(Deserialize)]
pub struct ResolveIn {
    path: String,
    #[serde(default)]
    take: Option<String>,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    delete: bool,
}

pub async fn resolve(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<ResolveIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    if !super::reads::safe_rel(&b.path) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "That path isn't inside the repo.",
        );
    }
    let take = match b.take.as_deref() {
        Some("ours") => Some(Take::Ours),
        Some("theirs") => Some(Take::Theirs),
        Some(_) => return err(StatusCode::UNPROCESSABLE_ENTITY, "Take ours or theirs."),
        None => None,
    };
    let title = format!("Resolve {}", b.path);
    run_write(app, t, w(title, "git add", Plan::None), move |r, live| {
        r.resolve_conflict(&b.path, take, b.content.as_deref(), b.delete, live)
    })
    .await
}

// Remotes and the network ----------------------------------------------

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct RemoteIn {
    name: String,
    url: Option<String>,
    new_name: Option<String>,
    push_url: Option<String>,
}

pub async fn remote_add(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RemoteIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let Some(url) = b.url.filter(|u| !u.trim().is_empty()) else {
        return err(StatusCode::UNPROCESSABLE_ENTITY, "Give the remote's URL.");
    };
    let title = format!("Add remote {}", b.name);
    run_write(
        app,
        t,
        w(title, "git remote add", Plan::None),
        move |r, live| r.remote_add(b.name.trim(), url.trim(), live),
    )
    .await
}

pub async fn remote_edit(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RemoteIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Edit remote {}", b.name);
    run_write(
        app,
        t,
        w(title, "git remote set-url", Plan::None),
        move |r, live| {
            r.remote_edit(
                &b.name,
                b.new_name.as_deref().map(str::trim),
                b.url.as_deref().map(str::trim),
                b.push_url.as_deref().map(str::trim),
                live,
            )
        },
    )
    .await
}

pub async fn remote_remove(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RemoteIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Remove remote {}", b.name);
    run_write(
        app,
        t,
        w(title, "git remote remove", Plan::None),
        move |r, live| r.remote_remove(&b.name, live),
    )
    .await
}

pub async fn remote_test(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RemoteIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let url = b.url.map(|u| u.trim().to_string());
    let title = match &url {
        Some(u) => format!("Test {u}"),
        None => format!("Test the remote {}", b.name),
    };
    let w = w(title, "git ls-remote", Plan::None);
    // It changes nothing, so a remote that doesn't answer holds nothing up.
    run_beside(app, t, w, None, move |r, live| {
        let n = match &url {
            Some(u) => r.url_test(u, live)?,
            None => r.remote_test(&b.name, live)?,
        };
        let mut says = match n {
            0 => "It answers, and has no branches yet.".to_string(),
            n => format!("It answers, and has {}.", plural(n, "branch", "branches")),
        };
        let elsewhere = match url {
            Some(_) => None,
            None => {
                let all = r.remotes()?;
                all.into_iter()
                    .find(|x| x.name == b.name && x.push_url != x.fetch_url)
            }
        };
        if let Some(remote) = elsewhere {
            r.url_test(&remote.push_url, live).map_err(|e| match e {
                braid_git::Error::Cancelled => e,
                e => braid_git::Error::Invalid(format!(
                    "Fetching works, but the push URL doesn't: {}",
                    super::words(&e)
                )),
            })?;
            says.push_str(" Its push URL answers too.");
        }
        ok_outcome(r, says)
    })
    .await
}

#[derive(Deserialize)]
pub struct RemoteBranchIn {
    remote: String,
    names: Vec<String>,
}

pub async fn remote_delete_branch(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<RemoteBranchIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!(
        "Delete {} on {}",
        plural(b.names.len(), "branch", "branches"),
        b.remote
    );
    run_write(
        app,
        t,
        w(title, "git push --delete", Plan::None),
        move |r, live| r.delete_remote_branches(&b.remote, &b.names, live),
    )
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct FetchIn {
    remote: Option<String>,
    prune: bool,
    tags: bool,
}

pub async fn fetch(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<FetchIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let remote = b.remote.filter(|r| !r.is_empty());
    let title = match &remote {
        Some(r) => format!("Fetch {r}"),
        None => "Fetch all remotes".to_string(),
    };
    run_write(app, t, w(title, "git fetch", Plan::None), move |r, live| {
        r.fetch(remote.as_deref(), b.prune, b.tags, live)
    })
    .await
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct PullIn {
    remote: Option<String>,
    branch: Option<String>,
    rebase: bool,
    autostash: bool,
}

pub async fn pull(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PullIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = if b.rebase { "Pull with rebase" } else { "Pull" };
    run_write(
        app,
        t,
        w(title, "git pull", Plan::Rebase),
        move |r, live| {
            r.pull(
                b.remote.as_deref().filter(|r| !r.trim().is_empty()),
                b.branch.as_deref().filter(|r| !r.trim().is_empty()),
                b.rebase,
                b.autostash,
                live,
            )
        },
    )
    .await
}

#[derive(Deserialize)]
pub struct PushIn {
    remote: String,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    force: Option<String>,
    #[serde(default)]
    tags: bool,
    #[serde(default)]
    set_upstream: bool,
}

pub async fn push(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<PushIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let force = match b.force.as_deref() {
        Some("lease") => Force::Lease,
        Some("force") => Force::Force,
        _ => Force::No,
    };
    // One tag goes as `branch: refs/tags/<name>`.
    if let Some(tag) = b
        .branch
        .as_deref()
        .and_then(|br| br.strip_prefix("refs/tags/"))
    {
        let tag = tag.to_string();
        let title = format!("Push tag {tag} to {}", b.remote);
        return run_write(app, t, w(title, "git push", Plan::None), move |r, live| {
            r.push_tags(&b.remote, std::slice::from_ref(&tag), live)
        })
        .await;
    }
    let title = match &b.branch {
        Some(br) => format!("Push {br} to {}", b.remote),
        None => format!("Push tags to {}", b.remote),
    };
    let opts = PushOpts {
        remote: b.remote,
        branch: b.branch,
        to: b.to.filter(|t| !t.is_empty()),
        force,
        tags: b.tags,
        set_upstream: b.set_upstream,
    };
    // The push itself can't be undone, but what the branch tracks can.
    let plan = match (&opts.branch, opts.set_upstream) {
        (Some(br), true) => Plan::Config(Some(format!(
            "Track {}/{} from {br}",
            opts.remote,
            opts.to.as_deref().unwrap_or(br)
        ))),
        _ => Plan::None,
    };
    run_write(app, t, w(title, "git push", plan), move |r, live| {
        r.push(&opts, live)
    })
    .await
}

// Bisect, ignore, patches -------------------------------------------------

#[derive(Deserialize)]
pub struct BisectIn {
    action: String,
    #[serde(default)]
    rev: Option<String>,
}

pub async fn bisect(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<BisectIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let title = format!("Bisect: {}", b.action);
    run_write(
        app,
        t,
        w(title, "git bisect", Plan::None),
        move |r, live| r.bisect(&b.action, b.rev.as_deref(), live),
    )
    .await
}

#[derive(Deserialize)]
pub struct IgnoreIn {
    pattern: String,
    #[serde(default, rename = "where")]
    place: Option<String>,
}

pub async fn ignore(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<IgnoreIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let local = b.place.as_deref() == Some("exclude");
    let title = format!("Ignore {}", b.pattern.trim());
    let plan = if local {
        Plan::None
    } else {
        Plan::Files(vec![".gitignore".into()])
    };
    run_write(
        app,
        t,
        w(title, "edit .gitignore", plan),
        move |r, _live: Live<'_>| {
            r.ignore(&b.pattern, local)?;
            ok_outcome(r, String::new())
        },
    )
    .await
}

#[derive(Deserialize)]
pub struct SubmoduleIn {
    action: String,
    #[serde(default)]
    paths: Vec<String>,
}

pub async fn submodule(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<SubmoduleIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let what = if b.paths.is_empty() {
        "submodules".to_string()
    } else {
        plural(b.paths.len(), "submodule", "submodules")
    };
    let title = match b.action.as_str() {
        "update" => format!("Update {what}"),
        "init" => format!("Initialise {what}"),
        "sync" => format!("Sync the URLs of {what}"),
        other => format!("Submodules: {other}"),
    };
    run_write(
        app,
        t,
        w(title, "git submodule", Plan::None),
        move |r, live| r.submodule(&b.action, &b.paths, live),
    )
    .await
}

// Undo ----------------------------------------------------------------

#[derive(Deserialize)]
pub struct UndoIn {
    id: String,
}

pub async fn undo(
    State(app): State<Arc<AppState>>,
    ids: Ids,
    Query(at): Query<At>,
    Json(b): Json<UndoIn>,
) -> Response {
    let t = resolve!(app, ids, at);
    let Some(entry) = app.repos.undo.get(&t.at, &b.id) else {
        return err(
            StatusCode::NOT_FOUND,
            "Braid no longer has what it needs to undo that.",
        );
    };
    let title = format!("Undo: {}", entry.title);
    let action = entry.action.clone();
    let at_path = t.at.clone();
    let app2 = app.clone();
    let res = run_write(
        app.clone(),
        t,
        w(title, "undo", Plan::None),
        move |r, live| {
            super::undo::undo(r, &action, live).map_err(braid_git::Error::Invalid)?;
            ok_outcome(r, String::new())
        },
    )
    .await;
    if res.status().is_success() {
        app2.repos.undo.remove(&at_path, &entry.id);
    }
    res
}

// Workspace level ---------------------------------------------------------

#[derive(Deserialize)]
pub struct CloneIn {
    /// With `via`, `owner/name` on that CLI's forge.
    url: String,
    #[serde(default)]
    via: Option<super::forge::Cli>,
    #[serde(default)]
    host: Option<String>,
    into: String,
    #[serde(default)]
    name: Option<String>,
    /// The workspace whose activity panel shows the clone.
    #[serde(default)]
    ws: Option<String>,
}

pub async fn clone(State(app): State<Arc<AppState>>, Json(b): Json<CloneIn>) -> Response {
    let into = match crate::folders::typed_path(&b.into) {
        Ok(p) => p.canonicalize().unwrap_or(p),
        Err(e) => return err(StatusCode::UNPROCESSABLE_ENTITY, &e),
    };
    let ws = b.ws.unwrap_or_default();
    let act = app.repos.activities.start(
        &app.repos.events,
        &ws,
        "",
        &format!("Clone {}", b.url.trim()),
    );
    let worker = act.clone();
    let url = b.url.trim().to_string();
    let name = b.name.filter(|n| !n.trim().is_empty());
    let done = tokio::task::spawn_blocking(move || {
        let line = |l: &str| worker.line(l);
        let live = Live {
            line: Some(&line),
            cancel: Some(&worker.cancel),
        };
        let (name, host) = (name.as_deref(), b.host.as_deref());
        worker.watch(|| match b.via {
            Some(cli) => super::forge::clone(cli, host, &url, &into, name, live),
            None => braid_git::remote::clone(&url, &into, name, live),
        })
    })
    .await;
    let id = act.id();
    match done {
        Ok(Ok(path)) => {
            act.finish("ok", None);
            // Listed before, and cloned back to where it was, counts too.
            let added =
                add_to_workspace(&app, &ws, &path).await || in_workspace(&app, &ws, &path).await;
            Json(json!({
                "ok": true,
                "activity": id,
                "path": path.display().to_string(),
                "added": added,
            }))
            .into_response()
        }
        Ok(Err(e)) => {
            let cancelled = matches!(e, braid_git::Error::Cancelled);
            act.finish(
                if cancelled { "cancelled" } else { "failed" },
                Some(&e.to_string()),
            );
            git_err(e, Some(id))
        }
        Err(_) => {
            act.finish("failed", None);
            err(StatusCode::INTERNAL_SERVER_ERROR, "Braid's worker stopped.")
        }
    }
}

/// Lists a fresh clone in the workspace's `braid.toml` when it sits inside
/// the workspace folder, and rereads the workspace so the map shows it.
pub(super) async fn add_to_workspace(app: &AppState, ws: &str, path: &std::path::Path) -> bool {
    let Some(h) = app.find(ws).await else {
        return false;
    };
    let manifest = h.lock().ws.manifest_path().to_path_buf();
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let added = braid_ws::add_repo(&manifest, &path).unwrap_or(false);
        if added {
            h.update(|w| w.refresh_all());
        }
        added
    })
    .await
    .unwrap_or(false)
}

/// Whether the workspace, read again, has the repo at `path`.
async fn in_workspace(app: &AppState, ws: &str, path: &std::path::Path) -> bool {
    let Some(h) = app.find(ws).await else {
        return false;
    };
    let path = path.to_path_buf();
    let look = move || {
        h.update(|w| w.refresh_all());
        let path = super::canonical(&path);
        let repos = h.lock().ws.repos();
        repos.iter().any(|r| super::canonical(&r.root) == path)
    };
    tokio::task::spawn_blocking(look).await.unwrap_or(false)
}

pub async fn activity_cancel(
    State(app): State<Arc<AppState>>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    if app.repos.activities.cancel(&id) {
        Json(json!({ "ok": true })).into_response()
    } else {
        err(StatusCode::NOT_FOUND, "Nothing by that ID is running.")
    }
}
