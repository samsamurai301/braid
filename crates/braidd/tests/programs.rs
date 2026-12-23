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
async fn a_message_is_written_from_what_is_staged() {
    let test = "a_message_is_written_from_what_is_staged";
    // Codex answers in a fence, which isn't part of the message.
    let codex = "cat > \"$SAID/codex.input\"; printf '```\\nSell hats\\n\\nThey sell.\\n```\\n'";
    let claude = r#"
[ -f "$SAID/be.slow" ] && { : > "$SAID/has.begun"; exec sleep 30; }
cat > "$SAID/claude.input"; echo 'Sell more'
"#;
    if !with_programs(test, &[("claude", claude), ("codex", codex)]) {
        return;
    }
    let d = Daemon::start().await;
    let tip = d.commit("hats.ts", "last one\n", "Add hats");
    d.write("hats.ts", "last one\nstaged\n");
    d.git(&["add", "hats.ts"]);
    d.write("hats.ts", "last one\nstaged\nloose\n");
    let (_, v) = d
        .post("ai/message", json!({ "agent": "codex", "amend": false }))
        .await;
    assert_eq!(v["message"], "Sell hats\n\nThey sell.");
    let prompt = said("codex", "input");
    assert!(
        prompt.contains("+staged") && prompt.contains("- Add hats"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("loose") && !prompt.contains("+last one"),
        "{prompt}"
    );
    // An amend's message is about the last commit as well.
    let (_, v) = d
        .post("ai/message", json!({ "agent": "claude", "amend": true }))
        .await;
    assert_eq!(v["message"], "Sell more");
    let prompt = said("claude", "input");
    assert!(
        prompt.contains("+last one") && prompt.contains("+staged"),
        "{prompt}"
    );
    assert_eq!(
        (d.tip("HEAD"), d.dirt().as_str()),
        (tip, "MM hats.ts"),
        "nothing is committed"
    );

    // Stopped by its own ID, while the person goes on working.
    std::fs::write(said_file("be", "slow"), "").unwrap();
    let ask = json!({ "agent": "claude", "amend": false });
    let stop = async {
        while !said_file("has", "begun").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        d.ok("stage", json!({ "paths": ["hats.ts"] })).await;
        d.call("POST", "/v1/activity/ai-step/cancel", None).await
    };
    let ((status, v), _) = tokio::join!(d.post_as("ai-step", "ai/message", ask), stop);
    assert_eq!(
        (status, &v["cancelled"]),
        (StatusCode::CONFLICT, &json!(true))
    );
    assert_eq!(d.dirt(), "M  hats.ts");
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

#[tokio::test(flavor = "multi_thread")]
async fn a_pull_request_is_opened_and_checked_out_through_the_cli() {
    let test = "a_pull_request_is_opened_and_checked_out_through_the_cli";
    let gh = r#"
case "$1 $2" in
  "pr create") echo "Creating pull request" >&2; echo "https://github.com/ada/shop/pull/8" ;;
  "pr checkout") git fetch -q origin "pull/$3/head:theirs" && git switch -q theirs ;;
  *) exit 1 ;;
esac
"#;
    let glab = "echo 'https://gitlab.com/ada/shop/-/merge_requests/3'";
    if !with_programs(test, &[("gh", gh), ("glab", glab)]) {
        return;
    }
    let d = Daemon::start().await;
    let bare = d.origin();
    d.git(&["switch", "-qc", "theirs-here"]);
    let theirs = d.commit("t.ts", "t\n", "theirs");
    d.git(&["push", "-q", "origin", "HEAD:refs/pull/7/head"]);
    d.git(&["switch", "-q", "main"]);
    d.git(&["branch", "-qD", "theirs-here"]);
    // The forge is known by the remote's address; fetches go to the folder.
    let real = bare.display().to_string();
    let on = |d: &Daemon, url: &str| {
        d.git(&["remote", "set-url", "origin", url]);
        d.git(&["config", &format!("url.{real}.insteadOf"), url]);
    };
    on(&d, "https://github.com/ada/shop.git");

    let body = json!({ "title": " Sell it ", "body": "Two\nlines", "base": "main", "head": "feat", "draft": true });
    let v = d.ok("pr/create", body.clone()).await;
    assert_eq!(v["url"], "https://github.com/ada/shop/pull/8");
    let args =
        "pr\ncreate\n--title\nSell it\n--body\nTwo\nlines\n--base\nmain\n--head\nfeat\n--draft";
    assert_eq!(said("gh", "args").trim(), args);
    let blank = json!({ "title": " ", "base": "main", "head": "feat" });
    let sly = json!({ "title": "x", "base": "--web", "head": "feat" });
    for bad in [blank, sly] {
        let (status, _) = d.post("pr/create", bad).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    d.ok("pr/checkout", json!({ "number": 7 })).await;
    assert_eq!((d.branch().as_str(), d.tip("HEAD")), ("theirs", theirs));
    d.undo("Check out pull request #7").await;
    assert_eq!((d.branch().as_str(), d.at("theirs")), ("main", None));

    on(&d, "https://gitlab.com/ada/shop.git");
    let v = d.ok("pr/create", body).await;
    assert_eq!(v["url"], "https://gitlab.com/ada/shop/-/merge_requests/3");
    assert!(said("glab", "args").starts_with("mr\ncreate\n--title\nSell it\n"));
}

#[tokio::test(flavor = "multi_thread")]
async fn git_lfs_gets_what_was_asked() {
    // Git starts `git-lfs` for `git lfs`; this one writes what `track` does.
    let lfs = r#"
case "$1" in
  version) echo "git-lfs/3.5.1" ;;
  track) echo "$2 filter=lfs diff=lfs merge=lfs -text" >> .gitattributes ;;
  untrack) grep -vF "$2 " .gitattributes > left; mv left .gitattributes ;;
  unlock) [ "$2" = --force ] || { echo "Lock is owned by ada" >&2; exit 2; } ;;
esac
"#;
    if !with_programs("git_lfs_gets_what_was_asked", &[("git-lfs", lfs)]) {
        return;
    }
    let d = Daemon::start().await;
    let ask = async |body: serde_json::Value| {
        d.ok("lfs", body).await;
        said("git-lfs", "args").trim().replace('\n', " ")
    };
    let (psd, art) = (json!("*.psd"), json!("art/my file.psd"));
    let track = json!({ "action": "track", "pattern": psd });
    assert_eq!(ask(json!({ "action": "install" })).await, "install --local");
    assert_eq!(ask(track.clone()).await, "track *.psd");
    assert_eq!(d.get("lfs").await["patterns"], json!(["*.psd"]));
    d.undo("Track *.psd with Git LFS").await;
    assert_eq!(d.get("lfs").await["patterns"], json!([]));
    ask(track).await;
    let untrack = json!({ "action": "untrack", "pattern": psd });
    assert_eq!(ask(untrack).await, "untrack *.psd");
    assert_eq!(d.get("lfs").await["patterns"], json!([]));
    let lock = json!({ "action": "lock", "path": art });
    assert_eq!(ask(lock).await, "lock art/my file.psd");
    let (status, v) = d
        .post("lfs", json!({ "action": "unlock", "path": art }))
        .await;
    let output = v["output"].as_str().unwrap_or_default();
    assert!(status.is_server_error() && output.contains("ada"), "{v}");
    let force = json!({ "action": "unlock", "path": art, "force": true });
    assert_eq!(ask(force).await, "unlock --force art/my file.psd");
    assert_eq!(ask(json!({ "action": "pull" })).await, "pull");
    assert_eq!(ask(json!({ "action": "prune" })).await, "prune");
    for bad in [json!("--all"), json!("")] {
        let (status, _) = d
            .post("lfs", json!({ "action": "track", "pattern": bad }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}
