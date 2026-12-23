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
