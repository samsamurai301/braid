//! `braid install` and `braid uninstall` (02-product.md: "shows every
//! config change before making it; uninstall restores the originals
//! exactly").
//!
//! What it touches:
//! - Claude Code's user settings (`~/.claude/settings.json`): hooks that
//!   run `braid hook claude-code`;
//! - Codex's user hooks (`~/.codex/hooks.json`): hooks that run
//!   `braid hook codex`;
//! - each workspace repo's `post-commit`, `post-rewrite` and `post-merge`
//!   git hooks: `braid git-hook`.
//!
//! The original bytes of every file go to `~/.braid/install/` first. A git
//! hook that already exists and isn't Braid's is never touched, nor is a
//! shared `core.hooksPath`; Braid prints the line to add instead.

use std::collections::BTreeMap;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use braid_git::Repo;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const CLAUDE_EVENTS: [(&str, bool); 10] = [
    ("SessionStart", false),
    ("UserPromptSubmit", false),
    ("PreToolUse", true),
    ("PostToolUse", true),
    ("PostToolUseFailure", true),
    ("PermissionRequest", true),
    ("PermissionDenied", true),
    ("Notification", false),
    ("Stop", false),
    ("SessionEnd", false),
];
const CODEX_EVENTS: [(&str, bool); 8] = [
    ("SessionStart", false),
    ("UserPromptSubmit", false),
    ("PreToolUse", true),
    ("PostToolUse", true),
    ("PermissionRequest", true),
    ("Stop", false),
    ("Interrupt", false),
    ("SessionEnd", false),
];
const GIT_HOOKS: [&str; 3] = ["post-commit", "post-rewrite", "post-merge"];
const GIT_MARKER: &str = "# Braid records who or what wrote each line.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    ClaudeCode,
    Codex,
    GitHook,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct InstallState {
    files: BTreeMap<PathBuf, Record>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Record {
    kind: Kind,
    /// Whether the file was there before Braid first touched it.
    existed: bool,
    /// File names inside the install folder.
    original: String,
    written: String,
}

/// One planned change.
struct Change {
    path: PathBuf,
    kind: Kind,
    /// The file's bytes before (None: it doesn't exist).
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    what: String,
}

struct Plan {
    changes: Vec<Change>,
    /// Things Braid won't do itself, with what to do instead.
    notes: Vec<String>,
}

fn home_dir() -> anyhow::Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

fn claude_settings() -> anyhow::Result<PathBuf> {
    Ok(match std::env::var_os("CLAUDE_CONFIG_DIR") {
        Some(d) => PathBuf::from(d).join("settings.json"),
        None => home_dir()?.join(".claude").join("settings.json"),
    })
}

fn codex_hooks() -> anyhow::Result<PathBuf> {
    Ok(match std::env::var_os("CODEX_HOME") {
        Some(d) => PathBuf::from(d).join("hooks.json"),
        None => home_dir()?.join(".codex").join("hooks.json"),
    })
}

fn shell_quote(p: &Path) -> String {
    let s = p.display().to_string();
    if s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b))
    {
        s
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

fn hook_command(exe: &Path, agent: &str) -> String {
    format!("{} hook {agent}", shell_quote(exe))
}

fn is_ours(command: &str, agent: &str) -> bool {
    command.contains("braid") && command.ends_with(&format!(" hook {agent}"))
}

/// Adds Braid's hook to every event; returns whether anything changed.
fn add_hooks(
    doc: &mut Value,
    events: &[(&str, bool)],
    matcher: &str,
    command: &str,
    agent: &str,
) -> bool {
    if !doc.is_object() {
        *doc = json!({});
    }
    let Some(root) = doc.as_object_mut() else {
        return false;
    };
    let hooks = root.entry("hooks").or_insert_with(|| json!({}));
    if !hooks.is_object() {
        *hooks = json!({});
    }
    let Some(hooks) = hooks.as_object_mut() else {
        return false;
    };
    let mut changed = false;
    for (event, takes_matcher) in events {
        let list = hooks.entry(*event).or_insert_with(|| json!([]));
        if !list.is_array() {
            *list = json!([]);
        }
        let Some(list) = list.as_array_mut() else {
            continue;
        };
        let present = list.iter().any(|entry| {
            entry["hooks"].as_array().is_some_and(|hs| {
                hs.iter()
                    .any(|h| h["command"].as_str().is_some_and(|c| is_ours(c, agent)))
            })
        });
        if present {
            continue;
        }
        let mut entry = json!({
            "hooks": [{ "type": "command", "command": command, "timeout": 5 }]
        });
        if *takes_matcher {
            entry["matcher"] = Value::String(matcher.to_string());
        }
        list.push(entry);
        changed = true;
    }
    changed
}

/// Takes Braid's hooks out again, leaving everything else as it was.
fn remove_hooks(doc: &mut Value, agent: &str) -> bool {
    let Some(hooks) = doc.get_mut("hooks").and_then(|h| h.as_object_mut()) else {
        return false;
    };
    let mut changed = false;
    for list in hooks.values_mut() {
        let Some(list) = list.as_array_mut() else {
            continue;
        };
        for entry in list.iter_mut() {
            if let Some(hs) = entry.get_mut("hooks").and_then(|h| h.as_array_mut()) {
                let before = hs.len();
                hs.retain(|h| !h["command"].as_str().is_some_and(|c| is_ours(c, agent)));
                changed |= hs.len() != before;
            }
        }
        list.retain(|entry| entry["hooks"].as_array().is_none_or(|hs| !hs.is_empty()));
    }
    hooks.retain(|_, list| list.as_array().is_none_or(|l| !l.is_empty()));
    if hooks.is_empty()
        && let Some(root) = doc.as_object_mut()
    {
        root.remove("hooks");
    }
    changed
}

fn to_bytes(doc: &Value) -> Vec<u8> {
    let mut s = serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s.into_bytes()
}

fn json_change(
    path: PathBuf,
    kind: Kind,
    events: &[(&str, bool)],
    matcher: &str,
    exe: &Path,
    agent: &str,
    name: &str,
) -> anyhow::Result<Option<Change>> {
    let before = std::fs::read(&path).ok();
    let mut doc: Value = match &before {
        Some(b) if !b.iter().all(u8::is_ascii_whitespace) => serde_json::from_slice(b)
            .with_context(|| format!("{} isn't valid JSON; fix it first", path.display()))?,
        _ => json!({}),
    };
    let command = hook_command(exe, agent);
    if !add_hooks(&mut doc, events, matcher, &command, agent) {
        return Ok(None);
    }
    let names: Vec<&str> = events.iter().map(|(e, _)| *e).collect();
    Ok(Some(Change {
        what: format!(
            "{}: add hooks for {} that run `{command}`",
            name,
            names.join(", ")
        ),
        path,
        kind,
        before,
        after: to_bytes(&doc),
    }))
}

fn git_script(exe: &Path, hook: &str) -> String {
    format!(
        "#!/bin/sh\n{GIT_MARKER} `braid uninstall` removes this file.\nexec {} git-hook {hook} \"$@\"\n",
        shell_quote(exe)
    )
}

/// The repos of the workspace around the current folder (or the only one).
fn workspace_repos() -> anyhow::Result<Vec<(String, PathBuf)>> {
    let home = braid_ws::braid_home()?;
    let cwd = std::env::current_dir()?;
    let manifest = match braid_ws::find_manifest(&cwd) {
        Ok(p) => Some(p),
        Err(_) => {
            let reg = braid_ws::Registry::load(&home)?;
            match reg.workspaces.as_slice() {
                [only] => Some(only.root.join(braid_ws::MANIFEST_FILE)),
                _ => None,
            }
        }
    };
    let Some(manifest) = manifest else {
        return Ok(Vec::new());
    };
    let m = braid_ws::Manifest::load(&manifest)?;
    let root = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
    Ok(m.groups
        .iter()
        .flat_map(|g| g.repos.iter())
        .map(|r| {
            let path = if r.path == "." {
                root.clone()
            } else {
                root.join(&r.path)
            };
            (r.name.clone(), path)
        })
        .collect())
}

fn plan(exe: &Path) -> anyhow::Result<Plan> {
    let mut changes = Vec::new();
    let mut notes = Vec::new();
    changes.extend(json_change(
        claude_settings()?,
        Kind::ClaudeCode,
        &CLAUDE_EVENTS,
        "*",
        exe,
        "claude-code",
        "Claude Code",
    )?);
    if let Some(c) = json_change(
        codex_hooks()?,
        Kind::Codex,
        &CODEX_EVENTS,
        ".*",
        exe,
        "codex",
        "Codex",
    )? {
        notes.push(
            "Codex runs new hooks only after you trust them: open Codex and run /hooks.".into(),
        );
        changes.push(c);
    }
    for (name, path) in workspace_repos()? {
        let Ok(repo) = Repo::open(&path) else {
            notes.push(format!(
                "{name}: not a git repo at {}; skipped.",
                path.display()
            ));
            continue;
        };
        if let Some(hp) = repo.config("core.hooksPath")? {
            notes.push(format!(
                "{name}: git hooks live in core.hooksPath ({hp}), which may be shared or tracked. \
                 Add `braid git-hook <hook> \"$@\"` to its post-commit, post-rewrite and post-merge yourself."
            ));
            continue;
        }
        let dir = repo.hooks_dir()?;
        for hook in GIT_HOOKS {
            let path = dir.join(hook);
            let script = git_script(exe, hook);
            match std::fs::read(&path) {
                Ok(existing) if String::from_utf8_lossy(&existing).contains(GIT_MARKER) => {
                    if existing != script.as_bytes() {
                        changes.push(Change {
                            what: format!("{name}: update the {hook} git hook"),
                            path,
                            kind: Kind::GitHook,
                            before: Some(existing),
                            after: script.into_bytes(),
                        });
                    }
                }
                Ok(_) => notes.push(format!(
                    "{name}: {hook} already exists and isn't Braid's; add this line to {}: {} git-hook {hook} \"$@\"",
                    path.display(),
                    shell_quote(exe)
                )),
                Err(_) => changes.push(Change {
                    what: format!("{name}: add the {hook} git hook, which runs `braid git-hook {hook}`"),
                    path,
                    kind: Kind::GitHook,
                    before: None,
                    after: script.into_bytes(),
                }),
            }
        }
    }
    Ok(Plan { changes, notes })
}

/// The braid binary as hooks should call it.
fn exe() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .unwrap_or_else(|| PathBuf::from("braid"))
}

fn install_dir() -> anyhow::Result<PathBuf> {
    Ok(braid_ws::braid_home()?.join("install"))
}

fn load_state(dir: &Path) -> InstallState {
    std::fs::read(dir.join("state.json"))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn save_state(dir: &Path, state: &InstallState) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("state.json"), serde_json::to_vec_pretty(state)?)?;
    Ok(())
}

fn file_id(path: &Path) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.display().to_string().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn write_file(path: &Path, bytes: &[u8], executable: bool) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("braid-tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn confirm(question: &str, yes: bool) -> anyhow::Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("Run again with --yes to make these changes, or --dry-run to only see them.");
    }
    print!("{question} [y/N] ");
    std::io::stdout().flush()?;
    let mut answer = String::new();
    std::io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "Yes"))
}

pub fn install(dry_run: bool, yes: bool) -> anyhow::Result<()> {
    let exe = exe();
    let plan = plan(&exe)?;
    if plan.changes.is_empty() {
        println!("Braid's hooks are already installed.");
    } else {
        println!("braid install will make these changes:\n");
        for c in &plan.changes {
            let state = if c.before.is_some() {
                ""
            } else {
                " (new file)"
            };
            println!("  {}{state}\n    {}", c.path.display(), c.what);
        }
        println!(
            "\nThe original files are kept in {}; `braid uninstall` puts them back.",
            install_dir()?.display()
        );
    }
    for n in &plan.notes {
        println!("\nNote: {n}");
    }
    if dry_run || plan.changes.is_empty() {
        return Ok(());
    }
    println!();
    if !confirm("Make these changes?", yes)? {
        println!("Nothing changed.");
        return Ok(());
    }
    let dir = install_dir()?;
    std::fs::create_dir_all(&dir)?;
    let mut state = load_state(&dir);
    for c in &plan.changes {
        let id = file_id(&c.path);
        let original = format!("{id}.orig");
        let written = format!("{id}.written");
        if !state.files.contains_key(&c.path) {
            // First touch: keep the original bytes as they are.
            if let Some(b) = &c.before {
                std::fs::write(dir.join(&original), b)?;
            }
            state.files.insert(
                c.path.clone(),
                Record {
                    kind: c.kind,
                    existed: c.before.is_some(),
                    original: original.clone(),
                    written: written.clone(),
                },
            );
        }
        write_file(&c.path, &c.after, c.kind == Kind::GitHook)?;
        std::fs::write(dir.join(&written), &c.after)?;
        save_state(&dir, &state)?;
    }
    println!("Done. {} files changed.", plan.changes.len());
    Ok(())
}

pub fn uninstall(dry_run: bool, yes: bool) -> anyhow::Result<()> {
    let dir = install_dir()?;
    let state = load_state(&dir);
    if state.files.is_empty() {
        println!("Nothing to undo: braid install hasn't changed anything here.");
        return Ok(());
    }
    println!("braid uninstall will undo these changes:\n");
    let mut steps: Vec<(PathBuf, &Record, Step)> = Vec::new();
    for (path, rec) in &state.files {
        let now = std::fs::read(path).ok();
        let written = std::fs::read(dir.join(&rec.written)).ok();
        let step = match (&now, &written) {
            (None, _) => Step::Gone,
            (Some(n), Some(w)) if n == w => {
                if rec.existed {
                    Step::Restore
                } else {
                    Step::Delete
                }
            }
            (Some(_), _) if rec.kind == Kind::GitHook => Step::Leave,
            (Some(_), _) => Step::Strip,
        };
        let what = match step {
            Step::Gone => "already gone; nothing to do",
            Step::Restore => "put the original back, byte for byte",
            Step::Delete => "delete it (it didn't exist before)",
            Step::Strip => "changed since; remove only Braid's hooks and keep the rest",
            Step::Leave => "changed since; left as it is",
        };
        println!("  {}\n    {what}", path.display());
        steps.push((path.clone(), rec, step));
    }
    if dry_run {
        return Ok(());
    }
    println!();
    if !confirm("Undo these changes?", yes)? {
        println!("Nothing changed.");
        return Ok(());
    }
    for (path, rec, step) in steps {
        match step {
            Step::Restore => {
                let orig = std::fs::read(dir.join(&rec.original))
                    .with_context(|| format!("the original of {} is missing", path.display()))?;
                write_file(&path, &orig, rec.kind == Kind::GitHook)?;
            }
            Step::Delete => std::fs::remove_file(&path)?,
            Step::Strip => {
                let bytes = std::fs::read(&path)?;
                if let Ok(mut doc) = serde_json::from_slice::<Value>(&bytes) {
                    let agent = if rec.kind == Kind::Codex {
                        "codex"
                    } else {
                        "claude-code"
                    };
                    if remove_hooks(&mut doc, agent) {
                        write_file(&path, &to_bytes(&doc), false)?;
                    }
                }
            }
            Step::Gone | Step::Leave => {}
        }
        let _ = std::fs::remove_file(dir.join(&rec.original));
        let _ = std::fs::remove_file(dir.join(&rec.written));
    }
    std::fs::remove_file(dir.join("state.json"))?;
    println!("Done.");
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Gone,
    Restore,
    Delete,
    Strip,
    Leave,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_once_and_removes_only_its_own() {
        let mut doc = json!({
            "model": "opus",
            "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "say done" } ] } ] }
        });
        let cmd = hook_command(Path::new("/usr/local/bin/braid"), "claude-code");
        assert!(add_hooks(
            &mut doc,
            &CLAUDE_EVENTS,
            "*",
            &cmd,
            "claude-code"
        ));
        assert!(!add_hooks(
            &mut doc,
            &CLAUDE_EVENTS,
            "*",
            &cmd,
            "claude-code"
        ));
        assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(doc["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert!(doc["hooks"]["Stop"][1].get("matcher").is_none());
        assert!(remove_hooks(&mut doc, "claude-code"));
        assert_eq!(
            doc,
            json!({
                "model": "opus",
                "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "say done" } ] } ] }
            })
        );
    }

    #[test]
    fn quotes_paths_for_the_shell() {
        assert_eq!(shell_quote(Path::new("/usr/bin/braid")), "/usr/bin/braid");
        assert_eq!(
            shell_quote(Path::new("/Applications/My Braid.app/braid")),
            "'/Applications/My Braid.app/braid'"
        );
        assert!(is_ours("'/x y/braid' hook codex", "codex"));
        assert!(!is_ours("other hook codex", "codex"));
    }
}
