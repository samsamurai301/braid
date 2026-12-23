//! The person's own settings, in `~/.braid/settings.toml`. Every part of
//! Braid reads the keys it knows and leaves the rest of the file as it is,
//! comments included.

use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, value};

use crate::{Error, Result, io_err, write_atomic};

pub const SETTINGS_FILE: &str = "settings.toml";

const GIT: &str = "git";
const FETCH_EVERY: &str = "fetch_every_minutes";

#[derive(Debug, Clone)]
pub struct Settings {
    path: PathBuf,
    doc: DocumentMut,
}

impl Settings {
    /// What the file says; everything is at its default when there is none.
    pub fn load(home: &Path) -> Result<Self> {
        let path = home.join(SETTINGS_FILE);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(source) => return Err(Error::Io { path, source }),
        };
        match text.parse::<DocumentMut>() {
            Ok(doc) => Ok(Self { path, doc }),
            Err(e) => Err(Error::Invalid {
                path,
                reason: e.to_string().trim().to_string(),
            }),
        }
    }

    /// Minutes between background fetches; None, the default, is never.
    pub fn fetch_every(&self) -> Result<Option<u32>> {
        let Some(item) = self.doc.get(GIT).and_then(|git| git.get(FETCH_EVERY)) else {
            return Ok(None);
        };
        match item.as_integer().map(u32::try_from) {
            Some(Ok(0)) => Ok(None),
            Some(Ok(minutes)) => Ok(Some(minutes)),
            _ => Err(Error::Invalid {
                path: self.path.clone(),
                reason: format!("{GIT}.{FETCH_EVERY} has to be a whole number of minutes"),
            }),
        }
    }

    pub fn set_fetch_every(&mut self, minutes: Option<u32>) -> Result<()> {
        let git = self
            .doc
            .entry(GIT)
            .or_insert_with(|| Item::Table(Table::new()));
        let Some(git) = git.as_table_like_mut() else {
            return Err(Error::Invalid {
                path: self.path.clone(),
                reason: format!("{GIT} has to be a table"),
            });
        };
        match minutes.filter(|m| *m > 0) {
            Some(m) => {
                git.insert(FETCH_EVERY, value(i64::from(m)));
            }
            None => {
                git.remove(FETCH_EVERY);
            }
        }
        Ok(())
    }

    pub fn save(&self) -> Result<()> {
        if let Some(home) = self.path.parent() {
            std::fs::create_dir_all(home).map_err(io_err(home))?;
        }
        write_atomic(&self.path, &self.doc.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_fetched_until_it_is_asked_for() {
        let home = tempfile::tempdir().unwrap();
        let mut s = Settings::load(home.path()).unwrap();
        assert_eq!(s.fetch_every().unwrap(), None);
        s.set_fetch_every(Some(15)).unwrap();
        s.save().unwrap();
        let mut s = Settings::load(home.path()).unwrap();
        assert_eq!(s.fetch_every().unwrap(), Some(15));
        s.set_fetch_every(None).unwrap();
        s.save().unwrap();
        let s = Settings::load(home.path()).unwrap();
        assert_eq!(s.fetch_every().unwrap(), None);
    }

    #[test]
    fn the_rest_of_the_file_stays_as_it_is() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(SETTINGS_FILE);
        let text = "# mine\n[usage]\ncodex = true # on purpose\n\n[git]\nlater = \"x\"\n";
        std::fs::write(&file, text).unwrap();
        let mut s = Settings::load(home.path()).unwrap();
        assert_eq!(s.fetch_every().unwrap(), None);
        s.set_fetch_every(Some(5)).unwrap();
        s.save().unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!("{text}fetch_every_minutes = 5\n")
        );
        let mut s = Settings::load(home.path()).unwrap();
        s.set_fetch_every(Some(0)).unwrap();
        s.save().unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    #[test]
    fn a_file_it_cannot_read_is_never_written_over() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join(SETTINGS_FILE);
        std::fs::write(&file, "git = \n").unwrap();
        let e = Settings::load(home.path()).unwrap_err().to_string();
        assert!(e.contains("settings.toml is not valid"), "{e}");

        std::fs::write(&file, "[git]\nfetch_every_minutes = \"often\"\n").unwrap();
        let s = Settings::load(home.path()).unwrap();
        let e = s.fetch_every().unwrap_err().to_string();
        assert!(e.contains("whole number of minutes"), "{e}");

        std::fs::write(&file, "git = 3\n").unwrap();
        let mut s = Settings::load(home.path()).unwrap();
        assert!(s.set_fetch_every(Some(5)).is_err());
    }
}
