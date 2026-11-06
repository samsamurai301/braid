//! The real `braid` binary end to end, with braidd not running: `braid
//! install` puts the hooks in place, agent payloads go through `braid hook`
//! (which falls back to the ledger and the spool), git runs `braid
//! git-hook` (which seals locally), and `braid blame` reads it back.

#![allow(clippy::unwrap_used)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    braid_home: PathBuf,
    root: PathBuf,
    web: PathBuf,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let home = base.join("home");
        let braid_home = base.join("braid-home");
        let root = base.join("acme");
        let web = root.join("web");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&web).unwrap();
        let env = Env {
            _tmp: tmp,
            home,
            braid_home,
            root,
            web,
        };
        env.git(&["init", "-q"]);
        std::fs::write(env.web.join("README.md"), "# demo\n").unwrap();
        std::fs::write(
            env.web.join("cart.ts"),
            "export function total(items) {\n  return 0;\n}\n",
        )
        .unwrap();
        env.git(&["add", "-A"]);
        env.git(&["commit", "-qm", "init"]);
        let out = env.braid(&["init"]).arg(&env.root).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        env
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.env("HOME", &self.home)
            .env("BRAID_HOME", &self.braid_home)
            // A port nothing listens on: braidd is "down".
            .env("BRAID_PORT", "1")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Ana")
            .env("GIT_AUTHOR_EMAIL", "ana@example.com")
            .env("GIT_COMMITTER_NAME", "Ana")
            .env("GIT_COMMITTER_EMAIL", "ana@example.com")
            .env("GIT_EDITOR", "true");
        c
    }

    fn braid(&self, args: &[&str]) -> Command {
        let mut c = self.cmd(env!("CARGO_BIN_EXE_braid"));
        c.args(args).current_dir(&self.root);
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self
            .cmd("git")
            .arg("-C")
            .arg(&self.web)
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // A hook that failed to seal says so on stderr.
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("braid:"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Runs `braid hook <agent>` with a fixture, its paths moved here.
    fn hook(&self, agent: &str, dir: &str, name: &str) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../braid-agents/tests/fixtures")
            .join(dir)
            .join(name);
        let body = std::fs::read_to_string(path)
            .unwrap()
            .replace("/home/dev/acme/web", &self.web.display().to_string());
        let mut child = self
            .braid(&["hook", agent])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(body.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success());
        // A hook prints nothing: no decision, no output for the agent.
        assert!(
            out.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    fn blame(&self, file: &str) -> String {
        let out = self
            .braid(&["blame", "--json"])
            .arg(self.web.join(file))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| match l["kind"].as_str().unwrap() {
                "ai" => 'a',
                "mixed" => 'm',
                "human" => 'h',
                _ => '?',
            })
            .collect()
    }

    fn install(&self) {
        let out = self.braid(&["install", "--yes"]).output().unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn install_shows_first_changes_on_yes_and_uninstall_restores_exactly() {
    let env = Env::new();
    let settings = env.home.join(".claude/settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    // A user's own settings, with their own key order and a hook of theirs.
    let original = "{\n    \"permissions\": {\"allow\": [\"Bash(ls)\"]},\n    \"model\": \"opus\",\n    \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]}\n}\n";
    std::fs::write(&settings, original).unwrap();
    // An existing post-merge hook that isn't Braid's.
    let foreign = env.web.join(".git/hooks/post-merge");
    std::fs::write(&foreign, "#!/bin/sh\necho mine\n").unwrap();

    let dry = env.braid(&["install", "--dry-run"]).output().unwrap();
    let text = String::from_utf8_lossy(&dry.stdout);
    assert!(text.contains("settings.json"), "{text}");
    assert!(text.contains("hooks.json (new file)"), "{text}");
    assert!(text.contains("post-commit git hook"), "{text}");
    assert!(
        text.contains("post-merge already exists and isn't Braid's"),
        "{text}"
    );
    assert!(text.contains("/hooks"), "{text}");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
    // Without a terminal, it won't change anything unless told to.
    let refused = env
        .braid(&["install"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!refused.status.success());
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);

    env.install();
    let now: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    let keys: Vec<&String> = now.as_object().unwrap().keys().collect();
    assert_eq!(keys, vec!["permissions", "model", "hooks"]);
    assert_eq!(now["hooks"]["Stop"].as_array().unwrap().len(), 2);
    let cmd = now["hooks"]["PreToolUse"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap();
    assert!(cmd.ends_with(" hook claude-code"));
    let codex = env.home.join(".codex/hooks.json");
    assert!(codex.exists());
    let post_commit = env.web.join(".git/hooks/post-commit");
    assert!(
        std::fs::read_to_string(&post_commit)
            .unwrap()
            .contains("git-hook post-commit")
    );
    assert_eq!(
        std::fs::read_to_string(&foreign).unwrap(),
        "#!/bin/sh\necho mine\n"
    );
    // Installing again changes nothing.
    let again = env.braid(&["install", "--yes"]).output().unwrap();
    assert!(String::from_utf8_lossy(&again.stdout).contains("already installed"));

    let out = env.braid(&["uninstall", "--yes"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), original);
    assert!(!codex.exists());
    assert!(!post_commit.exists());
    assert_eq!(
        std::fs::read_to_string(&foreign).unwrap(),
        "#!/bin/sh\necho mine\n"
    );
}

#[test]
fn uninstall_keeps_later_changes_and_removes_only_braids_hooks() {
    let env = Env::new();
    env.install();
    let settings = env.home.join(".claude/settings.json");
    let mut doc: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    doc["theme"] = serde_json::json!("dark");
    std::fs::write(&settings, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    let out = env.braid(&["uninstall", "--yes"]).output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("keep the rest"));
    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap();
    assert_eq!(after, serde_json::json!({ "theme": "dark" }));
}

#[test]
fn a_claude_code_session_is_captured_sealed_and_carried_with_braidd_down() {
    let env = Env::new();
    env.install();
    // The tools change the files; their hooks report it.
    std::fs::write(
        env.web.join("hello.ts"),
        "export function hello(): string { return 'hi'; }\n",
    )
    .unwrap();
    std::fs::write(
        env.web.join("cart.ts"),
        "export function total(items) {\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n",
    )
    .unwrap();
    for name in [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-write-create.json",
        "post-tool-use-write-create.json",
        "pre-tool-use-edit.json",
        "post-tool-use-edit.json",
        "permission-request-bash.docs.json",
    ] {
        env.hook("claude-code", "claude-code/2.1.267", name);
    }
    // The events wait in the spool for braidd as kinds, paths and counts:
    // the prompt and the files' contents are nowhere in it.
    let spool = std::fs::read_to_string(env.braid_home.join("spool/hooks.jsonl")).unwrap();
    assert_eq!(spool.lines().count(), 7);
    for line in spool.lines() {
        serde_json::from_str::<serde_json::Value>(line).unwrap();
    }
    for secret in [
        "Do exactly these",
        "items.reduce",
        "return 'hi'",
        "\"prompt\":",
    ] {
        assert!(!spool.contains(secret), "the spool keeps {secret:?}");
    }
    assert!(spool.contains("\"inserted\":1"), "{spool}");

    env.git(&["add", "-A"]);
    env.git(&["commit", "-qm", "agent work"]);
    let note = env.git(&["notes", "--ref=ai", "show", "HEAD"]);
    assert!(note.contains("authorship/3.0.0"), "{note}");
    assert!(note.contains("\"tool\": \"claude\""), "{note}");
    assert_eq!(env.blame("cart.ts"), "?a?");
    assert_eq!(env.blame("hello.ts"), "a");

    // Amend, then rebase onto a moved main, then cherry-pick elsewhere.
    std::fs::write(env.web.join("README.md"), "# demo\nnotes\n").unwrap();
    env.git(&["commit", "-qa", "--amend", "--no-edit"]);
    assert_eq!(env.blame("cart.ts"), "?a?");
    env.git(&["checkout", "-qb", "feat"]);
    env.git(&["checkout", "-q", "main"]);
    env.git(&["reset", "-q", "--hard", "HEAD~1"]);
    std::fs::write(env.web.join("other.md"), "x\n").unwrap();
    env.git(&["add", "-A"]);
    env.git(&["commit", "-qm", "other"]);
    env.git(&["checkout", "-q", "feat"]);
    env.git(&["rebase", "-q", "main"]);
    assert_eq!(env.blame("hello.ts"), "a");
    let feat = env.git(&["rev-parse", "HEAD"]);
    env.git(&["checkout", "-q", "-b", "picked", "main"]);
    env.git(&["cherry-pick", &feat]);
    assert_eq!(env.blame("cart.ts"), "?a?");
    assert_eq!(env.blame("hello.ts"), "a");

    // Human text is never called human without evidence.
    let readme = env.blame("README.md");
    assert!(readme.chars().all(|c| c == '?'), "{readme}");
}

#[test]
fn a_recorded_codex_session_is_captured_and_survives_a_squash() {
    let env = Env::new();
    env.install();
    env.git(&["checkout", "-qb", "feat"]);
    // What the recorded apply_patch did to the files.
    std::fs::write(
        env.web.join("hello.ts"),
        "export function hello(): string { return 'hi'; }\n",
    )
    .unwrap();
    std::fs::write(
        env.web.join("cart.ts"),
        "export function total(items) {\n  return items.reduce((sum, item) => sum + item.price, 0);\n}\n",
    )
    .unwrap();
    for name in [
        "session-start.json",
        "user-prompt-submit.json",
        "pre-tool-use-apply-patch.json",
        "post-tool-use-apply-patch.json",
    ] {
        env.hook("codex", "codex/0.167.0", name);
    }
    env.git(&["add", "-A"]);
    env.git(&["commit", "-qm", "hello"]);
    std::fs::write(env.web.join("notes.md"), "by hand\n").unwrap();
    env.git(&["add", "-A"]);
    env.git(&["commit", "-qm", "notes"]);
    env.git(&["reset", "-q", "--soft", "main"]);
    env.git(&["commit", "-qm", "squashed"]);
    assert_eq!(env.blame("hello.ts"), "a");
    assert_eq!(env.blame("cart.ts"), "?a?");
    assert_eq!(env.blame("notes.md"), "?");
    let out = env
        .braid(&["blame"])
        .arg(env.web.join("cart.ts"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("1 of 3 lines by agents (33%)"), "{text}");
    assert!(text.contains("Codex · gpt-5.6-luna"), "{text}");
}
