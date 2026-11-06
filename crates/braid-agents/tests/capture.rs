//! From a recorded hook payload to a sealed note and blame, against real
//! git: the fixture's paths are moved into a temporary repo first.

#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::process::Command;

use braid_agents::capture::{Resolver, record};
use braid_agents::{Agent, parse};
use braid_prov::{Kind, Ledger, blame, carry};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "Ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn fixture(agent: &str, name: &str, root: &Path) -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(agent)
        .join(name);
    std::fs::read_to_string(path)
        .unwrap()
        .replace("/home/dev/acme/web", &root.display().to_string())
        .into_bytes()
}

fn kinds(ledger: &Ledger, root: &Path, file: &str) -> String {
    let repo = braid_git::Repo::open(root).unwrap();
    blame(Some(ledger), &repo, file, None)
        .unwrap()
        .iter()
        .map(|l| match l.kind {
            Kind::Ai => 'a',
            Kind::Mixed => 'm',
            Kind::Human => 'h',
            Kind::Unknown => '?',
        })
        .collect()
}

fn setup() -> (tempfile::TempDir, std::path::PathBuf, Ledger) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("web");
    std::fs::create_dir_all(&root).unwrap();
    let root = root.canonicalize().unwrap();
    git(&root, &["init", "-q"]);
    std::fs::write(root.join("README.md"), "# demo\n").unwrap();
    std::fs::write(
        root.join("cart.ts"),
        "export function total(items) {\n  return 0;\n}\n",
    )
    .unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "init"]);
    let ledger = Ledger::open_in(&tmp.path().join("home")).unwrap();
    (tmp, root, ledger)
}

#[test]
fn a_recorded_claude_code_session_is_sealed_and_blamed() {
    let (_tmp, root, ledger) = setup();
    let mut resolver = Resolver::default();
    // What the tools did to the files, then what their hooks said.
    std::fs::write(
        root.join("hello.ts"),
        "export function hello(): string { return 'hi'; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("cart.ts"),
        "export function total(items) {\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n",
    )
    .unwrap();
    for name in ["post-tool-use-write-create.json", "post-tool-use-edit.json"] {
        let e = parse(
            Agent::ClaudeCode,
            &fixture("claude-code/2.1.267", name, &root),
        )
        .unwrap();
        let got = record(&ledger, &mut resolver, &e, Some("claude-opus-5"), None).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].worktree.root, root);
    }
    assert_eq!(kinds(&ledger, &root, "cart.ts"), "?a?");
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "agent work"]);
    let repo = braid_git::Repo::open(&root).unwrap();
    let report = carry::post_commit(Some(&ledger), &repo).unwrap().unwrap();
    assert_eq!((report.ai, report.unknown), (2, 0));
    assert_eq!(kinds(&ledger, &root, "cart.ts"), "?a?");
    assert_eq!(kinds(&ledger, &root, "hello.ts"), "a");
    let line = &blame(Some(&ledger), &repo, "hello.ts", None).unwrap()[0];
    let agent = line.agent.as_ref().unwrap();
    assert_eq!(
        (agent.tool.as_str(), agent.model.as_str()),
        ("claude", "claude-opus-5")
    );
    assert_eq!(agent.id, "2c423559-5961-4c8f-916e-a1c17eeadd19");
}

#[test]
fn a_recorded_codex_patch_is_sealed_and_blamed() {
    let (_tmp, root, ledger) = setup();
    let mut resolver = Resolver::default();
    // What apply_patch did, then its hook.
    std::fs::write(
        root.join("hello.ts"),
        "export function hello(): string { return 'hi'; }\n",
    )
    .unwrap();
    std::fs::write(
        root.join("cart.ts"),
        "export function total(items) {\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n",
    )
    .unwrap();
    let e = parse(
        Agent::Codex,
        &fixture("codex/0.167.0", "post-tool-use-apply-patch.json", &root),
    )
    .unwrap();
    let got = record(&ledger, &mut resolver, &e, None, None).unwrap();
    assert_eq!(got.len(), 2);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-qm", "codex"]);
    let repo = braid_git::Repo::open(&root).unwrap();
    let report = carry::post_commit(Some(&ledger), &repo).unwrap().unwrap();
    assert_eq!((report.ai, report.unknown), (2, 0));
    assert_eq!(kinds(&ledger, &root, "hello.ts"), "a");
    assert_eq!(kinds(&ledger, &root, "cart.ts"), "?a?");
    let line = &blame(Some(&ledger), &repo, "hello.ts", None).unwrap()[0];
    let agent = line.agent.as_ref().unwrap();
    assert_eq!(
        (agent.tool.as_str(), agent.model.as_str()),
        ("codex", "gpt-5.6-luna")
    );
}
