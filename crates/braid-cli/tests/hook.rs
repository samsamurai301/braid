//! `braid hook` and `braid git-hook` as agents and git run them: whatever
//! the arguments or the daemon's answer, they print nothing and exit 0, and
//! an event braidd refused is kept locally.

#![allow(clippy::unwrap_used)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn hook(home: &Path, port: u16, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_braid"))
        .args(args)
        .env("HOME", home)
        .env("BRAID_HOME", home.join("braid"))
        .env("BRAID_PORT", port.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn bad_arguments_never_exit_2() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["hook"][..],
        &["hook", "claude-code", "extra", "--future-flag"],
        &["hook", "no-such-agent"],
        &["git-hook"],
        &["git-hook", "post-checkout", "--whatever"],
    ] {
        let out = hook(tmp.path(), 1, args, "{}");
        assert_eq!(out.status.code(), Some(0), "{args:?}");
        assert!(out.stdout.is_empty(), "{args:?} printed to stdout");
    }
}

#[test]
fn an_event_braidd_refuses_is_kept_locally() {
    let tmp = tempfile::tempdir().unwrap();
    let braid_home = tmp.path().join("braid");
    std::fs::create_dir_all(&braid_home).unwrap();
    std::fs::write(braid_home.join("token"), "stale").unwrap();
    // Something on the port that says 401, like a braidd with another token.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut conn, _) = listener.accept().unwrap();
        let mut buf = [0u8; 8192];
        let _ = conn.read(&mut buf);
        let _ = conn.write_all(
            b"HTTP/1.1 401 Unauthorized\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}",
        );
    });
    let payload = r#"{"session_id":"s-401","hook_event_name":"SessionStart","cwd":"/tmp","source":"startup","transcript_path":"/dev/null"}"#;
    let out = hook(tmp.path(), port, &["hook", "claude-code"], payload);
    server.join().unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert!(out.stdout.is_empty());
    let spool = std::fs::read_to_string(braid_home.join("spool").join("hooks.jsonl")).unwrap();
    assert!(spool.contains("s-401"), "refused event wasn't spooled");
}
