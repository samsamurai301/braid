//! `braid blame <file>`: who or what wrote each line, with the evidence
//! grade. Works without braidd.

use std::path::Path;

use anyhow::Context;
use braid_git::Repo;
use braid_prov::{Kind, Ledger, blame, counts};

pub fn run(file: &Path, rev: Option<&str>, json: bool) -> anyhow::Result<()> {
    let full = if file.is_absolute() {
        file.to_path_buf()
    } else {
        std::env::current_dir()?.join(file)
    };
    let dir = full
        .parent()
        .filter(|d| d.is_dir())
        .context("no such folder")?;
    let repo =
        Repo::open(dir).with_context(|| format!("{} is not in a git repo", full.display()))?;
    let root = repo
        .root()
        .canonicalize()
        .unwrap_or(repo.root().to_path_buf());
    let real = braid_agents::capture::canonical_file(&full);
    let rel = real
        .strip_prefix(&root)
        .with_context(|| format!("{} is outside {}", full.display(), root.display()))?
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect::<Vec<_>>()
        .join("/");
    let home = braid_ws::braid_home()?;
    let ledger = Ledger::open_in(&home).ok();
    let lines = blame(ledger.as_ref(), &repo, &rel, rev)?;
    let c = counts(&lines);

    if json {
        let out = serde_json::json!({ "path": rel, "counts": c, "lines": lines });
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }
    let total = c.total().max(1);
    let pct = |n: u64| (n * 100 + total / 2) / total;
    println!(
        "{rel}: {} of {} lines by agents ({}%), {} by agents then changed by a person, {} by people, {} unknown.",
        c.ai,
        c.total(),
        pct(c.ai),
        c.mixed,
        c.human,
        c.unknown
    );
    println!(
        "Grades: A captured from the agent's hook, C imported from another tool, U unknown (never counted as human)."
    );
    let width = lines.len().to_string().len();
    for l in &lines {
        let kind = match l.kind {
            Kind::Ai => "agent",
            Kind::Mixed => "mixed",
            Kind::Human => "person",
            Kind::Unknown => "unknown",
        };
        let who = match (&l.agent, &l.person) {
            (Some(a), _) if a.model.is_empty() || a.model == "unknown" => a.tool_name(),
            (Some(a), _) => format!("{} · {}", a.tool_name(), a.model),
            (None, Some(p)) => p.clone(),
            _ => String::new(),
        };
        let who: String = who.chars().take(32).collect();
        println!(
            "{:>width$}  {kind:<7} {}  {who:<32}  {}",
            l.line,
            l.grade.letter(),
            l.text
        );
    }
    Ok(())
}
