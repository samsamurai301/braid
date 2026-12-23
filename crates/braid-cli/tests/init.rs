#![allow(clippy::unwrap_used)]

use std::process::Command;

fn braid(home: &std::path::Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_braid"));
    cmd.env("BRAID_HOME", home);
    cmd
}

#[test]
fn init_and_the_v01_alias_write_the_same_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    let root = tmp.path().join("acme");
    for repo in ["web", "api"] {
        let status = Command::new("git")
            .args(["init", "-q"])
            .arg(root.join(repo))
            .status()
            .unwrap();
        assert!(status.success());
    }

    let out = braid(&home).arg("init").arg(&root).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert!(stdout.contains("2 repos in 1 group."), "{stdout}");
    let first = std::fs::read_to_string(root.join("braid.toml")).unwrap();

    let out = braid(&home)
        .args(["ws", "init"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .starts_with("Updated ")
    );
    assert_eq!(
        std::fs::read_to_string(root.join("braid.toml")).unwrap(),
        first
    );
}

#[test]
fn init_without_repos_fails_with_a_plain_message() {
    let tmp = tempfile::tempdir().unwrap();
    let out = braid(&tmp.path().join("home"))
        .arg("init")
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(stderr.starts_with("braid: No git repos in"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_git_that_is_too_old_is_said_on_the_way_in() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let (home, bin) = (tmp.path().join("home"), tmp.path().join("bin"));
    std::fs::create_dir_all(&bin).unwrap();
    let git = bin.join("git");
    std::fs::write(&git, "#!/bin/sh\necho 'git version 2.34.1'\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", bin.display());
    let said = |args: &[&str]| {
        let mut cmd = braid(&home);
        let out = cmd.args(args).env("PATH", &path).output().unwrap();
        String::from_utf8(out.stderr).unwrap()
    };
    let folder = tmp.path().display().to_string();
    let err = said(&["init", &folder]);
    assert!(err.contains("Braid needs git 2.38 or later"), "{err}");
    assert!(!said(&["stop"]).contains("needs git"));
}
