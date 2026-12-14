//! `braid open`, `braid stop` and `braid status`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, bail};
use braid_ws::{Manifest, Registry, find_manifest};

use crate::client::Daemon;

/// The workspace for the current folder, or the only registered one. With
/// none, or several and no way to choose, the app opens on its own: it
/// adds and switches workspaces itself.
fn current_workspace(home: &Path) -> anyhow::Result<Option<(String, String)>> {
    let cwd = std::env::current_dir().context("can't read the current folder")?;
    if let Ok(path) = find_manifest(&cwd) {
        let m = Manifest::load(&path)?;
        return Ok(Some((m.workspace.id, m.workspace.name)));
    }
    let registry = Registry::load(home)?;
    match registry.workspaces.as_slice() {
        [only] => {
            let m = Manifest::load(&only.root.join(braid_ws::MANIFEST_FILE))?;
            Ok(Some((m.workspace.id, m.workspace.name)))
        }
        _ => Ok(None),
    }
}

pub fn open(no_browser: bool) -> anyhow::Result<()> {
    let home = braid_ws::braid_home()?;
    let current = current_workspace(&home)?;
    let mut daemon = Daemon::new(&home);
    if !daemon.is_up() {
        start_daemon(&home, daemon.port)?;
        let started = Instant::now();
        let mut told = false;
        while !daemon.is_up() {
            if started.elapsed() > Duration::from_secs(120) {
                bail!(
                    "braidd didn't start within 2 minutes. See {}",
                    home.join("braidd.log").display()
                );
            }
            if !told && started.elapsed() > Duration::from_secs(1) {
                match &current {
                    Some((_, name)) => eprintln!("Indexing {name}…"),
                    None => eprintln!("Starting braidd…"),
                }
                told = true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        daemon.reload_token(&home);
    }
    daemon.post("/v1/reload")?;
    let code = daemon.post("/v1/code")?;
    let code = code["code"].as_str().context("braidd sent no code")?;
    let base = format!("http://127.0.0.1:{}/app/", daemon.port);
    let url = match &current {
        Some((id, _)) => format!("{base}#code={code}&ws={id}"),
        // The app opens the first workspace, or offers to add one.
        None => format!("{base}#code={code}"),
    };
    if no_browser {
        // The code works once, within a minute.
        println!("{url}");
        return Ok(());
    }
    open_url(&url)?;
    match &current {
        Some((_, name)) => println!("Opened {name} at {base}"),
        None => println!("Opened Braid at {base}. Add or pick a workspace there."),
    }
    Ok(())
}

pub fn stop() -> anyhow::Result<()> {
    let home = braid_ws::braid_home()?;
    let daemon = Daemon::new(&home);
    if !daemon.is_up() {
        println!("braidd isn't running.");
        return Ok(());
    }
    daemon.post("/v1/shutdown")?;
    println!("Stopped braidd.");
    Ok(())
}

pub fn status() -> anyhow::Result<()> {
    let home = braid_ws::braid_home()?;
    let daemon = Daemon::new(&home);
    if daemon.is_up() {
        let list = daemon.get("/v1/workspaces")?;
        for ws in list.as_array().into_iter().flatten() {
            print_workspace(ws);
        }
        return Ok(());
    }
    // No daemon: read the current workspace directly.
    let cwd = std::env::current_dir().context("can't read the current folder")?;
    let manifest = find_manifest(&cwd)?;
    let ws = braid_graph::Workspace::open(&manifest, &home)?;
    let g = ws.graph();
    let root = g.root().and_then(|r| g.node(r));
    let repos: Vec<serde_json::Value> = ws
        .repos()
        .into_iter()
        .map(|r| {
            let n = g.node(r.id);
            serde_json::json!({
                "name": r.name, "branch": r.branch, "sha": r.sha, "error": r.error,
                "files": n.map_or(0, |n| n.files), "changes": n.map_or(0, |n| n.changes),
            })
        })
        .collect();
    print_workspace(&serde_json::json!({
        "name": ws.name, "root": ws.root.display().to_string(),
        "files": root.map_or(0, |n| n.files), "changes": root.map_or(0, |n| n.changes),
        "repos": repos,
    }));
    println!("braidd isn't running. Start it with `braid open`.");
    Ok(())
}

fn print_workspace(ws: &serde_json::Value) {
    let repos = ws["repos"].as_array().cloned().unwrap_or_default();
    println!(
        "{}  {}  {} {} · {} files · {} lines changed in 24 h",
        ws["name"].as_str().unwrap_or("?"),
        ws["root"].as_str().unwrap_or(""),
        repos.len(),
        if repos.len() == 1 { "repo" } else { "repos" },
        thousands(ws["files"].as_u64().unwrap_or(0)),
        thousands(ws["changes"].as_u64().unwrap_or(0)),
    );
    let name_w = repos
        .iter()
        .filter_map(|r| r["name"].as_str())
        .map(str::len)
        .max()
        .unwrap_or(0);
    let branch_w = repos
        .iter()
        .filter_map(|r| r["branch"].as_str())
        .map(str::len)
        .max()
        .unwrap_or(0)
        .max(8);
    for r in repos {
        let name = r["name"].as_str().unwrap_or("?");
        if let Some(err) = r["error"].as_str() {
            println!("  {name:name_w$}  {err}");
            continue;
        }
        let branch = r["branch"].as_str().unwrap_or("detached");
        let sha = r["sha"].as_str().map_or("no commits".to_string(), |s| {
            s[..s.len().min(7)].to_string()
        });
        println!(
            "  {name:name_w$}  {branch:branch_w$}  {sha:10}  {:>7} files  {:>7} changed",
            thousands(r["files"].as_u64().unwrap_or(0)),
            thousands(r["changes"].as_u64().unwrap_or(0)),
        );
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn start_daemon(home: &Path, port: u16) -> anyhow::Result<()> {
    let exe = braidd_path()?;
    std::fs::create_dir_all(home)?;
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join("braidd.log"))?;
    let mut cmd = Command::new(&exe);
    cmd.arg("--port")
        .arg(port.to_string())
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(unix)]
    {
        // Its own process group, so closing this terminal doesn't stop it.
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .with_context(|| format!("can't start {}", exe.display()))?;
    Ok(())
}

/// `braidd` next to this binary, or on PATH.
fn braidd_path() -> anyhow::Result<PathBuf> {
    if let Ok(me) = std::env::current_exe() {
        let sibling = me.with_file_name("braidd");
        if sibling.is_file() {
            return Ok(sibling);
        }
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join("braidd"))
        .find(|p| p.is_file())
        .context("can't find braidd next to braid or on PATH")
}

fn open_url(url: &str) -> anyhow::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let status = Command::new(opener)
        .arg(url)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .with_context(|| format!("can't run {opener}"))?;
    if !status.success() {
        bail!(
            "{opener} couldn't open the browser. Run `braid open --no-browser` and open the link yourself."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_thousands() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1204), "1,204");
        assert_eq!(thousands(1234567), "1,234,567");
    }
}
