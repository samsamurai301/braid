//! `braid install` and `braid uninstall` end to end with the real binary.
//! HOME and BRAID_HOME always point into a fresh temp folder, never the
//! real home.

#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Env {
    _tmp: tempfile::TempDir,
    base: PathBuf,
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
            base,
            home,
            braid_home,
            root,
            web,
        };
        let out = env
            .cmd("git")
            .args(["init", "-q"])
            .arg(&env.web)
            .output()
            .unwrap();
        assert!(out.status.success());
        let out = env.braid(&["init", env.root.to_str().unwrap()]);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        env
    }

    fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(program);
        c.env("HOME", &self.home)
            .env("BRAID_HOME", &self.braid_home)
            .env("BRAID_PORT", "1")
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .current_dir(&self.root);
        c
    }

    /// Runs the braid binary at `exe` (a copy, a link or the real one).
    fn braid_at(&self, exe: &Path, args: &[&str]) -> Output {
        self.cmd(exe)
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    fn braid(&self, args: &[&str]) -> Output {
        self.braid_at(Path::new(env!("CARGO_BIN_EXE_braid")), args)
    }

    fn settings(&self) -> PathBuf {
        self.home.join(".claude/settings.json")
    }

    fn codex(&self) -> PathBuf {
        self.home.join(".codex/hooks.json")
    }

    fn git_hook(&self, name: &str) -> PathBuf {
        self.web.join(".git/hooks").join(name)
    }

    fn install_dir(&self) -> PathBuf {
        self.braid_home.join("install")
    }

    fn write_settings(&self, text: &str) {
        let s = self.settings();
        std::fs::create_dir_all(s.parent().unwrap()).unwrap();
        std::fs::write(&s, text).unwrap();
    }
}

fn ok(out: &Output) -> String {
    assert!(
        out.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn all_output(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

/// Whether file permissions stop this process (they don't for root).
#[cfg(unix)]
fn permissions_apply(env: &Env) -> bool {
    let probe = env.base.join("probe");
    std::fs::write(&probe, "x").unwrap();
    set_mode(&probe, 0o000);
    let blocked = std::fs::read(&probe).is_err();
    set_mode(&probe, 0o600);
    blocked
}

#[cfg(unix)]
#[test]
fn a_file_braid_cant_read_is_left_alone_not_taken_for_a_new_one() {
    let env = Env::new();
    if !permissions_apply(&env) {
        return;
    }
    let original = "{\n  \"model\": \"opus\"\n}\n";
    env.write_settings(original);
    set_mode(&env.settings(), 0o000);
    let hook = env.git_hook("post-commit");
    std::fs::write(&hook, "#!/bin/sh\necho mine\n").unwrap();
    set_mode(&hook, 0o000);

    let out = env.braid(&["install", "--yes"]);
    let text = all_output(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("settings.json"), "{text}");
    assert!(text.contains("can't read"), "{text}");
    // The rest is still installed.
    assert!(env.codex().exists());
    assert!(read(&env.git_hook("post-merge")).contains("git-hook post-merge"));
    // Neither unreadable file was touched or recorded.
    let state = read(&env.install_dir().join("state.json"));
    assert!(!state.contains("settings.json"), "{state}");
    assert!(!state.contains("post-commit"), "{state}");
    assert_eq!(mode(&env.settings()), 0o000);
    assert_eq!(mode(&hook), 0o000);
    set_mode(&env.settings(), 0o644);
    set_mode(&hook, 0o755);
    assert_eq!(read(&env.settings()), original);
    assert_eq!(read(&hook), "#!/bin/sh\necho mine\n");
    ok(&env.braid(&["uninstall", "--yes"]));
    assert_eq!(read(&env.settings()), original);
    assert_eq!(read(&hook), "#!/bin/sh\necho mine\n");
    assert!(!env.codex().exists());
}

#[cfg(unix)]
#[test]
fn uninstall_keeps_the_backup_of_a_file_it_cant_read() {
    let env = Env::new();
    if !permissions_apply(&env) {
        return;
    }
    let original = "{\n  \"model\": \"opus\"\n}\n";
    env.write_settings(original);
    ok(&env.braid(&["install", "--yes"]));
    set_mode(&env.settings(), 0o000);

    let out = env.braid(&["uninstall", "--yes"]);
    let text = all_output(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("can't read"), "{text}");
    // The rest is undone; the unreadable file waits for another try.
    assert!(!env.codex().exists());
    assert!(!env.git_hook("post-commit").exists());
    set_mode(&env.settings(), 0o644);
    ok(&env.braid(&["uninstall", "--yes"]));
    assert_eq!(read(&env.settings()), original);
}
