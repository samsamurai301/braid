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
//! The original bytes of every file go to `~/.braid/install/` first.
//! Settings files are edited as text: only Braid's entries change, in the
//! file's own indentation, and uninstall takes out exactly what Braid added
//! when it can't simply put the original back. A git hook that already
//! exists and isn't Braid's is never touched, nor is a shared
//! `core.hooksPath`; Braid prints the line to add instead.

use std::collections::{BTreeMap, BTreeSet};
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
    /// What Braid made inside a settings file that was there already.
    #[serde(default)]
    created: Created,
}

/// One planned change.
struct Change {
    path: PathBuf,
    kind: Kind,
    /// The file's bytes before (None: it doesn't exist).
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    what: String,
    /// What this change makes inside a settings file.
    created: Created,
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

/// Undoes `shell_quote`; None for anything it wouldn't have written.
fn shell_unquote(s: &str) -> Option<String> {
    match s.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        Some(inner) => Some(inner.replace("'\\''", "'")),
        None => s
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b))
            .then(|| s.to_string()),
    }
}

/// Whether a hook command is one `hook_command` wrote, for any path to a
/// braid binary: install points those at the current binary and uninstall
/// takes them out, so a command of the user's that merely mentions braid
/// (`~/bin/braid-log hook codex`) must not count.
fn is_ours(command: &str, agent: &str) -> bool {
    command
        .strip_suffix(&format!(" hook {agent}"))
        .and_then(shell_unquote)
        .is_some_and(|program| {
            Path::new(&program)
                .file_name()
                .is_some_and(|n| n == "braid" || n == "braid.exe")
        })
}

/// One of Braid's entries, matcher first as both agents' docs write it.
fn hook_entry(command: &str, matcher: Option<&str>) -> Value {
    let mut entry = serde_json::Map::new();
    if let Some(m) = matcher {
        entry.insert("matcher".into(), Value::String(m.to_string()));
    }
    entry.insert(
        "hooks".into(),
        json!([{ "type": "command", "command": command, "timeout": 5 }]),
    );
    Value::Object(entry)
}

/// The `command` values of `agent`'s Braid hooks in a list of hook entries.
fn braid_commands<'a>(
    text: &str,
    entries: &'a [jsontext::Node],
    agent: &str,
) -> Vec<&'a jsontext::Node> {
    entries
        .iter()
        .filter_map(|e| e.get("hooks")?.elements())
        .flatten()
        .filter_map(|h| h.get("command"))
        .filter(|c| c.as_str(text).is_some_and(|s| is_ours(&s, agent)))
        .collect()
}

/// What `add_hooks` did to a settings file.
struct Added {
    text: String,
    /// What Braid made, so uninstall can take out exactly that.
    created: Created,
    /// Events that got Braid's hook.
    events: Vec<String>,
    /// Braid's hooks that ran another path to braid and now run `command`.
    repointed: usize,
}

/// Adds Braid's hook to every event of a settings file, and points Braid's
/// hooks that are there already at `command` (after the binary moved, say).
/// The file changes only where Braid's entries are: its layout, key order,
/// numbers and escapes stay as they are, and new lines follow its
/// indentation. None when every hook is in place already.
fn add_hooks(
    text: &str,
    events: &[(&str, bool)],
    matcher: &str,
    command: &str,
    agent: &str,
) -> anyhow::Result<Option<Added>> {
    let entry = |takes_matcher: bool| hook_entry(command, takes_matcher.then_some(matcher));
    let all = || -> (serde_json::Map<String, Value>, Created) {
        let mut hooks = serde_json::Map::new();
        let mut created = Created {
            hooks: true,
            events: Default::default(),
        };
        for (event, takes_matcher) in events {
            hooks.insert(event.to_string(), json!([entry(*takes_matcher)]));
            created.events.insert(event.to_string());
        }
        (hooks, created)
    };
    let names = || events.iter().map(|(e, _)| e.to_string()).collect();
    if text.bytes().all(|b| b.is_ascii_whitespace()) {
        let (hooks, created) = all();
        return Ok(Some(Added {
            text: to_text(&json!({ "hooks": hooks })),
            created,
            events: names(),
            repointed: 0,
        }));
    }
    let root = jsontext::parse(text).context("isn't valid JSON; fix it first")?;
    if root.members().is_none() {
        bail!("isn't a JSON object; fix it first");
    }
    let style = jsontext::Style::detect(text, &root);
    let mut edits = Vec::new();
    let mut added = Vec::new();
    let mut repointed = 0;
    let created = match root.get("hooks") {
        None => {
            let (hooks, created) = all();
            edits.push(jsontext::append(
                text,
                &root,
                &[(Some("hooks"), Value::Object(hooks))],
                &style,
            ));
            added = names();
            created
        }
        Some(hooks) => {
            if hooks.members().is_none() {
                bail!("its \"hooks\" isn't an object; fix it first");
            }
            let mut created = Created::default();
            let mut new_events = Vec::new();
            for (event, takes_matcher) in events {
                let Some(list) = hooks.get(event) else {
                    created.events.insert(event.to_string());
                    new_events.push((Some(*event), json!([entry(*takes_matcher)])));
                    added.push(event.to_string());
                    continue;
                };
                let Some(entries) = list.elements() else {
                    bail!("its \"hooks\".\"{event}\" isn't a list; fix it first");
                };
                let ours = braid_commands(text, entries, agent);
                if ours.is_empty() {
                    edits.push(jsontext::append(
                        text,
                        list,
                        &[(None, entry(*takes_matcher))],
                        &style,
                    ));
                    added.push(event.to_string());
                }
                for c in ours {
                    if c.as_str(text).as_deref() != Some(command) {
                        edits.push(jsontext::replace(c, &Value::String(command.into())));
                        repointed += 1;
                    }
                }
            }
            if !new_events.is_empty() {
                edits.push(jsontext::append(text, hooks, &new_events, &style));
            }
            created
        }
    };
    if edits.is_empty() {
        return Ok(None);
    }
    Ok(Some(Added {
        text: jsontext::apply(text, edits).context("Braid couldn't edit it")?,
        created,
        events: added,
        repointed,
    }))
}

/// Takes `agent`'s Braid hooks out of a settings file, and the entries,
/// event lists and `hooks` object Braid made for them once they're empty.
/// Lists and objects that were the user's stay, empty or not, and every
/// other byte stays as it is. `whole_file`: Braid made the file, so every
/// container in it is Braid's. None when nothing of Braid's is there.
fn remove_hooks(
    text: &str,
    agent: &str,
    created: &Created,
    whole_file: bool,
) -> anyhow::Result<Option<String>> {
    let root = jsontext::parse(text).context("isn't valid JSON any more")?;
    let Some((hooks_at, hooks)) = root.get_with_index("hooks") else {
        return Ok(None);
    };
    let Some(events) = hooks.members() else {
        return Ok(None);
    };
    let mut edits = Vec::new();
    let mut drop_events = Vec::new();
    for (i, event) in events.iter().enumerate() {
        let Some(entries) = event.value.elements() else {
            continue;
        };
        let mut drop_entries = Vec::new();
        let mut inner = Vec::new();
        for (j, entry) in entries.iter().enumerate() {
            let Some(list) = entry.get("hooks") else {
                continue;
            };
            let Some(hs) = list.elements() else {
                continue;
            };
            let ours: Vec<usize> = (0..hs.len())
                .filter(|&k| {
                    hs[k]
                        .get("command")
                        .and_then(|c| c.as_str(text))
                        .is_some_and(|c| is_ours(&c, agent))
                })
                .collect();
            if ours.is_empty() {
                continue;
            }
            if ours.len() == hs.len() {
                drop_entries.push(j);
            } else {
                // Braid's hook moved into an entry of the user's.
                inner.extend(jsontext::remove(list, &ours));
            }
        }
        if drop_entries.is_empty() && inner.is_empty() {
            continue;
        }
        let made_by_braid = whole_file || created.events.contains(&event.key);
        if drop_entries.len() == entries.len() && made_by_braid {
            drop_events.push(i);
            continue;
        }
        edits.extend(inner);
        edits.extend(jsontext::remove(&event.value, &drop_entries));
    }
    if !drop_events.is_empty() {
        if drop_events.len() == events.len() && (whole_file || created.hooks) {
            edits.extend(jsontext::remove(&root, &[hooks_at]));
        } else {
            edits.extend(jsontext::remove(hooks, &drop_events));
        }
    }
    if edits.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        jsontext::apply(text, edits).context("Braid couldn't edit it")?,
    ))
}

/// What Braid made in a settings file: uninstall takes out these lists and
/// objects once they're empty, and leaves the user's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Created {
    /// The top-level `hooks` object.
    #[serde(default)]
    hooks: bool,
    /// Event lists inside `hooks`.
    #[serde(default)]
    events: BTreeSet<String>,
}

impl Created {
    fn extend(&mut self, other: &Created) {
        self.hooks |= other.hooks;
        self.events.extend(other.events.iter().cloned());
    }
}

/// A new settings file, in the indentation Claude Code and Codex write.
fn to_text(doc: &Value) -> String {
    let mut s = serde_json::to_string_pretty(doc).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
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
    let text = match &before {
        None => "",
        Some(b) => std::str::from_utf8(b)
            .ok()
            .filter(|t| {
                t.bytes().all(|b| b.is_ascii_whitespace())
                    || serde_json::from_str::<Value>(t).is_ok()
            })
            .with_context(|| format!("{} isn't valid JSON; fix it first", path.display()))?,
    };
    let command = hook_command(exe, agent);
    let Some(added) = add_hooks(text, events, matcher, &command, agent)
        .with_context(|| path.display().to_string())?
    else {
        return Ok(None);
    };
    let mut what = Vec::new();
    if !added.events.is_empty() {
        what.push(format!(
            "add hooks for {} that run `{command}`",
            added.events.join(", ")
        ));
    }
    if added.repointed > 0 {
        what.push(format!(
            "update Braid's {} hook{} that run another braid binary to run `{command}`",
            added.repointed,
            if added.repointed == 1 { "" } else { "s" }
        ));
    }
    Ok(Some(Change {
        what: format!("{name}: {}", what.join("; ")),
        path,
        kind,
        before,
        after: added.text.into_bytes(),
        created: added.created,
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
                            created: Created::default(),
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
                    created: Created::default(),
                }),
            }
        }
    }
    Ok(plan)
}

/// The braid binary as hooks should call it: the path it was run by, when
/// that leads to this very binary, else where the binary really is.
///
/// Package managers keep the binary in a versioned folder and link to it
/// from a stable one (Homebrew: `bin/braid` -> `../Cellar/braid/0.2.0/bin/
/// braid`), and an upgrade deletes the versioned folder and moves the link.
/// Resolving the link would write the versioned path into every hook, and
/// they would all break at the next upgrade; the link the user runs is the
/// path the package manager keeps working.
fn exe() -> PathBuf {
    let real = std::env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok());
    let invoked = match (std::env::args_os().next(), std::env::current_dir()) {
        (Some(argv0), Ok(cwd)) => invoked_path(&argv0, std::env::var_os("PATH"), &cwd),
        _ => None,
    };
    choose_exe(real, invoked)
}

fn choose_exe(real: Option<PathBuf>, invoked: Option<PathBuf>) -> PathBuf {
    match (real, invoked) {
        (Some(real), Some(invoked)) if invoked.canonicalize().ok().as_ref() == Some(&real) => {
            invoked
        }
        (Some(real), _) => real,
        (None, _) => PathBuf::from("braid"),
    }
}

/// The path `argv0` names, as the shell found it: itself when it has a
/// folder in it, else the first match on PATH. The folder is resolved (so
/// `./braid` and `../bin/braid` become absolute); the file name, which may
/// be a link, is kept.
fn invoked_path(
    argv0: &std::ffi::OsStr,
    path_var: Option<std::ffi::OsString>,
    cwd: &Path,
) -> Option<PathBuf> {
    let p = Path::new(argv0);
    let has_folder = p.parent().is_some_and(|d| !d.as_os_str().is_empty());
    let found = if has_folder {
        cwd.join(p)
    } else {
        std::env::split_paths(&path_var?)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(p))
            .find(|candidate| candidate.is_file())?
    };
    Some(
        found
            .parent()?
            .canonicalize()
            .ok()?
            .join(found.file_name()?),
    )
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
                        created: c.created.clone(),
                    },
                );
            }
            // Removed since Braid wrote it: what Braid writes now is all
            // Braid's, and uninstall should leave no file again.
            Some(rec) if c.before.is_none() => {
                rec.existed = false;
                rec.edited = false;
                rec.created = c.created.clone();
            }
            Some(rec) => {
                // Changed by someone else since Braid last wrote it: putting
                // the original back would throw their change away. A git hook
                // is rewritten whole, so it stays Braid's file.
                let last = read_existing(&dir.join(&rec.written)).ok().flatten();
                if c.kind != Kind::GitHook && last != c.before {
                    rec.edited = true;
                }
                rec.created.extend(&c.created);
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
            let text = std::str::from_utf8(&bytes)
                .ok()
                .filter(|t| serde_json::from_str::<Value>(t).is_ok())
                .context("isn't valid JSON any more; take Braid's hooks out by hand")?;
            let agent = if rec.kind == Kind::Codex {
                "codex"
            } else {
                "claude-code"
            };
            // Braid made the whole file: every list and object in it is Braid's.
            let whole_file = !rec.existed;
            let after = remove_hooks(text, agent, &rec.created, whole_file)?;
            let left = after.as_deref().unwrap_or(text);
            if whole_file && serde_json::from_str::<Value>(left).ok() == Some(json!({})) {
                // Nothing of the user's is in it: no file, as before.
                delete_file(path)?;
            } else if let Some(after) = after {
                write_file(path, after.as_bytes(), false)?;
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

/// JSON edited as text, so that whatever Braid doesn't change keeps its
/// bytes: layout, key order, the spelling of numbers and escapes, even a
/// key that is there twice. The text is always checked with serde_json
/// first; this only finds where values sit and splices.
mod jsontext {
    use serde::Serialize;
    use serde_json::Value;

    /// A value and where it sits in the text.
    pub struct Node {
        pub start: usize,
        pub end: usize,
        kind: Kind,
    }

    enum Kind {
        Object(Vec<Member>),
        Array(Vec<Node>),
        Scalar,
    }

    pub struct Member {
        pub key: String,
        /// Where the key's opening quote is.
        start: usize,
        pub value: Node,
    }

    impl Node {
        pub fn members(&self) -> Option<&[Member]> {
            match &self.kind {
                Kind::Object(m) => Some(m),
                _ => None,
            }
        }

        pub fn elements(&self) -> Option<&[Node]> {
            match &self.kind {
                Kind::Array(e) => Some(e),
                _ => None,
            }
        }

        /// The value of `key`, and its place among the members. With a key
        /// that is there twice, the last one, as JSON parsers read it.
        pub fn get_with_index(&self, key: &str) -> Option<(usize, &Node)> {
            self.members()?
                .iter()
                .enumerate()
                .rev()
                .find(|(_, m)| m.key == key)
                .map(|(i, m)| (i, &m.value))
        }

        pub fn get(&self, key: &str) -> Option<&Node> {
            self.get_with_index(key).map(|(_, v)| v)
        }

        /// A string value, unescaped.
        pub fn as_str(&self, text: &str) -> Option<String> {
            let raw = text.get(self.start..self.end)?;
            if raw.starts_with('"') {
                serde_json::from_str(raw).ok()
            } else {
                None
            }
        }

        /// Where each child starts (an object member at its key) and ends.
        fn spans(&self) -> Vec<(usize, usize)> {
            match &self.kind {
                Kind::Object(m) => m.iter().map(|m| (m.start, m.value.end)).collect(),
                Kind::Array(e) => e.iter().map(|e| (e.start, e.end)).collect(),
                Kind::Scalar => Vec::new(),
            }
        }
    }

    /// Finds the values of a JSON text; None if it isn't JSON.
    pub fn parse(text: &str) -> Option<Node> {
        let mut p = Parser { text, i: 0 };
        let node = p.value()?;
        p.ws();
        (p.i == text.len()).then_some(node)
    }

    struct Parser<'a> {
        text: &'a str,
        i: usize,
    }

    impl Parser<'_> {
        fn peek(&self) -> Option<u8> {
            self.text.as_bytes().get(self.i).copied()
        }

        fn eat(&mut self, b: u8) -> Option<()> {
            (self.peek() == Some(b)).then(|| self.i += 1)
        }

        fn ws(&mut self) {
            while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.peek() {
                self.i += 1;
            }
        }

        fn string(&mut self) -> Option<()> {
            self.eat(b'"')?;
            loop {
                match self.peek()? {
                    b'\\' => self.i += 2,
                    b'"' => {
                        self.i += 1;
                        return Some(());
                    }
                    _ => self.i += 1,
                }
            }
        }

        fn value(&mut self) -> Option<Node> {
            self.ws();
            let start = self.i;
            let kind = match self.peek()? {
                b'{' => {
                    self.i += 1;
                    let mut members = Vec::new();
                    self.ws();
                    if self.eat(b'}').is_none() {
                        loop {
                            self.ws();
                            let key_start = self.i;
                            self.string()?;
                            let key =
                                serde_json::from_str(self.text.get(key_start..self.i)?).ok()?;
                            self.ws();
                            self.eat(b':')?;
                            let value = self.value()?;
                            members.push(Member {
                                key,
                                start: key_start,
                                value,
                            });
                            self.ws();
                            if self.eat(b',').is_none() {
                                self.eat(b'}')?;
                                break;
                            }
                        }
                    }
                    Kind::Object(members)
                }
                b'[' => {
                    self.i += 1;
                    let mut elements = Vec::new();
                    self.ws();
                    if self.eat(b']').is_none() {
                        loop {
                            elements.push(self.value()?);
                            self.ws();
                            if self.eat(b',').is_none() {
                                self.eat(b']')?;
                                break;
                            }
                        }
                    }
                    Kind::Array(elements)
                }
                b'"' => {
                    self.string()?;
                    Kind::Scalar
                }
                _ => {
                    while let Some(b) = self.peek()
                        && !matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r')
                    {
                        self.i += 1;
                    }
                    if self.i == start {
                        return None;
                    }
                    Kind::Scalar
                }
            };
            Some(Node {
                start,
                end: self.i,
                kind,
            })
        }
    }

    /// How a file lays itself out, for the lines Braid adds.
    pub struct Style {
        indent: String,
        newline: &'static str,
        /// All on one line: Braid's entries go in on that line too.
        one_line: bool,
    }

    impl Style {
        /// The layout of `text`, whose top value is `root`.
        pub fn detect(text: &str, root: &Node) -> Style {
            Style {
                // Two spaces, as Claude Code and Codex write it, when the
                // file shows no indentation of its own.
                indent: indent_unit(text, root).unwrap_or_else(|| "  ".into()),
                newline: if text.contains("\r\n") { "\r\n" } else { "\n" },
                // An empty `{}` gets opened up even on one line.
                one_line: !text.trim_end().contains('\n') && !root.spans().is_empty(),
            }
        }
    }

    /// One level of indentation: how much further in than its bracket's line
    /// the first child of the first list or object laid out a child a line
    /// sits.
    fn indent_unit(text: &str, node: &Node) -> Option<String> {
        if let Some(&(first, _)) = node.spans().first() {
            let gap = &text[node.start + 1..first];
            if let Some(nl) = gap.rfind('\n')
                && let Some(unit) = gap[nl + 1..].strip_prefix(line_indent(text, node.start))
                && !unit.is_empty()
            {
                return Some(unit.to_string());
            }
        }
        let children: Vec<&Node> = match &node.kind {
            Kind::Object(m) => m.iter().map(|m| &m.value).collect(),
            Kind::Array(e) => e.iter().collect(),
            Kind::Scalar => Vec::new(),
        };
        children.into_iter().find_map(|c| indent_unit(text, c))
    }

    /// Replace `start..end` with `text`.
    pub struct Edit {
        start: usize,
        end: usize,
        text: String,
    }

    pub fn apply(text: &str, mut edits: Vec<Edit>) -> Option<String> {
        edits.sort_by_key(|e| (e.start, e.end));
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        for e in edits {
            // Edits never overlap; if they did, refuse rather than garble.
            if e.start < at || e.end < e.start {
                return None;
            }
            out.push_str(text.get(at..e.start)?);
            out.push_str(&e.text);
            at = e.end;
        }
        out.push_str(text.get(at..)?);
        // Whatever happens, the result is JSON.
        serde_json::from_str::<Value>(&out).ok()?;
        Some(out)
    }

    /// The leading spaces and tabs of the line `pos` is on.
    fn line_indent(text: &str, pos: usize) -> &str {
        let line_start = text[..pos].rfind('\n').map_or(0, |i| i + 1);
        let line = &text[line_start..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    }

    /// `, ` and `: `, the way people write JSON on one line.
    struct OneLine;

    impl serde_json::ser::Formatter for OneLine {
        fn begin_array_value<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }

        fn begin_object_key<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
            first: bool,
        ) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }

        fn begin_object_value<W: ?Sized + std::io::Write>(
            &mut self,
            w: &mut W,
        ) -> std::io::Result<()> {
            w.write_all(b": ")
        }
    }

    /// A child as text: on one line, or spread over lines that start at
    /// `indent`.
    fn render(key: Option<&str>, value: &Value, style: &Style, indent: Option<&str>) -> String {
        let mut buf = Vec::new();
        let ok = match indent {
            None => value.serialize(&mut serde_json::Serializer::with_formatter(
                &mut buf, OneLine,
            )),
            Some(_) => {
                let pretty = serde_json::ser::PrettyFormatter::with_indent(style.indent.as_bytes());
                value.serialize(&mut serde_json::Serializer::with_formatter(
                    &mut buf, pretty,
                ))
            }
        };
        let mut s = match ok {
            Ok(()) => String::from_utf8(buf).unwrap_or_default(),
            Err(_) => String::new(),
        };
        if let Some(indent) = indent {
            s = s.replace('\n', &format!("{}{indent}", style.newline));
        }
        match key {
            Some(k) => format!("{}: {s}", Value::String(k.to_string())),
            None => s,
        }
    }

    /// Adds children at the end of an object (with keys) or an array,
    /// laid out like the children already there.
    pub fn append(text: &str, node: &Node, items: &[(Option<&str>, Value)], style: &Style) -> Edit {
        let spans = node.spans();
        let (open, close) = (node.start, node.end - 1);
        let Some(&(first, _)) = spans.first() else {
            if style.one_line {
                let inner: Vec<String> = items
                    .iter()
                    .map(|(k, v)| render(*k, v, style, None))
                    .collect();
                return Edit {
                    start: open + 1,
                    end: close,
                    text: inner.join(", "),
                };
            }
            // Empty: open it up, a child a line, one level in.
            let base = line_indent(text, open);
            let inner = format!("{base}{}", style.indent);
            let lines: Vec<String> = items
                .iter()
                .map(|(k, v)| {
                    format!(
                        "{}{inner}{}",
                        style.newline,
                        render(*k, v, style, Some(&inner))
                    )
                })
                .collect();
            return Edit {
                start: open + 1,
                end: close,
                text: format!("{}{}{base}", lines.join(","), style.newline),
            };
        };
        let last_end = spans.last().map_or(first, |s| s.1);
        let gap = &text[open + 1..first];
        let text = match gap.rfind('\n') {
            // A child a line: the same again, as indented as the first.
            Some(nl) => {
                let indent = &gap[nl + 1..];
                items
                    .iter()
                    .map(|(k, v)| {
                        format!(
                            ",{}{indent}{}",
                            style.newline,
                            render(*k, v, style, Some(indent))
                        )
                    })
                    .collect()
            }
            None => items
                .iter()
                .map(|(k, v)| format!(", {}", render(*k, v, style, None)))
                .collect(),
        };
        Edit {
            start: last_end,
            end: last_end,
            text,
        }
    }

    /// Puts `value` (a scalar) where `node` is.
    pub fn replace(node: &Node, value: &Value) -> Edit {
        Edit {
            start: node.start,
            end: node.end,
            text: value.to_string(),
        }
    }

    /// Takes children (by position, in order) out of an object or array,
    /// with their commas: the opposite of `append`.
    pub fn remove(node: &Node, which: &[usize]) -> Vec<Edit> {
        let spans = node.spans();
        if which.is_empty() {
            return Vec::new();
        }
        if which.len() == spans.len() {
            return vec![Edit {
                start: node.start + 1,
                end: node.end - 1,
                text: String::new(),
            }];
        }
        let mut edits = Vec::new();
        let mut i = 0;
        while i < which.len() {
            // A run of neighbours goes in one cut.
            let a = which[i];
            let mut b = a;
            while i + 1 < which.len() && which[i + 1] == b + 1 {
                i += 1;
                b += 1;
            }
            let (start, end) = if b + 1 < spans.len() {
                // Up to the next child, which takes this run's place.
                (spans[a].0, spans[b + 1].0)
            } else {
                // The last ones: from the end of the child before them.
                (spans[a - 1].1, spans[b].1)
            };
            edits.push(Edit {
                start,
                end,
                text: String::new(),
            });
            i += 1;
        }
        edits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = "/usr/local/bin/braid hook claude-code";

    fn add(text: &str) -> Option<(String, Created)> {
        add_hooks(text, &CLAUDE_EVENTS, "*", CMD, "claude-code")
            .unwrap()
            .map(|a| (a.text, a.created))
    }

    #[test]
    fn adds_once_and_removes_only_its_own() {
        let original = r#"{ "model": "opus", "hooks": { "Stop": [ { "hooks": [ { "type": "command", "command": "say done" } ] } ] } }"#;
        let (after, created) = add(original).unwrap();
        let doc: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(doc["hooks"]["Stop"].as_array().unwrap().len(), 2);
        assert_eq!(doc["hooks"]["Stop"][1]["hooks"][0]["command"], CMD);
        assert_eq!(doc["hooks"]["PreToolUse"][0]["matcher"], "*");
        assert!(doc["hooks"]["Stop"][1].get("matcher").is_none());
        assert!(!created.hooks);
        assert!(!created.events.contains("Stop"));
        assert!(created.events.contains("PreToolUse"));
        assert!(add(&after).is_none());
        let back = remove_hooks(&after, "claude-code", &created, false).unwrap();
        assert_eq!(back.as_deref(), Some(original));
        // Codex's hooks aren't Claude Code's.
        assert!(
            remove_hooks(&after, "codex", &created, false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn install_then_uninstall_gives_back_every_byte() {
        let cases = [
            "{}",
            "{}\n",
            "{\"model\":\"opus\"}",
            "{\n  \"model\": \"opus\"\n}\n",
            "{\n\t\"model\": \"opus\"\n}",
            "{\r\n    \"model\": \"opus\",\r\n    \"hooks\": {}\r\n}\r\n",
            "  {\n      \"n\": 1.0e3, \"s\": \"caf\\u00e9 \\\"x\\\"\"\n  }\n",
            "{\n  \"hooks\": {\n    \"Stop\": [],\n    \"Notification\": [\n      { \"hooks\": [] }\n    ]\n  }\n}\n",
            "{\n  \"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]},\n  \"x\": [1, 2]\n}\n",
            "{\"hooks\": {}, \"hooks\": {\"Stop\": []}}",
        ];
        for original in cases {
            let (after, created) = add(original).unwrap();
            let doc: Value = serde_json::from_str(&after).unwrap();
            for (event, _) in CLAUDE_EVENTS {
                let found = doc["hooks"][event].as_array().unwrap().iter().any(|e| {
                    e["hooks"]
                        .as_array()
                        .is_some_and(|hs| hs.iter().any(|h| h["command"] == CMD))
                });
                assert!(found, "{event} in {after}");
            }
            assert!(add(&after).is_none(), "{after}");
            let back = remove_hooks(&after, "claude-code", &created, false).unwrap();
            assert_eq!(back.as_deref(), Some(original), "via {after}");
        }
    }

    #[test]
    fn new_lines_follow_the_files_indentation() {
        let (after, _) = add("{\r\n\t\"model\": \"opus\"\r\n}\r\n").unwrap();
        assert!(after.starts_with("{\r\n\t\"model\": \"opus\",\r\n\t\"hooks\": {\r\n\t\t\"SessionStart\": [\r\n\t\t\t{\r\n"), "{after}");
        assert!(!after.replace("\r\n", "").contains('\n'), "{after:?}");
        let (after, _) = add("{\"model\": \"opus\"}\n").unwrap();
        assert!(after.starts_with("{\"model\": \"opus\", \"hooks\": {\"SessionStart\": [{\"hooks\": [{\"type\": \"command\""), "{after}");
        assert_eq!(after.lines().count(), 1);
        // `echo '{}' > settings.json` gets the usual layout.
        let (after, _) = add("{}\n").unwrap();
        assert!(
            after.starts_with(
                "{\n  \"hooks\": {\n    \"SessionStart\": [\n      {\n        \"hooks\": [\n"
            ),
            "{after}"
        );
        // One level is measured from the bracket's line, not from column 0.
        let (after, _) = add("  {\n      \"n\": 1\n  }\n").unwrap();
        assert!(
            after.starts_with(
                "  {\n      \"n\": 1,\n      \"hooks\": {\n          \"SessionStart\": [\n"
            ),
            "{after}"
        );
    }

    #[test]
    fn a_hook_moved_into_a_users_entry_goes_and_the_entry_stays() {
        let text = format!(
            "{{\"hooks\": {{\"Stop\": [{{\"hooks\": [{{\"type\": \"command\", \"command\": \"say done\"}}, {{\"type\": \"command\", \"command\": \"{CMD}\"}}]}}]}}}}"
        );
        let all = Created {
            hooks: true,
            events: ["Stop".to_string()].into(),
        };
        let back = remove_hooks(&text, "claude-code", &all, true)
            .unwrap()
            .unwrap();
        assert_eq!(
            back,
            "{\"hooks\": {\"Stop\": [{\"hooks\": [{\"type\": \"command\", \"command\": \"say done\"}]}]}}"
        );
    }

    #[test]
    fn what_isnt_braids_to_change_stops_install() {
        for text in ["[]", "{\"hooks\": []}", "{\"hooks\": {\"Stop\": {}}}"] {
            assert!(
                add_hooks(text, &CLAUDE_EVENTS, "*", CMD, "claude-code").is_err(),
                "{text}"
            );
        }
        // A file of only whitespace is as good as none.
        let (after, created) = add(" \n").unwrap();
        assert!(after.starts_with("{\n  \"hooks\": {\n    \"SessionStart\""));
        assert!(created.hooks);
        assert_eq!(created.events.len(), CLAUDE_EVENTS.len());
    }

    #[test]
    fn quotes_paths_for_the_shell() {
        assert_eq!(shell_quote(Path::new("/usr/bin/braid")), "/usr/bin/braid");
        assert_eq!(
            shell_quote(Path::new("/Applications/My Braid.app/braid")),
            "'/Applications/My Braid.app/braid'"
        );
        assert!(is_ours("'/x y/braid' hook codex", "codex"));
        assert!(is_ours("'/it'\\''s/braid' hook codex", "codex"));
        assert!(is_ours("braid hook codex", "codex"));
        assert!(!is_ours("other hook codex", "codex"));
        assert!(!is_ours("/usr/local/bin/braid hook claude-code", "codex"));
        // The user's own commands that only mention braid.
        assert!(!is_ours("/home/ana/bin/braid-log hook codex", "codex"));
        assert!(!is_ours("/opt/braid/bin/tee hook codex", "codex"));
        assert!(!is_ours("echo braid hook codex", "codex"));
    }

    #[test]
    fn hooks_of_an_older_path_are_pointed_at_this_one() {
        let old = "/old/bin/braid hook claude-code";
        let text = format!(
            "{{\n  \"hooks\": {{\n    \"Stop\": [\n      {{\n        \"hooks\": [\n          {{ \"type\": \"command\", \"command\": \"{old}\", \"timeout\": 5 }}\n        ]\n      }}\n    ]\n  }}\n}}\n"
        );
        let added = add_hooks(&text, &[("Stop", false)], "*", CMD, "claude-code")
            .unwrap()
            .unwrap();
        assert_eq!(added.text, text.replace(old, CMD));
        assert_eq!(added.repointed, 1);
        assert!(added.events.is_empty());
        let user = text.replace(old, "/home/ana/bin/braid-log hook claude-code");
        let added = add_hooks(&user, &[("Stop", false)], "*", CMD, "claude-code")
            .unwrap()
            .unwrap();
        assert!(added.text.contains("braid-log"), "{}", added.text);
        assert_eq!((added.repointed, added.events.len()), (0, 1));
    }

    #[cfg(unix)]
    #[test]
    fn hooks_call_braid_by_the_path_it_was_run_by() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let real = base.join("Cellar/braid/0.2.0/bin/braid");
        std::fs::create_dir_all(real.parent().unwrap()).unwrap();
        std::fs::write(&real, "").unwrap();
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(&real, bin.join("braid")).unwrap();
        std::fs::write(bin.join("other"), "").unwrap();
        let path = std::env::join_paths([Path::new("relative"), &base, &bin]).ok();
        let invoked = |argv0: &str| invoked_path(argv0.as_ref(), path.clone(), &base);

        assert_eq!(invoked("braid"), Some(bin.join("braid")));
        assert_eq!(invoked("./bin/braid"), Some(bin.join("braid")));
        assert_eq!(invoked("bin/../bin/braid"), Some(bin.join("braid")));
        assert_eq!(invoked("nothing"), None);
        // The link when it leads to the running binary, else the binary.
        assert_eq!(
            choose_exe(Some(real.clone()), invoked("braid")),
            bin.join("braid")
        );
        assert_eq!(choose_exe(Some(real.clone()), invoked("other")), real);
        assert_eq!(choose_exe(Some(real.clone()), None), real);
        assert_eq!(choose_exe(None, invoked("braid")), PathBuf::from("braid"));
    }
}
