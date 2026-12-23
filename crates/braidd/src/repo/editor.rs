//! Which editor "Open in editor" uses: the one set in
//! `~/.braid/settings.toml`, else the graphical one git or the shell is set
//! up with, else the first one this machine has.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde::Deserialize;
use serde_json::json;

use super::tools::on_path;
use super::{At, err, read, target};
use crate::state::AppState;

/// How an editor takes a line number.
#[derive(Clone, Copy)]
enum Goto {
    /// `-g file:12`
    Flag,
    /// `file:12`
    Colon,
    /// `--line 12 file`
    LineFlag,
    /// `-l 12 file`
    Dash,
    /// `+12 file`
    Plus,
}

/// A graphical editor: it opens a window of its own, unlike vim in a
/// terminal that isn't there.
pub struct Editor {
    /// Its command, which also names it in the settings.
    pub id: &'static str,
    pub name: &'static str,
    /// Its command inside its app on macOS, for people who never put it on
    /// PATH.
    app: Option<&'static str>,
    goto: Goto,
}

const fn editor(
    id: &'static str,
    name: &'static str,
    app: Option<&'static str>,
    goto: Goto,
) -> Editor {
    Editor {
        id,
        name,
        app,
        goto,
    }
}

/// In the order Braid picks when nothing says which.
pub const EDITORS: &[Editor] = &[
    editor(
        "code",
        "VS Code",
        Some("Visual Studio Code.app/Contents/Resources/app/bin/code"),
        Goto::Flag,
    ),
    editor(
        "cursor",
        "Cursor",
        Some("Cursor.app/Contents/Resources/app/bin/cursor"),
        Goto::Flag,
    ),
    editor(
        "zed",
        "Zed",
        Some("Zed.app/Contents/MacOS/cli"),
        Goto::Colon,
    ),
    editor(
        "subl",
        "Sublime Text",
        Some("Sublime Text.app/Contents/SharedSupport/bin/subl"),
        Goto::Colon,
    ),
    editor(
        "code-insiders",
        "VS Code Insiders",
        Some("Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code"),
        Goto::Flag,
    ),
    editor(
        "codium",
        "VSCodium",
        Some("VSCodium.app/Contents/Resources/app/bin/codium"),
        Goto::Flag,
    ),
    editor(
        "windsurf",
        "Windsurf",
        Some("Windsurf.app/Contents/Resources/app/bin/windsurf"),
        Goto::Flag,
    ),
    editor(
        "idea",
        "IntelliJ IDEA",
        Some("IntelliJ IDEA.app/Contents/MacOS/idea"),
        Goto::LineFlag,
    ),
    editor(
        "webstorm",
        "WebStorm",
        Some("WebStorm.app/Contents/MacOS/webstorm"),
        Goto::LineFlag,
    ),
    editor(
        "pycharm",
        "PyCharm",
        Some("PyCharm.app/Contents/MacOS/pycharm"),
        Goto::LineFlag,
    ),
    editor(
        "goland",
        "GoLand",
        Some("GoLand.app/Contents/MacOS/goland"),
        Goto::LineFlag,
    ),
    editor(
        "clion",
        "CLion",
        Some("CLion.app/Contents/MacOS/clion"),
        Goto::LineFlag,
    ),
    editor(
        "rustrover",
        "RustRover",
        Some("RustRover.app/Contents/MacOS/rustrover"),
        Goto::LineFlag,
    ),
    editor(
        "phpstorm",
        "PhpStorm",
        Some("PhpStorm.app/Contents/MacOS/phpstorm"),
        Goto::LineFlag,
    ),
    editor(
        "rubymine",
        "RubyMine",
        Some("RubyMine.app/Contents/MacOS/rubymine"),
        Goto::LineFlag,
    ),
    editor(
        "mate",
        "TextMate",
        Some("TextMate.app/Contents/MacOS/mate"),
        Goto::Dash,
    ),
    editor("bbedit", "BBEdit", None, Goto::Plus),
    editor("mvim", "MacVim", None, Goto::Plus),
    editor("gvim", "gVim", None, Goto::Plus),
    editor("kate", "Kate", None, Goto::Dash),
    editor("gedit", "gedit", None, Goto::Plus),
];

/// The known editor a command line runs: `code --wait`, or a quoted path.
pub fn known(command: &str) -> Option<&'static Editor> {
    let program = words(command).into_iter().next()?;
    let name = Path::new(&program).file_name()?.to_str()?;
    let name = name.strip_suffix(".exe").unwrap_or(name);
    EDITORS.iter().find(|e| e.id == name)
}

/// Splits a command line as a shell does, quotes and backslashes only.
pub fn words(command: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = command.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '\'' | '"') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None | Some('"'), '\\') => {
                if let Some(next) = chars.next() {
                    word.get_or_insert_default().push(next);
                }
            }
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

/// Where the choice came from, and what runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub id: Option<&'static str>,
    pub name: String,
    /// `setting`, `core.editor`, `VISUAL` or `installed`.
    pub why: &'static str,
    pub argv: Vec<String>,
}

/// What a person's own setup says.
#[derive(Debug, Clone, Default)]
pub struct Said {
    pub setting: Option<String>,
    pub git: Option<String>,
    pub visual: Option<String>,
}

/// Picks the editor and builds its command. An editor that is set but
/// missing is an error to tell, not a reason to open another. None: this
/// machine has none Braid knows.
pub fn choose(
    said: &Said,
    file: &Path,
    line: Option<u32>,
    locate: impl Fn(&Editor) -> Option<PathBuf>,
) -> Result<Option<Choice>, String> {
    let with = |e: &'static Editor, why: &'static str| -> Option<Choice> {
        let mut argv = vec![locate(e)?.display().to_string()];
        argv.extend(args(e.goto, file, line));
        Some(Choice {
            id: Some(e.id),
            name: e.name.to_string(),
            why,
            argv,
        })
    };
    if let Some(set) = said.setting.as_deref().filter(|s| !s.trim().is_empty()) {
        if let Some(e) = EDITORS.iter().find(|e| e.id == set.trim()) {
            return with(e, "setting").map(Some).ok_or_else(|| {
                format!(
                    "Braid is set to open files in {}, and can't find it on this machine.",
                    e.name
                )
            });
        }
        return Ok(Some(custom(set, file, line)));
    }
    let known_in = |text: &Option<String>| text.as_deref().and_then(known);
    Ok(known_in(&said.git)
        .and_then(|e| with(e, "core.editor"))
        .or_else(|| known_in(&said.visual).and_then(|e| with(e, "VISUAL")))
        .or_else(|| EDITORS.iter().find_map(|e| with(e, "installed"))))
}

/// A command written into the settings by hand. No shell runs it.
fn custom(command: &str, file: &Path, line: Option<u32>) -> Choice {
    let path = file.display().to_string();
    let at = line.unwrap_or(1).to_string();
    let words = words(command);
    let names_file = words.iter().any(|w| w.contains("{file}"));
    let mut argv: Vec<String> = words
        .iter()
        .map(|w| w.replace("{line}", &at).replace("{file}", &path))
        .collect();
    if !names_file {
        argv.push(path);
    }
    Choice {
        id: None,
        name: words.first().cloned().unwrap_or_default(),
        why: "setting",
        argv,
    }
}

fn args(goto: Goto, file: &Path, line: Option<u32>) -> Vec<String> {
    let p = file.display().to_string();
    let Some(l) = line else { return vec![p] };
    match goto {
        Goto::Flag => vec!["-g".into(), format!("{p}:{l}")],
        Goto::Colon => vec![format!("{p}:{l}")],
        Goto::LineFlag => vec!["--line".into(), l.to_string(), p],
        Goto::Dash => vec!["-l".into(), l.to_string(), p],
        Goto::Plus => vec![format!("+{l}"), p],
    }
}

/// An editor's command here: on PATH, or inside its app on macOS.
pub fn locate(e: &Editor) -> Option<PathBuf> {
    on_path(e.id).or_else(|| {
        let app = e.app.filter(|_| cfg!(target_os = "macos"))?;
        let home = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"));
        [Some(PathBuf::from("/Applications")), home]
            .into_iter()
            .flatten()
            .map(|dir| dir.join(app))
            .find(|p| p.is_file())
    })
}

/// What the settings, git and the shell say, for this checkout.
pub fn said(home: &Path, repo: &braid_git::Repo) -> Result<Said, String> {
    let settings = braid_ws::Settings::load(home).map_err(|e| e.to_string())?;
    Ok(Said {
        setting: settings.editor,
        git: repo.config("core.editor").ok().flatten(),
        visual: std::env::var("VISUAL").ok(),
    })
}

pub async fn get(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let home = app.home.clone();
    read(&t, move |r| Ok(describe(&home, r))).await
}

fn describe(home: &Path, repo: &braid_git::Repo) -> serde_json::Value {
    let (said, problem) = match said(home, repo) {
        Ok(s) => (s, None),
        Err(e) => (Said::default(), Some(e)),
    };
    let auto = Said {
        setting: None,
        ..said.clone()
    };
    let name = |s: &Said| choose(s, Path::new(""), None, locate).ok().flatten();
    let show = |c: Option<Choice>| c.map(|c| json!({ "id": c.id, "name": c.name, "why": c.why }));
    json!({
        "setting": said.setting,
        "uses": show(name(&said)),
        "automatic": show(name(&auto)),
        "problem": problem,
        "file": braid_ws::Settings::path(home),
        "editors": EDITORS.iter()
            .map(|e| json!({ "id": e.id, "name": e.name, "installed": locate(e).is_some() }))
            .collect::<Vec<_>>(),
    })
}

#[derive(Deserialize)]
pub struct EditorIn {
    /// An editor Braid knows, or null to let Braid pick. A command of
    /// one's own is written into the file by hand: the app can't set a
    /// program to run.
    editor: Option<String>,
}

pub async fn set(
    State(app): State<Arc<AppState>>,
    UrlPath((ws, repo)): UrlPath<(String, String)>,
    Query(at): Query<At>,
    Json(b): Json<EditorIn>,
) -> Response {
    let t = match target(&app, &ws, &repo, at.wt).await {
        Ok(t) => t,
        Err(r) => return r,
    };
    let known = |id: &String| EDITORS.iter().any(|e| e.id == id);
    if b.editor.as_ref().is_some_and(|id| !known(id)) {
        return err(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Braid doesn't know that editor.",
        );
    }
    let home = app.home.clone();
    let value = b.editor.map(toml::Value::from);
    let saved =
        tokio::task::spawn_blocking(move || braid_ws::settings::set(&home, "editor", value)).await;
    match saved {
        Ok(Ok(())) => {
            let home = app.home.clone();
            read(&t, move |r| Ok(describe(&home, r))).await
        }
        Ok(Err(e)) => err(StatusCode::UNPROCESSABLE_ENTITY, &e.to_string()),
        Err(e) => err(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(setting: &str, git: &str, visual: &str) -> Said {
        let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
        Said {
            setting: some(setting),
            git: some(git),
            visual: some(visual),
        }
    }

    #[test]
    fn the_setting_wins_then_git_then_visual_then_what_is_here() {
        let file = Path::new("/w/a b.ts");
        let here = |ids: &'static [&'static str]| {
            move |e: &Editor| {
                ids.contains(&e.id)
                    .then(|| PathBuf::from(format!("/bin/{}", e.id)))
            }
        };
        let all = here(&["code", "zed", "subl", "idea", "mate"]);
        let run = |s: &Said| {
            let c = choose(s, file, Some(12), all).unwrap().unwrap();
            (c.why, c.argv.join("|"))
        };
        let is = |why: &'static str, argv: &str| (why, argv.to_string());
        assert_eq!(
            run(&said("zed", "code --wait", "subl")),
            is("setting", "/bin/zed|/w/a b.ts:12")
        );
        assert_eq!(
            run(&said("", "code --wait", "subl")),
            is("core.editor", "/bin/code|-g|/w/a b.ts:12")
        );
        let quoted = "'/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl' -n -w";
        assert_eq!(
            run(&said("", quoted, "idea")),
            is("core.editor", "/bin/subl|/w/a b.ts:12")
        );
        // An editor for the terminal can't open a window; the next one can.
        assert_eq!(
            run(&said("", "vim", "idea --wait")),
            is("VISUAL", "/bin/idea|--line|12|/w/a b.ts")
        );
        assert_eq!(
            run(&said("", "nvim", "emacs -nw")),
            is("installed", "/bin/code|-g|/w/a b.ts:12")
        );

        // A command of one's own runs as written, without a shell.
        assert_eq!(
            run(&said("my-ed --at={line} \"{file}\" ;rm", "", "")),
            is("setting", "my-ed|--at=12|/w/a b.ts|;rm")
        );
        assert_eq!(run(&said("my-ed", "", "")).1, "my-ed|/w/a b.ts");

        // Set but missing is said, not silently replaced.
        let e = choose(&said("cursor", "", ""), file, None, all).unwrap_err();
        assert!(e.contains("Cursor"), "{e}");
        let none = here(&[]);
        assert_eq!(choose(&said("", "code", ""), file, None, none), Ok(None));
    }

    #[test]
    fn command_lines_split_as_a_shell_does() {
        assert_eq!(
            words(r#"a 'b c' "d \" e" f\ g ''"#),
            ["a", "b c", "d \" e", "f g", ""]
        );
        assert!(words("  ").is_empty());
    }
}
