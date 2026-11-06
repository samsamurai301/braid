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

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Record {
    kind: Kind,
    /// Whether the file was there before Braid first touched it.
    existed: bool,
    /// File names inside the install folder.
    original: String,
    written: String,
    /// Someone else changed the file between two installs, so the original
    /// is no longer what to go back to: uninstall only takes Braid's hooks
    /// out.
    #[serde(default)]
    edited: bool,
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
    /// Files Braid can't read or write, left as they are.
    problems: Vec<String>,
}

/// A file's bytes, or None when there is no file. Any other error (a file
/// Braid may not read, say) stays an error: taking it for a missing file
/// would overwrite it with no backup.
fn read_existing(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Reads a file Braid is about to change: None when it doesn't exist, Err
/// with the reason when Braid can't read it or may not write it.
fn read_for_change(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let bytes = read_existing(path).map_err(|e| format!("can't read it ({e})"))?;
    if bytes.is_some() {
        // Replacing a file only needs its folder to be writable, so ask about
        // the file itself: one the user can't write (owned by root, say)
        // stays as it is.
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .map_err(|e| format!("can't write it ({e})"))?;
    }
    Ok(bytes)
}

fn left_alone(path: &Path, why: &str) -> String {
    format!("{}: {why}; left as it is.", path.display())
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

#[allow(clippy::too_many_arguments)]
fn json_change(
    plan: &mut Plan,
    path: PathBuf,
    kind: Kind,
    events: &[(&str, bool)],
    matcher: &str,
    exe: &Path,
    agent: &str,
    name: &str,
) -> anyhow::Result<Option<Change>> {
    let before = match read_for_change(&path) {
        Ok(b) => b,
        Err(why) => {
            plan.problems.push(left_alone(&path, &why));
            return Ok(None);
        }
    };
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
    let mut plan = Plan {
        changes: Vec::new(),
        notes: Vec::new(),
        problems: Vec::new(),
    };
    if let Some(c) = json_change(
        &mut plan,
        claude_settings()?,
        Kind::ClaudeCode,
        &CLAUDE_EVENTS,
        "*",
        exe,
        "claude-code",
        "Claude Code",
    )? {
        plan.changes.push(c);
    }
    if let Some(c) = json_change(
        &mut plan,
        codex_hooks()?,
        Kind::Codex,
        &CODEX_EVENTS,
        ".*",
        exe,
        "codex",
        "Codex",
    )? {
        plan.notes.push(
            "Codex runs new hooks only after you trust them: open Codex and run /hooks.".into(),
        );
        plan.changes.push(c);
    }
    for (name, path) in workspace_repos()? {
        let Ok(repo) = Repo::open(&path) else {
            plan.notes.push(format!(
                "{name}: not a git repo at {}; skipped.",
                path.display()
            ));
            continue;
        };
        if let Some(hp) = repo.config("core.hooksPath")? {
            plan.notes.push(format!(
                "{name}: git hooks live in core.hooksPath ({hp}), which may be shared or tracked. \
                 Add `braid git-hook <hook> \"$@\"` to its post-commit, post-rewrite and post-merge yourself."
            ));
            continue;
        }
        let dir = repo.hooks_dir()?;
        for hook in GIT_HOOKS {
            let path = dir.join(hook);
            let script = git_script(exe, hook);
            match read_for_change(&path) {
                Ok(Some(existing)) if String::from_utf8_lossy(&existing).contains(GIT_MARKER) => {
                    if existing != script.as_bytes() {
                        plan.changes.push(Change {
                            what: format!("{name}: update the {hook} git hook"),
                            path,
                            kind: Kind::GitHook,
                            before: Some(existing),
                            after: script.into_bytes(),
                        });
                    }
                }
                Ok(Some(_)) => plan.notes.push(format!(
                    "{name}: {hook} already exists and isn't Braid's; add this line to {}: {} git-hook {hook} \"$@\"",
                    path.display(),
                    shell_quote(exe)
                )),
                Err(why) => plan.problems.push(left_alone(&path, &why)),
                Ok(None) => plan.changes.push(Change {
                    what: format!("{name}: add the {hook} git hook, which runs `braid git-hook {hook}`"),
                    path,
                    kind: Kind::GitHook,
                    before: None,
                    after: script.into_bytes(),
                }),
            }
        }
    }
    Ok(plan)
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

const STATE_FILE: &str = "state.json";

/// What earlier installs changed. No file means nothing; a file Braid can't
/// read or parse stops everything, because without it Braid can't tell its
/// backups from nothing and would overwrite them.
fn load_state(dir: &Path) -> anyhow::Result<InstallState> {
    let path = dir.join(STATE_FILE);
    let damaged = |why: String| {
        anyhow::anyhow!(
            "{} {why}. It records which files braid install changed and where their \
             originals are kept ({}), so nothing was changed. Fix or restore it and try again.",
            path.display(),
            dir.display()
        )
    };
    match read_existing(&path) {
        Ok(None) => Ok(InstallState::default()),
        Ok(Some(b)) => serde_json::from_slice(&b).map_err(|e| damaged(format!("is damaged ({e})"))),
        Err(e) => Err(damaged(format!("can't be read ({e})"))),
    }
}

fn save_state(dir: &Path, state: &InstallState) -> anyhow::Result<()> {
    private_dir(dir)?;
    write_private(&dir.join(STATE_FILE), &serde_json::to_vec_pretty(state)?)
}

/// `~/.braid/install` holds copies of settings files, which can carry
/// secrets (Claude Code's `env`, for one): only the owner may look inside.
fn private_dir(dir: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("can't make {} private", dir.display()))?;
    }
    Ok(())
}

/// Opens a new file only its owner can read, whatever the umask.
fn create_private(path: &Path, open: &mut std::fs::OpenOptions) -> std::io::Result<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    open.write(true).open(path)
}

/// Writes one of Braid's own files in the install folder.
fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    #[cfg(unix)]
    let perms = {
        use std::os::unix::fs::PermissionsExt;
        Some(std::fs::Permissions::from_mode(0o600))
    };
    #[cfg(not(unix))]
    let perms = None;
    replace_atomically(path, bytes, perms)
}

/// Replaces `path` with `bytes` in one step: they go to a temporary file
/// next to it, reach the disk, and the temporary file is renamed over
/// `path`. A crash leaves the old file or the new one, never half of one.
/// The new file gets `perms`, or the usual default for a new file.
fn replace_atomically(
    path: &Path,
    bytes: &[u8],
    perms: Option<std::fs::Permissions>,
) -> anyhow::Result<()> {
    let name = path
        .file_name()
        .with_context(|| format!("{} has no file name", path.display()))?;
    let tmp = path.with_file_name(format!(
        ".{}.braid-{}.tmp",
        name.to_string_lossy(),
        std::process::id()
    ));
    let written = (|| -> std::io::Result<()> {
        // Private while being written; its own permissions come after.
        let mut f = match &perms {
            Some(_) => create_private(
                &tmp,
                std::fs::OpenOptions::new().create(true).truncate(true),
            )?,
            None => std::fs::File::create(&tmp)?,
        };
        f.write_all(bytes)?;
        if let Some(p) = perms {
            f.set_permissions(p)?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.with_context(|| format!("can't write {}", path.display()))
}

/// Where writing to `path` really lands: symlinks followed to the end, also
/// when the last one points at a file that isn't there yet.
fn resolve_links(path: &Path) -> anyhow::Result<PathBuf> {
    let mut p = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&p) {
            Ok(m) if m.file_type().is_symlink() => {
                let to = std::fs::read_link(&p)
                    .with_context(|| format!("can't follow the link {}", p.display()))?;
                // A relative link is relative to its own folder.
                p = match p.parent() {
                    Some(dir) => dir.join(to),
                    None => to,
                };
            }
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(p),
            Err(e) => return Err(e).with_context(|| format!("can't look at {}", p.display())),
        }
    }
    bail!("{}: too many levels of symlinks", path.display())
}

/// A backup that is there although the state has no record of the file:
/// left by an install that stopped half way, or a state file someone
/// removed. It may be the only copy of the original, so it is never
/// overwritten.
fn orphan_backup(backup: &Path, of: &Path) -> anyhow::Error {
    anyhow::anyhow!(
        "{} holds a backup of {} that {STATE_FILE} has no record of, so nothing was changed. \
         If it is the original you want back, copy it over {} yourself; then delete the \
         backup and run `braid install` again.",
        backup.display(),
        of.display(),
        of.display()
    )
}

/// Keeps a file's original bytes; never over an existing backup.
fn write_backup(path: &Path, bytes: &[u8], of: &Path) -> anyhow::Result<()> {
    let mut f = match create_private(path, std::fs::OpenOptions::new().create_new(true)) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(orphan_backup(path, of));
        }
        Err(e) => {
            return Err(e).with_context(|| format!("can't write {}", path.display()));
        }
    };
    f.write_all(bytes)?;
    f.sync_all()?;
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

/// Writes one of the user's files. A symlink stays a symlink: the file it
/// points to is what changes. The file keeps its permissions; a new one is
/// made executable when `executable` (a git hook) and gets the usual default
/// otherwise.
fn write_file(path: &Path, bytes: &[u8], executable: bool) -> anyhow::Result<()> {
    let target = resolve_links(path)?;
    if let Some(dir) = target.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    }
    let perms = match std::fs::metadata(&target) {
        Ok(m) => Some(m.permissions()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => new_file_perms(executable),
        Err(e) => return Err(e).with_context(|| format!("can't look at {}", target.display())),
    };
    replace_atomically(&target, bytes, perms)
}

fn new_file_perms(executable: bool) -> Option<std::fs::Permissions> {
    #[cfg(unix)]
    if executable {
        use std::os::unix::fs::PermissionsExt;
        return Some(std::fs::Permissions::from_mode(0o755));
    }
    #[cfg(not(unix))]
    let _ = executable;
    None
}

/// Deletes a file Braid made, through a symlink that was there before it.
fn delete_file(path: &Path) -> anyhow::Result<()> {
    let target = resolve_links(path)?;
    std::fs::remove_file(&target).with_context(|| format!("can't delete {}", target.display()))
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
    let dir = install_dir()?;
    let mut state = load_state(&dir)?;
    let exe = exe();
    let plan = plan(&exe)?;
    if plan.changes.is_empty() {
        if plan.problems.is_empty() {
            println!("Braid's hooks are already installed.");
        }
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
            dir.display()
        );
    }
    for n in &plan.notes {
        println!("\nNote: {n}");
    }
    for p in &plan.problems {
        println!("\nNot changed: {p}");
    }
    let finish = || -> anyhow::Result<()> {
        match plan.problems.len() {
            0 => Ok(()),
            n => bail!(
                "{n} file{} left as {} (see above); fix that and run `braid install` again.",
                if n == 1 { "" } else { "s" },
                if n == 1 { "it is" } else { "they are" }
            ),
        }
    };
    if dry_run || plan.changes.is_empty() {
        return finish();
    }
    for c in &plan.changes {
        let backup = dir.join(format!("{}.orig", file_id(&c.path)));
        if !state.files.contains_key(&c.path) && backup.exists() {
            return Err(orphan_backup(&backup, &c.path));
        }
    }
    println!();
    if !confirm("Make these changes?", yes)? {
        println!("Nothing changed.");
        return Ok(());
    }
    private_dir(&dir)?;
    for c in &plan.changes {
        let id = file_id(&c.path);
        let original = format!("{id}.orig");
        let written = format!("{id}.written");
        match state.files.get_mut(&c.path) {
            None => {
                // First touch: keep the original bytes as they are.
                if let Some(b) = &c.before {
                    write_backup(&dir.join(&original), b, &c.path)?;
                }
                state.files.insert(
                    c.path.clone(),
                    Record {
                        kind: c.kind,
                        existed: c.before.is_some(),
                        original: original.clone(),
                        written: written.clone(),
                        edited: false,
                    },
                );
            }
            // Removed since Braid wrote it: what Braid writes now is all
            // Braid's, and uninstall should leave no file again.
            Some(rec) if c.before.is_none() => {
                rec.existed = false;
                rec.edited = false;
            }
            Some(rec) => {
                // Changed by someone else since Braid last wrote it: putting
                // the original back would throw their change away. A git hook
                // is rewritten whole, so it stays Braid's file.
                let last = read_existing(&dir.join(&rec.written)).ok().flatten();
                if c.kind != Kind::GitHook && last != c.before {
                    rec.edited = true;
                }
            }
        }
        // Recorded before the file changes, so a crash right after still
        // leaves uninstall what it needs.
        save_state(&dir, &state)?;
        write_file(&c.path, &c.after, c.kind == Kind::GitHook)?;
        write_private(&dir.join(&written), &c.after)?;
    }
    println!("Done. {} files changed.", plan.changes.len());
    finish()
}

pub fn uninstall(dry_run: bool, yes: bool) -> anyhow::Result<()> {
    let dir = install_dir()?;
    let mut state = load_state(&dir)?;
    if state.files.is_empty() {
        println!("Nothing to undo: braid install hasn't changed anything here.");
        return Ok(());
    }
    println!("braid uninstall will undo these changes:\n");
    let mut steps: Vec<(PathBuf, Record, Step)> = Vec::new();
    for (path, rec) in &state.files {
        let step = match read_existing(path) {
            Err(e) => Step::Stuck(format!("can't read it ({e})")),
            Ok(None) => Step::Gone,
            Ok(Some(now)) => {
                // Without the copy of what Braid wrote it can't tell whether
                // the file changed since, so it only takes its hooks out.
                let written = read_existing(&dir.join(&rec.written)).ok().flatten();
                if !rec.edited && written.as_deref() == Some(now.as_slice()) {
                    if rec.existed {
                        Step::Restore
                    } else {
                        Step::Delete
                    }
                } else if rec.kind == Kind::GitHook {
                    Step::Leave
                } else {
                    Step::Strip
                }
            }
        };
        let what = match &step {
            Step::Gone => "already gone; nothing to do".to_string(),
            Step::Restore => "put the original back, byte for byte".into(),
            Step::Delete => "delete it (it didn't exist before)".into(),
            Step::Strip => "changed since; remove only Braid's hooks and keep the rest".into(),
            Step::Leave => "changed since; left as it is".into(),
            Step::Stuck(why) => format!("{why}; left as it is, with its backup"),
        };
        println!("  {}\n    {what}", path.display());
        steps.push((path.clone(), rec.clone(), step));
    }
    if dry_run {
        return Ok(());
    }
    println!();
    if !confirm("Undo these changes?", yes)? {
        println!("Nothing changed.");
        return Ok(());
    }
    let mut stuck = 0;
    for (path, rec, step) in steps {
        match undo(&dir, &path, &rec, &step) {
            Ok(()) => {
                let _ = std::fs::remove_file(dir.join(&rec.original));
                let _ = std::fs::remove_file(dir.join(&rec.written));
                state.files.remove(&path);
            }
            Err(e) => {
                // Keep the record and the backup for another try.
                eprintln!("braid: {}: {e:#}", path.display());
                stuck += 1;
            }
        }
    }
    if state.files.is_empty() {
        std::fs::remove_file(dir.join(STATE_FILE))?;
    } else {
        save_state(&dir, &state)?;
    }
    if stuck > 0 {
        bail!(
            "{stuck} file{} not undone (see above); fix that and run `braid uninstall` again.",
            if stuck == 1 { "" } else { "s" }
        );
    }
    println!("Done.");
    Ok(())
}

fn undo(dir: &Path, path: &Path, rec: &Record, step: &Step) -> anyhow::Result<()> {
    match step {
        Step::Restore => {
            let orig = std::fs::read(dir.join(&rec.original))
                .with_context(|| format!("the original of {} is missing", path.display()))?;
            write_file(path, &orig, rec.kind == Kind::GitHook)?;
        }
        Step::Delete => delete_file(path)?,
        Step::Strip => {
            let bytes = std::fs::read(path)?;
            let mut doc = serde_json::from_slice::<Value>(&bytes)
                .context("isn't valid JSON any more; take Braid's hooks out by hand")?;
            let agent = if rec.kind == Kind::Codex {
                "codex"
            } else {
                "claude-code"
            };
            if remove_hooks(&mut doc, agent) {
                write_file(path, &to_bytes(&doc), false)?;
            }
        }
        Step::Stuck(why) => bail!("{why}"),
        Step::Gone | Step::Leave => {}
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Gone,
    Restore,
    Delete,
    Strip,
    Leave,
    /// Braid can't tell what to do: the file can't be read.
    Stuck(String),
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
