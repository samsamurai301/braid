//! Running git for writes: output line by line as it arrives, cancel, and
//! the exit code as data, since a merge that stops on conflicts hasn't
//! failed. Reads keep using the simpler runners in `lib.rs`.

use std::io::{Read, Write};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::{Error, Repo, Result};

/// Where a running command's output goes, and how to stop it.
#[derive(Clone, Copy, Default)]
pub struct Live<'a> {
    /// Called with every line (or `\r`-terminated progress update) from
    /// stdout and stderr, as it arrives.
    pub line: Option<&'a (dyn Fn(&str) + Sync)>,
    /// Set to stop the command: it's asked to end, so git takes its locks
    /// away, and killed when it hasn't after [`GRACE`].
    pub cancel: Option<&'a AtomicBool>,
}

/// How long a cancelled command has to clean up after itself.
pub const GRACE: Duration = Duration::from_secs(3);

impl Live<'_> {
    /// No output, no cancel.
    pub fn quiet() -> Live<'static> {
        Live::default()
    }
}

/// What a finished command left behind.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Output {
    pub code: i32,
    pub stdout: Vec<u8>,
    /// stdout and stderr together, in arrival order per stream, with
    /// progress updates collapsed to their last state.
    pub text: String,
    pub cancelled: bool,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0 && !self.cancelled
    }

    /// stdout, trimmed.
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.stdout).trim().to_string()
    }

    /// Turns a non-zero exit into an error that carries git's words.
    pub fn check(self, repo: &Repo, args: &[&str]) -> Result<Output> {
        if self.ok() {
            Ok(self)
        } else if self.cancelled {
            Err(Error::Cancelled)
        } else {
            Err(Error::Failed {
                repo: repo.root().to_path_buf(),
                args: args.join(" "),
                stderr: self.text.trim().to_string(),
            })
        }
    }
}

/// Extra settings for one command.
#[derive(Clone, Copy, Default)]
pub struct Exec<'a> {
    pub input: Option<&'a [u8]>,
    pub env: &'a [(&'a str, &'a str)],
    pub live: Live<'a>,
}

impl Repo {
    /// Runs git with live output and cancel. A non-zero exit is returned as
    /// data, not an error; use [`Output::check`] where it is one.
    pub fn exec(&self, args: &[&str], opts: Exec<'_>) -> Result<Output> {
        exec_command(self.command(args), opts)
    }

    /// [`Repo::exec`] with no extras, where a non-zero exit is an error.
    pub fn exec_checked(&self, args: &[&str], live: Live<'_>) -> Result<Output> {
        self.exec(
            args,
            Exec {
                live,
                ..Exec::default()
            },
        )?
        .check(self, args)
    }
}

/// Runs any program in `dir` the way [`Repo::exec`] runs git: output line
/// by line as it arrives, cancel that kills its whole process group, and the
/// exit code as data. For the tools around git: `gh`, `glab`, agent CLIs,
/// the person's own commands.
pub fn run_program(
    program: &str,
    args: &[&str],
    dir: &std::path::Path,
    opts: Exec<'_>,
) -> Result<Output> {
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    exec_command(cmd, opts)
}

fn exec_command(mut cmd: std::process::Command, opts: Exec<'_>) -> Result<Output> {
    for (k, v) in opts.env {
        cmd.env(k, v);
    }
    if opts.input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    // Its own process group, so cancel stops hooks, ssh and anything
    // else git started, which would otherwise hold the pipes open.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().map_err(Error::Spawn)?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut cancelled: Option<Instant> = None;
    let (out, err_text, out_text) = std::thread::scope(|s| {
        let writer = stdin.map(|mut w| {
            let input = opts.input.unwrap_or_default();
            s.spawn(move || {
                let _ = w.write_all(input);
            })
        });
        let line = opts.live.line;
        let out_reader = s.spawn(move || {
            let mut all = Vec::new();
            let mut text = String::new();
            if let Some(mut r) = stdout {
                pump(
                    &mut r,
                    &mut |chunk| all.extend_from_slice(chunk),
                    line,
                    &mut text,
                );
            }
            (all, text)
        });
        let err_reader = s.spawn(move || {
            let mut text = String::new();
            if let Some(mut r) = stderr {
                pump(&mut r, &mut |_| {}, line, &mut text);
            }
            text
        });
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if cancelled.is_none() && opts.live.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                cancelled = Some(Instant::now());
                signal_group(pid, "TERM");
            }
            if cancelled.is_some_and(|since| since.elapsed() > GRACE) {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        if cancelled.is_some() {
            // Whatever is left of it, git or something it started, holds the
            // pipes open.
            signal_group(pid, "KILL");
            let _ = child.kill();
        }
        if let Some(w) = writer {
            let _ = w.join();
        }
        let (out, out_text) = out_reader.join().unwrap_or_default();
        let err_text = err_reader.join().unwrap_or_default();
        (out, err_text, out_text)
    });
    let status = child.wait().map_err(Error::Spawn)?;
    let mut text = err_text;
    if !out_text.is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&out_text);
    }
    Ok(Output {
        code: status.code().unwrap_or(-1),
        stdout: out,
        text,
        cancelled: cancelled.is_some(),
    })
}

/// Sends a signal to every process in the group led by `pid`.
fn signal_group(pid: u32, signal: &str) {
    #[cfg(unix)]
    {
        let _ = std::process::Command::new("kill")
            .args([&format!("-{signal}"), "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(not(unix))]
    let _ = (pid, signal);
}

/// Reads `r` to the end, handing raw bytes to `raw` and complete lines
/// (ended by `\n` or `\r`) to `line`, and keeping a readable transcript in
/// `text` where a `\r` update replaces the line before it.
fn pump(
    r: &mut impl Read,
    raw: &mut dyn FnMut(&[u8]),
    line: Option<&(dyn Fn(&str) + Sync)>,
    text: &mut String,
) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    let mut last_was_cr = false;
    loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        raw(&buf[..n]);
        for &b in &buf[..n] {
            if b == b'\n' && pending.is_empty() && last_was_cr {
                // `\r\n` ends one line, not two.
                last_was_cr = false;
                continue;
            }
            if b == b'\n' || b == b'\r' {
                let s = String::from_utf8_lossy(&pending).into_owned();
                if let Some(f) = line {
                    f(&s);
                }
                if last_was_cr {
                    // Replace the previous progress line.
                    let cut = text.trim_end_matches('\n').rfind('\n').map_or(0, |i| i + 1);
                    text.truncate(cut);
                }
                text.push_str(&s);
                text.push('\n');
                last_was_cr = b == b'\r';
                pending.clear();
            } else {
                pending.push(b);
            }
        }
    }
    if !pending.is_empty() {
        let s = String::from_utf8_lossy(&pending).into_owned();
        if let Some(f) = line {
            f(&s);
        }
        text.push_str(&s);
        text.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_program_runs_with_input_env_and_exit_code() {
        let dir = std::env::temp_dir();
        let out = run_program(
            "sh",
            &["-c", "read x; echo \"$x $GREETING\"; exit 3"],
            &dir,
            Exec {
                input: Some(b"hello\n"),
                env: &[("GREETING", "world")],
                ..Exec::default()
            },
        )
        .unwrap();
        assert_eq!(out.code, 3);
        assert_eq!(out.out(), "hello world");
    }

    #[test]
    fn progress_updates_collapse_to_their_last_state() {
        let mut text = String::new();
        let seen = std::sync::Mutex::new(Vec::new());
        let f = |s: &str| seen.lock().map(|mut v| v.push(s.to_string())).unwrap_or(());
        let mut input: &[u8] = b"Counting: 10%\rCounting: 50%\rCounting: 100%, done.\r\nok\n";
        pump(&mut input, &mut |_| {}, Some(&f), &mut text);
        assert_eq!(text, "Counting: 100%, done.\nok\n");
        assert_eq!(seen.lock().map(|v| v.len()).unwrap_or(0), 4);
    }
}
