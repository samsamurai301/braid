//! `braid hook <agent>` and `braid git-hook <hook>`: what agents and git
//! run. Both print nothing and always exit 0: a hook must never block,
//! approve, deny or break anything. When braidd isn't running they do the
//! provenance work themselves (ADR-012): agent edits go straight into the
//! ledger and the event is spooled for braidd; commits are sealed here.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use braid_agents::Agent;
use braid_agents::capture::{Resolver, record};
use braid_git::Repo;
use braid_prov::Ledger;
use braid_prov::carry::{self, GitHook};

use crate::client::{Daemon, HookError};

/// Environment variables that say where the agent's terminal is.
const TERMINAL_ENV: [(&str, &str); 4] = [
    ("__CFBundleIdentifier", "X-Braid-Bundle-Id"),
    ("TERM_PROGRAM", "X-Braid-Term-Program"),
    ("TMUX", "X-Braid-Tmux"),
    ("TMUX_PANE", "X-Braid-Tmux-Pane"),
];

fn read_stdin(limit: usize) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    std::io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut buf)
        .ok()?;
    (buf.len() <= limit).then_some(buf)
}

/// `braid hook claude-code|codex`, with the payload on stdin.
pub fn agent(slug: &str) {
    let Some(agent) = Agent::from_slug(slug) else {
        return;
    };
    let Some(payload) = read_stdin(braid_agents::MAX_PAYLOAD) else {
        return;
    };
    let Ok(home) = braid_ws::braid_home() else {
        return;
    };
    let Ok(body) = String::from_utf8(payload) else {
        return;
    };
    let headers: Vec<(&str, String)> = TERMINAL_ENV
        .iter()
        .filter_map(|(var, header)| std::env::var(var).ok().map(|v| (*header, v)))
        .collect();
    let daemon = Daemon::new(&home);
    let path = format!("/hooks/{slug}");
    // braidd answers in well under a millisecond; waiting longer only holds
    // the agent up.
    match daemon.post_hook(&path, &body, &headers, Duration::from_millis(500)) {
        Ok((status, _)) if (200..300).contains(&status) => {}
        // Refused (a stale token, an older braidd, something else on the
        // port): braidd didn't take it, so keep it here.
        Ok(_) => offline(&home, agent, &body, &headers),
        // Sent but unanswered: braidd may well have it; don't record twice.
        Err(HookError::Failed(_)) => {}
        Err(HookError::Unreachable) => offline(&home, agent, &body, &headers),
    }
}

/// braidd is down: record the edits ourselves and spool the event.
fn offline(home: &Path, agent: Agent, body: &str, headers: &[(&str, String)]) {
    let Ok(event) = braid_agents::parse(agent, body.as_bytes()) else {
        return;
    };
    let mut edits_done = false;
    if !event.edits.is_empty()
        && let Ok(ledger) = Ledger::open_in(home)
    {
        edits_done = record(&ledger, &mut Resolver::default(), &event, None, None).is_ok();
    }
    let header = |name: &str| {
        headers
            .iter()
            .find(|(h, _)| *h == name)
            .map(|(_, v)| v.clone())
    };
    let terminal = serde_json::json!({
        "bundle_id": header("X-Braid-Bundle-Id"),
        "term_program": header("X-Braid-Term-Program"),
        "tmux_socket": header("X-Braid-Tmux").and_then(|t| t.split(',').next().map(str::to_string)),
        "tmux_pane": header("X-Braid-Tmux-Pane"),
    });
    let Ok(payload) = serde_json::from_str::<serde_json::Value>(body) else {
        return;
    };
    let line = serde_json::json!({
        "agent": agent.slug(),
        "at": braid_prov::ledger::now_ms(),
        "payload": payload,
        "terminal": terminal,
        "edits_done": edits_done,
    });
    let dir = home.join("spool");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(dir.join("hooks.jsonl")) {
        let _ = writeln!(f, "{line}");
    }
}

/// `braid git-hook post-commit|post-rewrite|post-merge [args]`.
pub fn git(name: &str, args: &[String]) {
    let stdin = if name == "post-rewrite" {
        read_stdin(16 << 20)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default()
    } else {
        String::new()
    };
    let Some(hook) = GitHook::from_args(name, args, &stdin) else {
        return;
    };
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    if let Err(e) = seal(&cwd, &hook) {
        eprintln!("braid: couldn't record provenance: {e}");
    }
}

fn seal(cwd: &Path, hook: &GitHook) -> anyhow::Result<()> {
    let home = braid_ws::braid_home()?;
    let daemon = Daemon::new(&home);
    let mut body = serde_json::to_value(hook)?;
    if let Some(obj) = body.as_object_mut() {
        obj.insert(
            "cwd".into(),
            serde_json::Value::String(cwd.display().to_string()),
        );
    }
    match daemon.post_hook(
        "/hooks/git",
        &body.to_string(),
        &[],
        Duration::from_secs(120),
    ) {
        Ok((200, _)) => return Ok(()),
        // braidd refused or failed: seal here (sealing twice is harmless).
        Ok((status, reply)) => eprintln!("braid: braidd answered {status} ({reply}); sealing here"),
        Err(HookError::Failed(e)) => anyhow::bail!("braidd didn't answer: {e}"),
        Err(HookError::Unreachable) => {}
    }
    let repo = Repo::open(cwd)?;
    let ledger = Ledger::open_in(&home)?;
    carry::handle(Some(&ledger), &repo, hook)?;
    Ok(())
}
