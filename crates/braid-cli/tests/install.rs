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

/// The backups `braid install` keeps, by file name.
fn backups(env: &Env) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = std::fs::read_dir(env.install_dir())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "orig"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read(&p).unwrap())
        })
        .collect();
    out.sort();
    out
}

/// Takes Braid's Claude Code hooks out by hand, so install has work again.
fn drop_braid_hooks(env: &Env) {
    let mut doc: serde_json::Value = serde_json::from_str(&read(&env.settings())).unwrap();
    doc.as_object_mut().unwrap().remove("hooks");
    std::fs::write(env.settings(), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
}

#[test]
fn a_damaged_state_file_stops_install_and_uninstall_and_keeps_the_backups() {
    let env = Env::new();
    let original = "{\n  \"model\": \"opus\"\n}\n";
    env.write_settings(original);
    ok(&env.braid(&["install", "--yes"]));
    let kept = backups(&env);
    assert!(kept.iter().any(|(_, b)| b == original.as_bytes()));
    let state = env.install_dir().join("state.json");
    // Cut short, as a crash in the middle of writing it would leave it.
    let bytes = std::fs::read(&state).unwrap();
    std::fs::write(&state, &bytes[..bytes.len() / 2]).unwrap();
    drop_braid_hooks(&env);

    for args in [["install", "--yes"], ["uninstall", "--yes"]] {
        let out = env.braid(&args);
        let text = all_output(&out);
        assert!(!out.status.success(), "{args:?}: {text}");
        assert!(text.contains(&state.display().to_string()), "{text}");
        assert_eq!(backups(&env), kept, "{args:?}");
    }
    // Neither got as far as the settings.
    assert!(!read(&env.settings()).contains("braid"));
}

#[test]
fn a_backup_without_a_record_is_never_overwritten() {
    let env = Env::new();
    let original = "{\n  \"model\": \"opus\"\n}\n";
    env.write_settings(original);
    ok(&env.braid(&["install", "--yes"]));
    let kept = backups(&env);
    // The record is lost but the backups are still there.
    std::fs::remove_file(env.install_dir().join("state.json")).unwrap();
    drop_braid_hooks(&env);

    let out = env.braid(&["install", "--yes"]);
    let text = all_output(&out);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("backup"), "{text}");
    assert_eq!(backups(&env), kept);
}

#[cfg(unix)]
fn is_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .unwrap()
        .file_type()
        .is_symlink()
}

#[cfg(unix)]
#[test]
fn settings_keep_their_links_and_modes_and_backups_are_private() {
    let env = Env::new();
    // Claude Code's settings live in a dotfiles folder, linked in.
    let dotfiles = env.base.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    let target = dotfiles.join("claude-settings.json");
    let original = "{\n  \"model\": \"opus\"\n}\n";
    std::fs::write(&target, original).unwrap();
    set_mode(&target, 0o640);
    std::fs::create_dir_all(env.settings().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, env.settings()).unwrap();
    // Codex's hooks are a plain file only its owner may read.
    let codex_original = "{}\n";
    std::fs::create_dir_all(env.codex().parent().unwrap()).unwrap();
    std::fs::write(env.codex(), codex_original).unwrap();
    set_mode(&env.codex(), 0o600);

    ok(&env.braid(&["install", "--yes"]));
    assert!(is_link(&env.settings()));
    assert!(read(&target).contains(" hook claude-code"));
    assert_eq!(mode(&target), 0o640);
    assert!(read(&env.codex()).contains(" hook codex"));
    assert_eq!(mode(&env.codex()), 0o600);
    assert_eq!(mode(&env.git_hook("post-commit")) & 0o111, 0o111);
    // Backups can hold secrets (settings carry env vars): owner only.
    assert_eq!(mode(&env.install_dir()), 0o700);
    for entry in std::fs::read_dir(env.install_dir()).unwrap() {
        let p = entry.unwrap().path();
        assert_eq!(mode(&p), 0o600, "{}", p.display());
    }

    ok(&env.braid(&["uninstall", "--yes"]));
    assert!(is_link(&env.settings()));
    assert_eq!(read(&target), original);
    assert_eq!(mode(&target), 0o640);
    assert_eq!(read(&env.codex()), codex_original);
    assert_eq!(mode(&env.codex()), 0o600);
}

#[cfg(unix)]
#[test]
fn a_link_to_a_file_not_there_yet_is_written_through_and_left_as_it_was() {
    let env = Env::new();
    let dotfiles = env.base.join("dotfiles");
    std::fs::create_dir_all(&dotfiles).unwrap();
    std::fs::create_dir_all(env.settings().parent().unwrap()).unwrap();
    // Relative, as dotfile managers often make them.
    std::os::unix::fs::symlink("../../dotfiles/claude.json", env.settings()).unwrap();

    ok(&env.braid(&["install", "--yes"]));
    assert!(is_link(&env.settings()));
    assert!(read(&dotfiles.join("claude.json")).contains(" hook claude-code"));

    ok(&env.braid(&["uninstall", "--yes"]));
    assert!(is_link(&env.settings()));
    assert!(!dotfiles.join("claude.json").exists());
}

fn settings_json(env: &Env) -> serde_json::Value {
    serde_json::from_str(&read(&env.settings())).unwrap()
}

#[test]
fn an_edit_between_two_installs_survives_uninstall() {
    let env = Env::new();
    env.write_settings("{\n  \"model\": \"opus\"\n}\n");
    ok(&env.braid(&["install", "--yes"]));
    // The user changes a setting and, while at it, drops Braid's hooks;
    // installing again puts them back.
    let mut doc = settings_json(&env);
    doc["theme"] = serde_json::json!("dark");
    doc.as_object_mut().unwrap().remove("hooks");
    std::fs::write(env.settings(), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    ok(&env.braid(&["install", "--yes"]));
    assert!(read(&env.settings()).contains(" hook claude-code"));

    let out = ok(&env.braid(&["uninstall", "--yes"]));
    assert!(out.contains("remove only Braid's hooks"), "{out}");
    assert_eq!(
        settings_json(&env),
        serde_json::json!({ "model": "opus", "theme": "dark" })
    );
}

#[test]
fn a_file_deleted_between_two_installs_is_deleted_again_by_uninstall() {
    let env = Env::new();
    env.write_settings("{\n  \"model\": \"opus\"\n}\n");
    ok(&env.braid(&["install", "--yes"]));
    std::fs::remove_file(env.settings()).unwrap();
    ok(&env.braid(&["install", "--yes"]));
    assert!(read(&env.settings()).contains(" hook claude-code"));

    ok(&env.braid(&["uninstall", "--yes"]));
    assert!(!env.settings().exists());
}

/// The user's own edit: a setting added as the first line of the object.
fn add_theme(text: &str, indent: &str) -> String {
    text.replacen('{', &format!("{{\n{indent}\"theme\": \"dark\","), 1)
}

#[test]
fn install_keeps_the_files_layout_and_uninstall_takes_out_only_braids_lines() {
    // Each file's own layout, and empty things of the user's own (a hooks
    // object, an event list, an entry with no hooks) Braid must not take.
    let cases = [
        (
            "    ",
            "{\n    \"permissions\": {\"allow\": [\"Bash(ls)\"]},\n    \"model\": \"opus\",\n    \"n\": 1.0e3,\n    \"hooks\": {\n        \"Stop\": [\n            {\n                \"hooks\": [\n                    {\n                        \"type\": \"command\",\n                        \"command\": \"say done\"\n                    }\n                ]\n            }\n        ]\n    }\n}\n",
        ),
        ("\t", "{\n\t\"model\": \"opus\"\n}"),
        ("  ", "{\n  \"hooks\": {}\n}\n"),
        (
            "  ",
            "{\n  \"hooks\": {\n    \"Notification\": [],\n    \"Stop\": [\n      {\n        \"matcher\": \"\",\n        \"hooks\": []\n      }\n    ]\n  },\n  \"model\": \"opus\"\n}\n",
        ),
    ];
    for (indent, original) in cases {
        let env = Env::new();
        env.write_settings(original);
        ok(&env.braid(&["install", "--yes"]));
        let now = read(&env.settings());
        assert!(now.contains(" hook claude-code"), "{now}");
        // Braid's lines are indented the file's way.
        for line in now.lines() {
            let lead = &line[..line.len() - line.trim_start().len()];
            assert_eq!(
                lead.replace(indent, ""),
                "",
                "{indent:?} file got {line:?}:\n{now}"
            );
        }
        // Every line the user wrote is still there, in order and unchanged,
        // but for an empty list or object Braid's entries now go into.
        let mut rest = now.as_str();
        for line in original.lines() {
            let line = line.split("{}").next().unwrap();
            let line = line.split("[]").next().unwrap();
            let at = rest
                .find(line)
                .unwrap_or_else(|| panic!("{line:?} is gone:\n{now}"));
            rest = &rest[at + line.len()..];
        }

        // An edit of the user's makes uninstall take Braid's lines out
        // rather than put the original back: the result is the original
        // with the edit, byte for byte.
        std::fs::write(env.settings(), add_theme(&now, indent)).unwrap();
        ok(&env.braid(&["uninstall", "--yes"]));
        assert_eq!(read(&env.settings()), add_theme(original, indent));
    }
}

#[test]
fn a_settings_file_braid_made_goes_when_only_braids_hooks_were_in_it() {
    let env = Env::new();
    ok(&env.braid(&["install", "--yes"]));
    // The user changes one of Braid's hooks, nothing else.
    let now = read(&env.settings());
    std::fs::write(
        env.settings(),
        now.replacen("\"timeout\": 5", "\"timeout\": 9", 1),
    )
    .unwrap();
    ok(&env.braid(&["uninstall", "--yes"]));
    assert!(!env.settings().exists());
}

/// Puts the braid binary at `to` (a hard link, or a copy across file
/// systems), as an install or an upgrade would.
fn place_binary(to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    let from = Path::new(env!("CARGO_BIN_EXE_braid"));
    if std::fs::hard_link(from, to).is_err() {
        std::fs::copy(from, to).unwrap();
    }
}

/// Every command Braid's hooks run, in both settings files and the git
/// hooks.
fn hook_commands(env: &Env) -> Vec<String> {
    let mut out = Vec::new();
    for path in [env.settings(), env.codex()] {
        let doc: serde_json::Value = serde_json::from_str(&read(&path)).unwrap();
        for list in doc["hooks"].as_object().unwrap().values() {
            for entry in list.as_array().unwrap() {
                for h in entry["hooks"].as_array().unwrap() {
                    out.push(h["command"].as_str().unwrap().to_string());
                }
            }
        }
    }
    for hook in ["post-commit", "post-rewrite", "post-merge"] {
        let script = read(&env.git_hook(hook));
        let exec = script.lines().find(|l| l.starts_with("exec ")).unwrap();
        out.push(exec.trim_start_matches("exec ").to_string());
    }
    out
}

#[test]
fn installing_from_a_moved_binary_points_every_hook_at_it() {
    let env = Env::new();
    let original = "{\n  \"model\": \"opus\"\n}\n";
    env.write_settings(original);
    let old = env.base.join("old/bin/braid");
    place_binary(&old);
    ok(&env.braid_at(&old, &["install", "--yes"]));
    // The binary moves; the old one is gone.
    let new = env.base.join("new/bin/braid");
    place_binary(&new);
    std::fs::remove_file(&old).unwrap();

    let out = ok(&env.braid_at(&new, &["install", "--yes"]));
    assert!(
        out.contains("update Braid's 10 hooks that run another braid binary"),
        "{out}"
    );
    assert!(out.contains("update the post-commit git hook"), "{out}");
    let commands = hook_commands(&env);
    assert_eq!(commands.len(), 10 + 8 + 3);
    let new_path = new.display().to_string();
    for c in &commands {
        assert!(c.starts_with(&format!("{new_path} ")), "{c}");
    }
    assert!(!read(&env.settings()).contains("old/bin"));
    // Nobody else touched the file, so uninstall still restores it exactly.
    ok(&env.braid_at(&new, &["uninstall", "--yes"]));
    assert_eq!(read(&env.settings()), original);
}

#[cfg(unix)]
#[test]
fn hooks_call_a_package_managers_link_not_its_versioned_folder() {
    // Homebrew's layout: bin/braid links to Cellar/braid/<version>/bin/braid,
    // and an upgrade deletes that versioned folder.
    let env = Env::new();
    place_binary(&env.base.join("brew/Cellar/braid/0.2.0/bin/braid"));
    let bin = env.base.join("brew/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink("../Cellar/braid/0.2.0/bin/braid", bin.join("braid")).unwrap();
    let link = bin.join("braid").display().to_string();

    // Run by its path.
    ok(&env.braid_at(&bin.join("braid"), &["install", "--yes"]));
    for c in hook_commands(&env) {
        assert!(c.starts_with(&format!("{link} ")), "{c}");
    }
    ok(&env.braid_at(&bin.join("braid"), &["uninstall", "--yes"]));

    // Run by name, found on PATH, as a shell does.
    let path = std::env::join_paths(
        std::iter::once(bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let out = env
        .cmd("braid")
        .env("PATH", &path)
        .args(["install", "--yes"])
        .output()
        .unwrap();
    ok(&out);
    for c in hook_commands(&env) {
        assert!(c.starts_with(&format!("{link} ")), "{c}");
    }
}
