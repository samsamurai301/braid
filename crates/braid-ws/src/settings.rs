//! `~/.braid/settings.toml`: what a person sets about Braid on this
//! machine. They edit it too, so a key Braid doesn't know is read without
//! complaint, and a change made from the app touches its own line only.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Error, Result, io_err, write_atomic};

const SETTINGS_FILE: &str = "settings.toml";

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The editor files open in: one Braid knows (`code`, `zed`…), or a
    /// command, with `{file}` and `{line}` in it. None: Braid picks.
    pub editor: Option<String>,
    /// False: Braid doesn't open the agents' session files to count usage.
    pub usage: Option<bool>,
    /// Minutes between background fetches. None or 0, the default: Braid
    /// contacts a remote only when it's asked to.
    pub fetch_every_minutes: Option<u32>,
}

impl Settings {
    pub fn path(home: &Path) -> PathBuf {
        home.join(SETTINGS_FILE)
    }

    pub fn load(home: &Path) -> Result<Self> {
        let path = Self::path(home);
        toml::from_str(&read(&path)?).map_err(|source| Error::Parse { path, source })
    }
}

/// Sets one top-level key, or removes it with None, and leaves the rest of
/// the file, comments included, as it is.
pub fn set(home: &Path, key: &str, value: Option<toml::Value>) -> Result<()> {
    let path = Settings::path(home);
    let old = read(&path)?;
    let parse = |text: &str| -> Result<toml::Table> {
        toml::from_str(text).map_err(|source| Error::Parse {
            path: path.clone(),
            source,
        })
    };
    let mut want = parse(&old)?;
    match &value {
        Some(v) => want.insert(key.to_string(), v.clone()),
        None => want.remove(key),
    };
    let edited = with_line(&old, key, value.as_ref());
    // A value over many lines isn't one line to replace: write it all anew.
    let text = match parse(&edited) {
        Ok(t) if t == want => edited,
        _ => toml::to_string_pretty(&want)?,
    };
    std::fs::create_dir_all(home).map_err(io_err(home))?;
    write_atomic(&path, &text)
}

fn read(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(source) => Err(Error::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// `text` with `key`'s line replaced, added after the last key outside a
/// table, or taken out.
fn with_line(text: &str, key: &str, value: Option<&toml::Value>) -> String {
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let tables = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let names = |l: &str| l.split_once('=').is_some_and(|(k, _)| k.trim() == key);
    let at = lines[..tables].iter().position(|l| names(l));
    match (at, value.map(|v| format!("{key} = {v}"))) {
        (Some(i), Some(line)) => lines[i] = line,
        (Some(i), None) => {
            lines.remove(i);
        }
        (None, Some(line)) => {
            let set = |l: &String| !l.trim().is_empty() && !l.trim_start().starts_with('#');
            let after = lines[..tables].iter().rposition(set).map_or(0, |i| i + 1);
            lines.insert(after, line);
        }
        (None, None) => {}
    }
    lines.iter().map(|l| format!("{l}\n")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_leaves_the_rest_of_the_file_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("braid");
        assert_eq!(Settings::load(&home).unwrap(), Settings::default());
        let text = |v: &str| Some(toml::Value::from(v));
        set(&home, "editor", text("zed")).unwrap();
        assert_eq!(
            Settings::load(&home).unwrap().editor.as_deref(),
            Some("zed")
        );

        let theirs =
            "# mine\nusage = false\nfuture = [1, 2]\n\n[radar]\neditor = \"not this one\"\n";
        std::fs::write(Settings::path(&home), theirs).unwrap();
        assert_eq!(Settings::load(&home).unwrap().editor, None);
        set(&home, "editor", text("a \"b\" {file}")).unwrap();
        assert_eq!(
            Settings::load(&home).unwrap().editor.as_deref(),
            Some("a \"b\" {file}")
        );
        let now = std::fs::read_to_string(Settings::path(&home)).unwrap();
        assert!(
            now.starts_with("# mine\nusage = false\nfuture = [1, 2]\n"),
            "{now}"
        );
        assert!(
            now.ends_with("[radar]\neditor = \"not this one\"\n"),
            "{now}"
        );
        set(&home, "editor", text("code")).unwrap();
        set(&home, "editor", None).unwrap();
        let back = std::fs::read_to_string(Settings::path(&home)).unwrap();
        assert_eq!(back, theirs);

        // A value over several lines, and a file that isn't TOML.
        std::fs::write(
            Settings::path(&home),
            "editor = \"\"\"a\nb\"\"\"\nusage = true\n",
        )
        .unwrap();
        set(&home, "editor", text("subl")).unwrap();
        let now = std::fs::read_to_string(Settings::path(&home)).unwrap();
        assert_eq!(now, "editor = \"subl\"\nusage = true\n");
        std::fs::write(Settings::path(&home), "editor = \n").unwrap();
        assert!(matches!(Settings::load(&home), Err(Error::Parse { .. })));
        assert!(set(&home, "editor", None).is_err(), "never overwritten");
    }
}
