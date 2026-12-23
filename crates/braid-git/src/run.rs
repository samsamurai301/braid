//! Running git for writes: output line by line as it arrives, cancel, and
//! the exit code as data, since a merge that stops on conflicts hasn't
//! failed. Reads keep using the simpler runners in `lib.rs`.

use std::cell::RefCell;
use std::io::{Read, Write};
use std::process::Stdio;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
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

type Seen = Rc<dyn Fn(&str)>;

thread_local! {
    /// Who hears about the commands this thread runs.
    static SEEN: RefCell<Option<Seen>> = const { RefCell::new(None) };
}

/// Runs `f`, telling `seen` each command that changes something just before
/// it starts, written as a person would type it. Reads aren't told. A write
/// runs its commands on one thread, so this needs no help from the
/// functions in between.
pub fn watch_commands<T>(seen: impl Fn(&str) + 'static, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Seen>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            SEEN.with(|s| *s.borrow_mut() = before);
        }
    }
    let _restore = Restore(SEEN.with(|s| s.borrow_mut().replace(Rc::new(seen))));
    f()
}

/// Tells whoever is watching that a command is about to run. Files Braid
/// writes or deletes itself are told as `edit` and `rm`.
pub fn note(program: &str, args: &[&str]) {
    if let Some(seen) = SEEN.with(|s| s.borrow().clone()) {
        seen(&command_line(program, args));
    }
}

/// Longer arguments (a pull request's text) and lists of paths are cut.
const ARG_MAX: usize = 200;
const LINE_MAX: usize = 2000;

fn command_line(program: &str, args: &[&str]) -> String {
    let name = std::path::Path::new(program)
        .file_name()
        .map_or(program.into(), |n| n.to_string_lossy());
    // `sh -c` is how Braid runs a command the person wrote: show theirs.
    if let ("sh", ["-c", script]) = (name.as_ref(), args) {
        return redact(script);
    }
    let mut out = name.into_owned();
    for (i, a) in args.iter().enumerate() {
        if out.len() > LINE_MAX {
            out.push_str(&format!(" … and {} more", args.len() - i));
            break;
        }
        out.push(' ');
        out.push_str(&quoted(&redact(a)));
    }
    out
}

fn quoted(arg: &str) -> String {
    let short = match arg.char_indices().nth(ARG_MAX) {
        Some((cut, _)) => format!("{}…", &arg[..cut]),
        None => arg.to_string(),
    };
    let plain = |c: char| c.is_alphanumeric() || "-_./:=@%+,^~{}…".contains(c);
    if !short.is_empty() && short.chars().all(plain) {
        short
    } else {
        format!("'{}'", short.replace('\'', "'\\''"))
    }
}

/// `text` with the password of every `scheme://user:password@host` hidden.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find("://") {
        let (before, after) = rest.split_at(i + 3);
        out.push_str(before);
        let end = after
            .find(|c: char| c == '/' || c.is_whitespace() || c == '\'' || c == '"')
            .unwrap_or(after.len());
        rest = match after[..end].rfind('@') {
            Some(at) => {
                match after[..at].split_once(':') {
                    Some((user, _)) => out.push_str(&format!("{user}:***")),
                    // A lone token, as `https://<token>@host` takes one.
                    None if before.ends_with("http://") || before.ends_with("https://") => {
                        out.push_str("***");
                    }
                    None => out.push_str(&after[..at]),
                }
                &after[at..]
            }
            None => after,
        };
    }
    out.push_str(rest);
    out
}

impl Repo {
    /// A short write with nothing to say while it runs.
    pub(crate) fn run_noted(&self, args: &[&str]) -> Result<Vec<u8>> {
        note("git", args);
        self.run(args)
    }

    /// Runs git with live output and cancel. A non-zero exit is returned as
    /// data, not an error; use [`Output::check`] where it is one.
    pub fn exec(&self, args: &[&str], opts: Exec<'_>) -> Result<Output> {
        note("git", args);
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
    note(program, args);
    let mut cmd = std::process::Command::new(program);
    cmd.args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    exec_command(cmd, opts)
}

/// How often a running command is checked for a cancel.
const CHECK: Duration = Duration::from_millis(25);

pub(crate) fn exec_command(mut cmd: std::process::Command, opts: Exec<'_>) -> Result<Output> {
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
        // Each reader hangs up when git closes its end, which it does when
        // it's done: waiting for that is quicker than asking every so often.
        let (still_open, closed) = std::sync::mpsc::channel::<()>();
        let also_open = still_open.clone();
        let out_reader = s.spawn(move || {
            let _open = still_open;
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
            let _open = also_open;
            let mut text = String::new();
            if let Some(mut r) = stderr {
                pump(&mut r, &mut |_| {}, line, &mut text);
            }
            text
        });
        let mut pause = Duration::from_micros(200);
        loop {
            if closed.recv_timeout(CHECK) == Err(RecvTimeoutError::Disconnected) {
                std::thread::sleep(pause);
                pause = (pause * 2).min(CHECK);
            }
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
    fn commands_are_told_as_a_person_would_type_them() {
        assert_eq!(
            command_line("git", &["commit", "-m", "fix it", "--", "src/a b.ts"]),
            "git commit -m 'fix it' -- 'src/a b.ts'"
        );
        assert_eq!(command_line("git", &["tag", "it's"]), "git tag 'it'\\''s'");
        assert_eq!(command_line("/opt/bin/gh", &["pr", "list"]), "gh pr list");
        assert_eq!(
            command_line("sh", &["-c", "pnpm i && make"]),
            "pnpm i && make"
        );
        let many: Vec<&str> = std::iter::repeat_n("src/some/long/file/name.ts", 500).collect();
        let line = command_line("git", &many);
        assert!(line.len() < LINE_MAX + 100, "{}", line.len());
        assert!(line.ends_with(" more"), "{line}");
    }

    #[test]
    fn passwords_in_urls_are_hidden() {
        assert_eq!(
            redact("clone https://sam:s3cret@x.dev/a.git into b"),
            "clone https://sam:***@x.dev/a.git into b"
        );
        assert_eq!(
            redact("https://ghp_abc@github.com/a"),
            "https://***@github.com/a"
        );
        assert_eq!(redact("ssh://git@host/a"), "ssh://git@host/a");
        assert_eq!(
            redact("https://x.dev/@scope/a:b"),
            "https://x.dev/@scope/a:b"
        );
        assert_eq!(redact("git@github.com:a/b.git"), "git@github.com:a/b.git");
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
