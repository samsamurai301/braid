//! Fetching every repo of a workspace, at once and in the background,
//! against real git.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::http::StatusCode;
use braidd::repo::fetch::background_round;
use common::{Daemon, git, pin, said, with_programs};
use serde_json::{Value, json};

/// A repo in the workspace with a remote outside it that is one commit
/// ahead of what the repo last saw.
fn behind(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    pin(&repo);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    let remote = root.parent().unwrap().join(format!("{name}.git"));
    let (from, to) = (repo.to_str().unwrap(), remote.to_str().unwrap());
    git(root, &["clone", "-q", "--bare", from, to]);
    git(&repo, &["remote", "add", "origin", to]);
    git(&repo, &["fetch", "-q"]);
    let work = root.parent().unwrap().join(format!("{name}-work"));
    git(root, &["clone", "-q", to, work.to_str().unwrap()]);
    pin(&work);
    git(&work, &["commit", "-q", "--allow-empty", "-m", "theirs"]);
    git(&work, &["push", "-q", "origin", "main"]);
    repo
}

fn tip(repo: &Path, rev: &str) -> String {
    git(repo, &["rev-parse", rev])
}

fn remote(repo: &Path) -> PathBuf {
    PathBuf::from(git(repo, &["config", "remote.origin.url"]))
}

fn up_to_date(repo: &Path) -> bool {
    tip(repo, "origin/main") == tip(&remote(repo), "main")
}

async fn every(d: &Daemon, minutes: Value) -> Value {
    let body = json!({ "fetch_every": minutes });
    let (status, v) = d.call("POST", "/v1/settings/git", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    v["fetch_every"].clone()
}

async fn activities(d: &Daemon) -> Vec<Value> {
    let path = format!("/v1/activity?ws={}", d.ws);
    let (_, acts) = d.call("GET", &path, None).await;
    acts.as_array().unwrap().clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_repo_is_fetched_at_once() {
    let d = Daemon::start_with(|root| {
        behind(root, "api");
        let docs = behind(root, "docs");
        git(&docs, &["remote", "set-url", "origin", "/nowhere/docs.git"]);
    })
    .await;
    let api = d.root.join("api");
    git(&remote(&api), &["branch", "-m", "main", "trunk"]);

    let body = json!({ "ws": d.ws, "prune": true });
    let (status, v) = d
        .call_as("fetch-all", "POST", "/v1/fetch", Some(body))
        .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["ok"], false);
    assert_eq!(v["fetched"], json!(["api"]));
    assert_eq!(v["without_remotes"], json!(["web"]));
    assert_eq!(v["failed"][0]["repo"], "docs");
    let why = v["failed"][0]["error"].as_str().unwrap();
    assert!(why.contains("/nowhere/docs.git"), "{why}");

    assert_eq!(tip(&api, "origin/trunk"), tip(&remote(&api), "trunk"));
    let refs = git(&api, &["branch", "-r", "--format=%(refname:short)"]);
    assert!(!refs.contains("origin/main"), "pruned: {refs}");
    let act = d.activity("fetch-all").await.unwrap();
    assert_eq!(act["state"], "failed", "one of them did");
    let out = act["output"].as_str().unwrap();
    assert!(out.contains("api: ") && out.contains("docs: "), "{out}");
    assert!(out.contains("3 of 3 repos (100%)"), "{out}");

    let body = json!({ "ws": "none" });
    let (status, _) = d.call("POST", "/v1/fetch", Some(body)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test(flavor = "multi_thread")]
async fn fetching_every_repo_can_be_cancelled() {
    let d = Daemon::start_with(|root| {
        let api = behind(root, "api");
        let slow = "sleep 30; git-upload-pack";
        git(&api, &["config", "remote.origin.uploadpack", slow]);
    })
    .await;
    let body = json!({ "ws": d.ws });
    let (answer, ()) = tokio::join!(
        d.call_as("fetch-all", "POST", "/v1/fetch", Some(body)),
        async {
            d.wait_for("fetch-all", "running").await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            d.call("POST", "/v1/activity/fetch-all/cancel", None).await;
        }
    );
    assert_eq!(answer.0, StatusCode::CONFLICT, "{}", answer.1);
    assert_eq!(answer.1["cancelled"], true);
    d.wait_for("fetch-all", "cancelled").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_fetched_in_the_background_unless_asked() {
    let d = Daemon::start_with(|root| {
        behind(root, "api");
        behind(root, "docs");
    })
    .await;
    let (api, docs) = (d.root.join("api"), d.root.join("docs"));
    let (_, v) = d.call("GET", "/v1/settings/git", None).await;
    assert_eq!(v["fetch_every"], Value::Null, "off by default");
    assert_eq!(background_round(&d.app).await, 0);
    assert!(!up_to_date(&api));
    assert!(activities(&d).await.is_empty());

    let file = d.home.join("settings.toml");
    std::fs::write(&file, "# mine\nusage = false\n").unwrap();
    assert_eq!(every(&d, json!(15)).await, 15);
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text, "# mine\nusage = false\nfetch_every_minutes = 15\n");
    for _ in 0..400 {
        if up_to_date(&api) && up_to_date(&docs) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(up_to_date(&api) && up_to_date(&docs), "on means now");
    assert!(
        !api.join(".git/FETCH_HEAD").exists() || {
            let seen = std::fs::read_to_string(api.join(".git/FETCH_HEAD")).unwrap();
            !seen.contains(&tip(&api, "origin/main"))
        },
        "FETCH_HEAD stays what the person's own fetch left"
    );
    assert_eq!(background_round(&d.app).await, 0, "not their turn yet");
    let acts = activities(&d).await;
    assert_eq!(acts.len(), 2, "web has no remote: {acts:?}");
    assert!(acts.iter().all(|a| a["title"] == "Fetch in the background"));

    assert_eq!(every(&d, Value::Null).await, Value::Null);
    let work = d.root.parent().unwrap().join("api-work");
    git(&work, &["commit", "-q", "--allow-empty", "-m", "more"]);
    git(&work, &["push", "-q"]);
    assert_eq!(background_round(&d.app).await, 0);
    assert!(!up_to_date(&api), "off means off");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_settings_file_braid_cannot_read_is_left_alone() {
    let d = Daemon::start_with(|root| {
        behind(root, "api");
    })
    .await;
    let file = d.home.join("settings.toml");
    std::fs::write(&file, "[git\n").unwrap();
    let body = json!({ "fetch_every": 5 });
    let (status, v) = d.call("POST", "/v1/settings/git", Some(body)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let why = v["error"].as_str().unwrap();
    assert!(why.contains("settings.toml is not valid"), "{why}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "[git\n");
    assert_eq!(background_round(&d.app).await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_background_makes_way_for_the_persons_own_fetch() {
    let d = Daemon::start_with(|root| {
        behind(root, "api");
    })
    .await;
    let api = d.root.join("api");
    let (_, list) = d.call("GET", "/v1/workspaces", None).await;
    let repos = list[0]["repos"].as_array().unwrap();
    let id = repos.iter().find(|r| r["name"] == "api").unwrap()["id"].clone();
    let id = id.as_str().unwrap();
    let hang = "touch asked; sleep 30; git-upload-pack";
    git(&api, &["config", "remote.origin.uploadpack", hang]);
    std::fs::write(d.home.join("settings.toml"), "fetch_every_minutes = 15\n").unwrap();
    let app = d.app.clone();
    let quiet = tokio::spawn(async move { background_round(&app).await });
    let running = d.wait_for(&format!("fetch-{id}"), "running").await;
    assert_eq!(running["repo"], id);
    for _ in 0..400 {
        if api.join("asked").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    git(&api, &["config", "--unset", "remote.origin.uploadpack"]);
    let url = format!("/v1/repos/{}/{id}/fetch", d.ws);
    let started = std::time::Instant::now();
    let (status, v) = d.call("POST", &url, Some(json!({ "prune": true }))).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(up_to_date(&api));
    assert_eq!(quiet.await.unwrap(), 0);
    d.wait_for(&format!("fetch-{id}"), "cancelled").await;
    assert_eq!(
        background_round(&d.app).await,
        1,
        "its turn is still to come"
    );
    let quiet = d.wait_for(&format!("fetch-{id}"), "ok").await;
    assert_eq!(quiet["output"], "Nothing new.");
    let titles = activities(&d).await;
    let n = titles
        .iter()
        .filter(|a| a["title"] == "Fetch in the background")
        .count();
    assert_eq!(n, 1, "one entry however often it runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_background_never_asks_for_a_password() {
    let test = "the_background_never_asks_for_a_password";
    if !with_programs(test, &[("ssh", "exit 255")]) {
        return;
    }
    let d = Daemon::start_with(|root| {
        let api = behind(root, "api");
        let url = "ssh://git@example.invalid/api.git";
        git(&api, &["remote", "set-url", "origin", url]);
    })
    .await;
    std::fs::write(d.home.join("settings.toml"), "fetch_every_minutes = 15\n").unwrap();
    assert_eq!(background_round(&d.app).await, 1);
    let args = said("ssh", "args");
    assert!(args.contains("BatchMode=yes"), "{args}");
    let acts = activities(&d).await;
    assert_eq!(acts[0]["state"], "failed");
    assert_eq!(background_round(&d.app).await, 0, "not tried again at once");
}
