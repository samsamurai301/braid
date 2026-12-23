//! Submodules against real git: what a push would leave others without,
//! update and sync, and one opened as a repo of its own.

#![allow(clippy::unwrap_used)]

mod common;

use std::path::PathBuf;

use axum::http::StatusCode;
use common::{Daemon, git, pin, with_programs};
use serde_json::{Value, json};

const LOCAL: &str = "protocol.file.allow=always";

/// A bare repo with one commit, to be a submodule, and its URL.
fn library(d: &Daemon, name: &str) -> PathBuf {
    let bare = d.home.parent().unwrap().join(format!("{name}.git"));
    let from = bare.with_extension("src");
    std::fs::create_dir_all(&from).unwrap();
    git(&from, &["init", "-q", "-b", "main"]);
    pin(&from);
    git(&from, &["commit", "-q", "--allow-empty", "-m", "library"]);
    let (src, to) = (from.to_str().unwrap(), bare.to_str().unwrap());
    git(&from, &["clone", "-q", "--bare", src, to]);
    bare
}

fn add(d: &Daemon, lib: &str, path: &str) -> PathBuf {
    d.git(&["-c", LOCAL, "submodule", "add", "-q", lib, path]);
    let sub = d.web.join(path);
    pin(&sub);
    d.git(&["commit", "-qam", "add a submodule"]);
    sub
}

async fn unpushed(d: &Daemon, remote: &str, branches: &str) -> Value {
    let q = format!("push/submodules?remote={remote}&branches={branches}");
    d.get(&q).await["submodules"].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_push_says_which_submodule_commits_others_would_miss() {
    let d = Daemon::start().await;
    d.origin();
    assert_eq!(unpushed(&d, "origin", "main").await, json!([]));
    let lib = library(&d, "core");
    let sub = add(&d, lib.to_str().unwrap(), "libs/the core");
    let none = json!([]);
    assert_eq!(unpushed(&d, "origin", "main").await, none, "it's there");

    git(&sub, &["commit", "-q", "--allow-empty", "-m", "two"]);
    git(&sub, &["commit", "-q", "--allow-empty", "-m", "three"]);
    assert_eq!(unpushed(&d, "origin", "main").await, none, "not recorded");
    d.git(&["checkout", "-qb", "feat"]);
    d.git(&["commit", "-qam", "use three"]);
    // One nobody points at when the push is done still has to be there: a
    // checkout of the commit between needs it.
    d.git(&[
        "update-index",
        "--cacheinfo",
        "160000,0123456789012345678901234567890123456789,libs/the core",
    ]);
    d.git(&["commit", "-qm", "a commit this clone doesn't have"]);
    assert_eq!(unpushed(&d, "origin", "main").await, none, "another branch");
    let two = json!([{ "path": "libs/the core", "commits": 2 }]);
    assert_eq!(unpushed(&d, "origin", "feat").await, two);
    assert_eq!(unpushed(&d, "origin", "main,feat").await, two);

    // Once this branch is there, it's nothing this push is about.
    d.git(&["push", "-q", "origin", "feat"]);
    assert_eq!(unpushed(&d, "origin", "feat").await, none);
    d.git(&["update-ref", "-d", "refs/remotes/origin/feat"]);
    git(&sub, &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(unpushed(&d, "origin", "feat").await, none);

    // Without its checkout there's nothing to tell it by.
    d.git(&["submodule", "deinit", "-q", "-f", "libs/the core"]);
    assert_eq!(unpushed(&d, "origin", "feat").await, none);
    let q = d.url("push/submodules?remote=nope&branches=main");
    let (status, _) = d.call("GET", &q, None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submodule_is_updated_and_takes_its_new_url() {
    let test = "a_submodule_is_updated_and_takes_its_new_url";
    if !with_programs(test, &[]) {
        return;
    }
    // Braid's own git has to clone from a folder here.
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    std::fs::write(
        home.join(".gitconfig"),
        "[protocol \"file\"]\n\tallow = always\n",
    )
    .unwrap();
    let d = Daemon::start().await;
    let lib = library(&d, "core");
    let sub = add(&d, lib.to_str().unwrap(), "libs/core");
    let first = git(&sub, &["rev-parse", "HEAD"]);
    let state = async || d.get("refs").await["submodules"][0]["state"].clone();
    assert_eq!(state().await, "ok");

    git(&sub, &["commit", "-q", "--allow-empty", "-m", "two"]);
    assert_eq!(state().await, "modified");
    let paths = json!(["libs/core"]);
    let update = json!({ "action": "update", "paths": paths });
    d.ok("submodule", update.clone()).await;
    assert_eq!(git(&sub, &["rev-parse", "HEAD"]), first);
    d.git(&["submodule", "deinit", "-q", "-f", "libs/core"]);
    assert_eq!(state().await, "uninitialized");
    d.ok("submodule", json!({ "action": "init", "paths": paths }))
        .await;
    d.ok("submodule", update).await;
    assert_eq!(state().await, "ok");

    let moved = library(&d, "moved");
    let url = moved.to_str().unwrap();
    d.git(&[
        "config",
        "-f",
        ".gitmodules",
        "submodule.libs/core.url",
        url,
    ]);
    d.ok("submodule", json!({ "action": "sync", "paths": [] }))
        .await;
    assert_eq!(d.git(&["config", "submodule.libs/core.url"]), url);
    assert_eq!(git(&sub, &["remote", "get-url", "origin"]), url);
    let odd = json!({ "action": "explode", "paths": [] });
    let (status, _) = d.post("submodule", odd).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_submodule_opens_as_a_repo_of_its_own() {
    let d = Daemon::start_with(|root| {
        for name in ["a", "tools/z"] {
            let repo = root.join(name);
            std::fs::create_dir_all(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
        }
    })
    .await;
    let lib = library(&d, "core");
    add(&d, lib.to_str().unwrap(), "libs/core");
    let ask = json!({ "path": "libs/core" });

    let (status, v) = d.post("submodule/open", ask.clone()).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["added"], true);
    let id = v["repo"].as_str().unwrap().to_string();
    let url = format!("/v1/repos/{}/{id}/log", d.ws);
    let (_, log) = d.call("GET", &url, None).await;
    assert_eq!(log["commits"][0]["subject"], "library");
    let (_, list) = d.call("GET", "/v1/workspaces", None).await;
    let repos = list[0]["repos"].as_array().unwrap();
    let core = repos.iter().find(|r| r["id"] == id.as_str()).unwrap();
    assert_eq!(core["name"], "core");
    // Asked again it's the same one.
    let (_, v) = d.post("submodule/open", ask.clone()).await;
    assert_eq!((&v["repo"], &v["added"]), (&json!(id), &json!(false)));

    for path in ["src", "../a", "nope"] {
        let (status, v) = d.post("submodule/open", json!({ "path": path })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}: {v}");
    }
    d.git(&["submodule", "deinit", "-q", "-f", "libs/core"]);
    let (status, v) = d.post("submodule/open", ask).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let why = "libs/core isn't checked out yet. Update it first.";
    assert_eq!(v["error"], why);
}
