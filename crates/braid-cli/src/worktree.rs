//! `braid wt`: a worktree per task, from the command line, through the same
//! lifecycle the map uses (`braid_ws::worktree`).

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, anyhow, bail};
use braid_ws::worktree::{self, SetupRun, Worktree, WorktreeStatus};
use braid_ws::{MANIFEST_FILE, Manifest, Registry, find_manifest};
use clap::Subcommand;

#[derive(Subcommand)]
pub enum WtCommand {
    /// Create a worktree for a task on a new braid/<name> branch, and run the repo's setup
    New {
        /// The task's name, e.g. "fix cart totals"
        name: String,
        /// The repo, by its name in braid.toml (default: the repo you're in)
        #[arg(long)]
        repo: Option<String>,
        /// Start from this branch or commit (default: the repo's default branch)
        #[arg(long)]
        from: Option<String>,
        /// Check out this branch (feat, or origin/feat) instead of making braid/<name>
        #[arg(long, conflicts_with = "from")]
        branch: Option<String>,
        /// Don't run the repo's setup command
        #[arg(long)]
        no_setup: bool,
    },
    /// List worktrees and what changed in them
    #[command(alias = "ls")]
    List {
        /// Only this repo, by its name in braid.toml
        #[arg(long)]
        repo: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Keep a worktree on disk but take it off the map
    Park {
        name: String,
        #[arg(long)]
        repo: Option<String>,
    },
    /// Put a parked worktree back on the map
    Unpark {
        name: String,
        #[arg(long)]
        repo: Option<String>,
    },
    /// Run the repo's setup command in a worktree again
    Setup {
        name: String,
        #[arg(long)]
        repo: Option<String>,
    },
    /// Remove a worktree and the branch Braid made for it
    #[command(alias = "remove")]
    Rm {
        name: String,
        #[arg(long)]
        repo: Option<String>,
        /// Remove it even though uncommitted changes or commits would be lost
        #[arg(long)]
        force: bool,
    },
}

pub fn run(command: WtCommand) -> anyhow::Result<()> {
    match command {
        WtCommand::New {
            name,
            repo,
            from,
            branch,
            no_setup,
        } => {
            let t = target(repo.as_deref())?;
            let wt = match branch {
                Some(b) => worktree::check_out(&t.root, Some(&name), &b)?,
                None => worktree::create(&t.root, &name, from.as_deref())?,
            };
            created(&t, &wt, no_setup)
        }
        WtCommand::List { repo, json } => list(repo.as_deref(), json),
        WtCommand::Park { name, repo } => park(&name, repo.as_deref(), true),
        WtCommand::Unpark { name, repo } => park(&name, repo.as_deref(), false),
        WtCommand::Setup { name, repo } => setup(&name, repo.as_deref()),
        WtCommand::Rm { name, repo, force } => remove(&name, repo.as_deref(), force),
    }
}

/// A repo to work on.
#[derive(Debug, Clone)]
struct Target {
    /// The main checkout.
    root: PathBuf,
    /// Its name in braid.toml, or its folder name.
    label: String,
    setup: Option<String>,
}

fn created(t: &Target, wt: &Worktree, no_setup: bool) -> anyhow::Result<()> {
    let meta = wt.meta.as_ref();
    let branch = wt.branch.as_deref().unwrap_or("?");
    match meta.and_then(|m| m.branch.as_ref()) {
        Some(_) => println!(
            "Created {} on {branch}, from {}.",
            short(&wt.path),
            meta.and_then(|m| m.base.as_deref()).unwrap_or("?")
        ),
        None => println!("Checked out {branch} in {}.", short(&wt.path)),
    }
    if let Some(command) = t.setup.as_deref().filter(|_| !no_setup) {
        println!("Setting up: {command}");
        let run = setup_in(t, &wt.name, command)?;
        if !run.ok() {
            println!("{}", wt.path.display());
            bail!(
                "Setup failed ({}). Run `braid wt setup {}` to try again.",
                ended(&run),
                wt.name
            );
        }
    }
    // Last, alone, so `cd "$(braid wt new … | tail -1)"` works.
    println!("{}", wt.path.display());
    Ok(())
}

fn list(repo: Option<&str>, json: bool) -> anyhow::Result<()> {
    let cwd = cwd()?;
    let targets = if repo.is_some() || worktree::main_root(&cwd).is_ok() {
        vec![target(repo)?]
    } else {
        let all = known(&cwd)?;
        if all.is_empty() {
            bail!("Run this inside a repo or a Braid workspace, or name a repo with --repo.");
        }
        all
    };
    let mut rows = Vec::new();
    for t in &targets {
        match worktree::list(&t.root) {
            Ok(list) => {
                for wt in list {
                    let status = worktree::status(&wt).unwrap_or_default();
                    rows.push((t, wt, status));
                }
            }
            Err(err) => eprintln!("{}: {err}", t.label),
        }
    }
    if json {
        let out: Vec<serde_json::Value> = rows.iter().map(|(t, w, s)| to_json(t, w, s)).collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    for t in &targets {
        let mine: Vec<_> = rows
            .iter()
            .filter(|(rt, _, _)| rt.root == t.root)
            .map(|(_, w, s)| (w, s))
            .collect();
        let Some((main, _)) = mine.iter().find(|(w, _)| w.main) else {
            continue;
        };
        println!(
            "{}  {}  {}",
            t.label,
            main.path.display(),
            main.branch.as_deref().unwrap_or("detached")
        );
        let linked: Vec<_> = mine.iter().filter(|(w, _)| !w.main).collect();
        if linked.is_empty() {
            println!("  No worktrees. Start one with `braid wt new <task>`.");
            continue;
        }
        let name_w = linked.iter().map(|(w, _)| w.name.len()).max().unwrap_or(0);
        let branch_w = linked
            .iter()
            .map(|(w, _)| w.branch.as_deref().unwrap_or("detached").len())
            .max()
            .unwrap_or(0);
        for (w, s) in linked {
            println!(
                "  {:name_w$}  {:branch_w$}  {}",
                w.name,
                w.branch.as_deref().unwrap_or("detached"),
                describe(w, s)
            );
        }
    }
    Ok(())
}

fn park(name: &str, repo: Option<&str>, parked: bool) -> anyhow::Result<()> {
    let t = target(repo)?;
    let wt = worktree::set_parked(&t.root, name, parked)?;
    if parked {
        println!(
            "Parked {}. It stays on disk and leaves the map.",
            short(&wt.path)
        );
    } else {
        println!("{} is back on the map.", short(&wt.path));
    }
    Ok(())
}

fn setup(name: &str, repo: Option<&str>) -> anyhow::Result<()> {
    let t = target(repo)?;
    let Some(command) = t.setup.clone() else {
        bail!(
            "{} has no setup command. Add one to its repo entry in braid.toml, e.g. setup = \"pnpm install\".",
            t.label
        );
    };
    println!("Setting up: {command}");
    let run = setup_in(&t, name, &command)?;
    if !run.ok() {
        bail!("Setup failed ({}).", ended(&run));
    }
    println!("Setup finished.");
    Ok(())
}

fn remove(name: &str, repo: Option<&str>, force: bool) -> anyhow::Result<()> {
    let t = target(repo)?;
    match worktree::remove(&t.root, name, force) {
        Ok(r) => {
            let what = short(&r.path);
            match (r.deleted_branch, r.kept_branch) {
                (Some(b), _) => println!("Removed {what} and its branch {b}."),
                (None, Some(k)) => {
                    println!("Removed {what}. Kept the branch {k}: Braid didn't create it.")
                }
                (None, None) => println!("Removed {what}."),
            }
            Ok(())
        }
        Err(braid_ws::Error::WouldLoseWork { name, loss }) => {
            let mut msg = format!("{name} has {}.", loss.describe());
            for path in loss.uncommitted.iter().take(10) {
                msg.push_str(&format!("\n  {path}"));
            }
            if loss.uncommitted.len() > 10 {
                msg.push_str(&format!("\n  +{} more", loss.uncommitted.len() - 10));
            }
            msg.push_str("\nRemove it anyway, and lose them, with --force.");
            Err(anyhow!(msg))
        }
        Err(err @ braid_ws::Error::WorktreeLocked(_)) => {
            Err(anyhow!("{err} Remove it anyway with --force."))
        }
        Err(err) => Err(err.into()),
    }
}

/// Runs setup with its output on stderr, so stdout stays Braid's.
fn setup_in(t: &Target, name: &str, command: &str) -> anyhow::Result<SetupRun> {
    let out = Stdio::from(std::io::stderr());
    let err = Stdio::from(std::io::stderr());
    Ok(worktree::run_setup(&t.root, name, command, out, err)?)
}

/// The repo named with `--repo`, or the one holding the current folder.
fn target(repo: Option<&str>) -> anyhow::Result<Target> {
    let cwd = cwd()?;
    let known = known(&cwd)?;
    match repo {
        Some(name) => {
            let hits: Vec<&Target> = known.iter().filter(|t| t.label == name).collect();
            match hits.as_slice() {
                [one] => Ok((*one).clone()),
                [] if known.is_empty() => bail!(
                    "No Braid workspace here to find {name} in. Run this inside the repo, or run `braid init` first."
                ),
                [] => {
                    let names: Vec<&str> = known.iter().map(|t| t.label.as_str()).collect();
                    bail!(
                        "No repo named {name} in braid.toml. Repos: {}.",
                        names.join(", ")
                    )
                }
                _ => bail!(
                    "More than one workspace has a repo named {name}. Run this inside the one you mean."
                ),
            }
        }
        None => {
            let root = worktree::main_root(&cwd)
                .map_err(|_| anyhow!("Run this inside a repo, or name one with --repo."))?;
            let found = known.into_iter().find(|t| same_path(&t.root, &root));
            Ok(found.unwrap_or_else(|| Target {
                label: folder_name(&root),
                setup: None,
                root,
            }))
        }
    }
}

/// The repos of the workspace holding `cwd`; outside one, of every
/// workspace this machine knows.
fn known(cwd: &Path) -> anyhow::Result<Vec<Target>> {
    let manifests = match find_manifest(cwd) {
        Ok(path) => vec![(Manifest::load(&path)?, path)],
        Err(_) => {
            let home = braid_ws::braid_home()?;
            Registry::load(&home)?
                .workspaces
                .iter()
                .filter_map(|w| {
                    let path = w.root.join(MANIFEST_FILE);
                    Manifest::load(&path).ok().map(|m| (m, path))
                })
                .collect()
        }
    };
    let mut out = Vec::new();
    for (manifest, path) in &manifests {
        let dir = path.parent().unwrap_or(Path::new("."));
        for (_, repo) in manifest.repos() {
            let root = dir.join(&repo.path);
            out.push(Target {
                root: root.canonicalize().unwrap_or(root),
                label: repo.name.clone(),
                setup: repo.setup.clone(),
            });
        }
    }
    Ok(out)
}

fn describe(w: &Worktree, s: &WorktreeStatus) -> String {
    let mut parts = Vec::new();
    if w.parked() {
        parts.push("parked".to_string());
    }
    if w.missing {
        parts.push("folder gone".to_string());
    }
    if w.locked {
        parts.push("locked".to_string());
    }
    if let Some(run) = w.meta.as_ref().and_then(|m| m.setup.as_ref())
        && !run.ok()
    {
        parts.push(format!("setup failed ({})", ended(run)));
    }
    if s.changed > 0 {
        parts.push(format!("{} changed", s.changed));
    }
    let base = w.meta.as_ref().and_then(|m| m.base.as_deref());
    if let (Some((ahead, behind)), Some(base)) = (s.ahead_behind, base) {
        if ahead > 0 {
            parts.push(format!("{ahead} ahead of {base}"));
        }
        if behind > 0 {
            parts.push(format!("{behind} behind {base}"));
        }
    }
    if parts.is_empty() {
        parts.push("no changes".to_string());
    }
    parts.join(", ")
}

fn to_json(t: &Target, w: &Worktree, s: &WorktreeStatus) -> serde_json::Value {
    let meta = w.meta.as_ref();
    let setup = meta.and_then(|m| m.setup.as_ref());
    serde_json::json!({
        "repo": t.label,
        "name": w.name,
        "path": w.path.display().to_string(),
        "branch": w.branch,
        "head": w.head,
        "main": w.main,
        "parked": w.parked(),
        "locked": w.locked,
        "missing": w.missing,
        "id": meta.map(|m| m.id.as_str()),
        "base": meta.and_then(|m| m.base.as_deref()),
        "created": meta.map(|m| m.created).filter(|c| *c > 0),
        "setup": setup.map(|r| serde_json::json!({ "command": r.command, "code": r.code })),
        "changed": s.changed,
        "ahead": s.ahead_behind.map(|(a, _)| a),
        "behind": s.ahead_behind.map(|(_, b)| b),
    })
}

/// `web.worktrees/fix-cart` for Braid's own worktrees, else the full path.
fn short(path: &Path) -> String {
    match (path.parent().and_then(Path::file_name), path.file_name()) {
        (Some(parent), Some(name)) if parent.to_string_lossy().ends_with(".worktrees") => {
            format!("{}/{}", parent.to_string_lossy(), name.to_string_lossy())
        }
        _ => path.display().to_string(),
    }
}

fn ended(run: &SetupRun) -> String {
    match run.code {
        Some(code) => format!("exit {code}"),
        None => "it didn't finish".to_string(),
    }
}

fn cwd() -> anyhow::Result<PathBuf> {
    std::env::current_dir().context("can't read the current folder")
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}
