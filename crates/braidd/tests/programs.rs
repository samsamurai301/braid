//! What the git client runs outside git (the person's agent, their editor
//! and file manager, `gh` and `glab`), with programs standing in for them:
//! the test sees what each one is given and Braid gets its answer.

#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Daemon, said, said_file, with_programs};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn a_review_reads_the_branch_it_names() {
    let claude = [("claude", "cat > \"$SAID/claude.input\"; echo 'Looks fine.'")];
    if !with_programs("a_review_reads_the_branch_it_names", &claude) {
        return;
    }
    let d = Daemon::start().await;
    d.git(&["switch", "-qc", "feat/x"]);
    d.commit("x.ts", "only on x\n", "x");
    d.git(&["switch", "-qc", "feat/y", "main"]);
    d.commit("y.ts", "only on y\n", "y");

    let (status, v) = d
        .post(
            "ai/review",
            json!({ "agent": "claude", "base": null, "branch": "feat/x" }),
        )
        .await;
    assert_eq!(
        (status, &v["review"]),
        (StatusCode::OK, &json!("Looks fine."))
    );
    let prompt = said("claude", "input");
    assert!(
        prompt.contains("only on x") && !prompt.contains("only on y"),
        "{prompt}"
    );
    assert!(prompt.contains("compared with main"), "{prompt}");
    let (_, acts) = d
        .call("GET", &format!("/v1/activity?ws={}", d.ws), None)
        .await;
    assert_eq!(acts[0]["title"], "Review feat/x with Claude Code");

    // None named: the one checked out.
    d.post(
        "ai/review",
        json!({ "agent": "claude", "base": null, "branch": null }),
    )
    .await;
    assert!(said("claude", "input").contains("only on y"));
    let (status, v) = d
        .post("ai/review", json!({ "agent": "claude", "branch": "nope" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worktree_opens_in_the_file_manager_and_a_terminal() {
    let programs = [("open", ""), ("xdg-open", ""), ("gnome-terminal", "")];
    if !with_programs(
        "a_worktree_opens_in_the_file_manager_and_a_terminal",
        &programs,
    ) {
        return;
    }
    let (files, terminal) = if cfg!(target_os = "macos") {
        ("open", "open")
    } else {
        ("xdg-open", "gnome-terminal")
    };
    let d = Daemon::start().await;
    let wt = d.root.join("web.worktrees/fix it");
    let path = wt.to_str().unwrap();
    d.git(&["worktree", "add", "-q", "-b", "fix", path]);

    d.ok(
        "open",
        json!({ "what": "files", "path": path, "line": null }),
    )
    .await;
    assert_eq!(said(files, "args").trim(), path);
    std::fs::remove_file(said_file(files, "args")).unwrap();
    d.ok(
        "open",
        json!({ "what": "terminal", "path": path, "line": null }),
    )
    .await;
    assert!(said(terminal, "args").trim().ends_with(path));
    assert_eq!(said(terminal, "dir").trim(), path);

    // Only the repo's own worktrees: no other folder on the machine, nor a
    // way out of one.
    let sideways = format!("{path}/../..");
    for other in ["/etc", d.home.to_str().unwrap(), "../web", &sideways] {
        let (status, v) = d
            .post("open", json!({ "what": "files", "path": other }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{other}: {v}");
    }
}

/// `gh` and `glab` with one repo each to clone, kept in `$SAID`.
const FORGE: &str = r#"
printf '%s\n' "$GH_HOST" > "$SAID/gh.host"
case "$1 $2" in
  "api user/repos?sort=pushed&per_page=100&page=1")
    [ -f "$SAID/signed.out" ] && { echo "To get started with GitHub CLI, please run:  gh auth login" >&2; exit 4; }
    printf '[{"full_name":"ada/shop","description":null,"private":true,"fork":true}'
    i=1; while [ $i -lt 100 ]; do printf ',{"full_name":"acme/r%s","description":"One of many","archived":true}' $i; i=$((i + 1)); done
    echo ']' ;;
  "api user/repos?sort=pushed&per_page=100&page=2") echo '[{"full_name":"ada/last"}]' ;;
  "api projects?"*) echo '[{"path_with_namespace":"acme/web/shop","description":"","visibility":"private","forked_from_project":{"id":1}}]' ;;
  "repo clone")
    [ -f "$SAID/be.slow" ] && { mkdir "$4"; echo part > "$4/part"; touch "$SAID/has.begun"; sleep 30; }
    git clone -q "$SAID/shop.git" "$4" && git -C "$4" remote add upstream elsewhere ;;
  *) exit 1 ;;
esac
"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_repo_is_picked_from_the_forge_and_cloned() {
    let test = "a_repo_is_picked_from_the_forge_and_cloned";
    if !with_programs(test, &[("gh", FORGE), ("glab", FORGE)]) {
        return;
    }
    let d = Daemon::start().await;
    let (_, v) = d.call("GET", "/v1/forge/repos?cli=gh", None).await;
    let repos = v["repos"].as_array().unwrap();
    assert_eq!(
        (repos.len(), &v["more"]),
        (101, &json!(false)),
        "both pages"
    );
    let shop = json!({ "name": "ada/shop", "about": null, "private": true, "fork": true, "archived": false });
    assert_eq!(repos[0], shop);
    assert_eq!(
        (&repos[1]["about"], &repos[1]["archived"]),
        (&json!("One of many"), &json!(true))
    );
    let (_, v) = d.call("GET", "/v1/forge/repos?cli=glab", None).await;
    let shop = json!({ "name": "acme/web/shop", "about": null, "private": true, "fork": true, "archived": false });
    assert_eq!(v["repos"], json!([shop]));

    let bare = said_file("shop", "git");
    d.git(&["clone", "-q", "--bare", ".", bare.to_str().unwrap()]);
    let into = d.root.display().to_string();
    let clone = async |id: &str, over: serde_json::Value| {
        let mut body = json!({ "url": "ada/shop", "via": "gh", "into": into, "ws": d.ws });
        body.as_object_mut()
            .unwrap()
            .extend(over.as_object().unwrap().clone());
        d.call_as(id, "POST", "/v1/clone", Some(body)).await
    };
    let (status, v) = clone("clone-1", json!({ "host": "github.example.com" })).await;
    assert_eq!((status, &v["added"]), (StatusCode::OK, &json!(true)), "{v}");
    let shop = d.root.join("shop");
    assert_eq!(v["path"], shop.display().to_string());
    assert_eq!(said("gh", "host").trim(), "github.example.com");
    assert_eq!(common::git(&shop, &["remote"]), "origin\nupstream");
    assert_eq!(common::git(&shop, &["rev-parse", "HEAD"]), d.tip("main"));

    // Outside the workspace's folder it's cloned, and nothing says it was
    // added.
    let away = d.home.join("away");
    std::fs::create_dir_all(&away).unwrap();
    let (status, v) = clone("clone-2", json!({ "into": away.display().to_string() })).await;
    assert_eq!(
        (status, &v["added"]),
        (StatusCode::OK, &json!(false)),
        "{v}"
    );
    // Listed already, and cloned back to where it was.
    std::fs::remove_dir_all(&shop).unwrap();
    let (_, v) = clone("clone-3", json!({})).await;
    assert_eq!(v["added"], true, "{v}");

    for bad in [
        "shop",
        "--upload-pack=x/y",
        "https://github.com/ada/shop",
        "ada/shop x",
    ] {
        let (status, v) = clone("clone-4", json!({ "url": bad, "name": "bad" })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {v}");
    }

    // Stopped half-way, nothing stays behind.
    std::fs::write(said_file("be", "slow"), "").unwrap();
    let began = said_file("has", "begun");
    let stop = async {
        while !began.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        d.call("POST", "/v1/activity/clone-5/cancel", None).await
    };
    let ((status, v), _) = tokio::join!(clone("clone-5", json!({ "name": "half" })), stop);
    assert_eq!(
        (status, &v["cancelled"]),
        (StatusCode::CONFLICT, &json!(true)),
        "{v}"
    );
    assert!(!d.root.join("half").exists());

    std::fs::write(said_file("signed", "out"), "").unwrap();
    let (status, v) = d.call("GET", "/v1/forge/repos?cli=gh", None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        v["error"],
        "gh isn't signed in. Run `gh auth login`, then try again."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_that_is_too_old_is_said_in_words() {
    let test = "a_git_that_is_too_old_is_said_in_words";
    let git = r#"
if [ "$1" = --version ] && [ ! -f "$SAID/git.updated" ]; then echo "git version 2.34.1"; exit; fi
PATH="${PATH#*:}" exec git "$@"
"#;
    if !with_programs(test, &[("git", git)]) {
        return;
    }
    let d = Daemon::start().await;
    let (status, v) = d.call("GET", "/v1/git", None).await;
    assert_eq!((status, &v["version"]), (StatusCode::OK, &json!("2.34.1")));
    let why = v["problem"].as_str().unwrap();
    assert!(why.contains("needs git 2.38 or later"), "{why}");
    assert!(why.contains("has 2.34.1, at "), "{why}");
    // Updated while Braid runs.
    std::fs::write(said_file("git", "updated"), "").unwrap();
    let (_, v) = d.call("GET", "/v1/git", None).await;
    assert_eq!(v["problem"], serde_json::Value::Null, "{v}");
}
