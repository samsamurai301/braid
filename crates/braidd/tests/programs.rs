//! What the git client runs outside git (the person's agent, their editor
//! and file manager, `gh` and `glab`), with programs standing in for them:
//! the test sees what each one is given and Braid gets its answer.

#![allow(clippy::unwrap_used)]

mod common;

use axum::http::StatusCode;
use common::{Daemon, said, with_programs};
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
