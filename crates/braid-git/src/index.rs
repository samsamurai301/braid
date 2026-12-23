//! An index of Braid's own, so that neither the person's index nor their
//! files change while it reads or puts something together.

use std::path::Path;

use crate::run::{Exec, Output, exec_command};
use crate::{Error, Repo, Result};

/// An index file in a folder nothing else uses, gone when this is.
pub(crate) struct TempIndex {
    dir: tempfile::TempDir,
    file: String,
}

impl TempIndex {
    /// Without entries: git makes the file.
    pub(crate) fn empty() -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix("braid-index-")
            .tempdir()
            .map_err(|e| Error::Invalid(format!("Braid couldn't make a temporary index: {e}")))?;
        let file = dir.path().join("index").display().to_string();
        Ok(Self { dir, file })
    }

    /// With the entries of the index at `path`, if there is one yet.
    pub(crate) fn copy_of(path: &Path) -> Result<Self> {
        let index = Self::empty()?;
        if path.exists() {
            copy(path, &index.dir.path().join("index"))
                .map_err(|e| Error::Invalid(format!("Braid couldn't copy the index: {e}")))?;
        }
        Ok(index)
    }
}

/// Copies the index at `from`, with the time it was written.
///
/// Git goes by a file's size and time to say it hasn't changed, except when
/// the file is as new as the index: then it reads it, because an edit in the
/// same second leaves both the same. In a copy with a later time no file is
/// that new, and git would miss such an edit.
pub(crate) fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    // Read first: should git replace the index meanwhile, a time too early
    // only has it read more files.
    let written = std::fs::metadata(from)?.modified()?;
    std::fs::copy(from, to)?;
    std::fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(written)
}

impl Repo {
    /// A copy of this checkout's index as it is now.
    pub(crate) fn index_copy(&self) -> Result<TempIndex> {
        TempIndex::copy_of(&self.git_dir()?.join("index"))
    }

    /// Runs a command that reads and writes `index` in place of the
    /// person's. Its exit code is left to the caller. Whoever watches isn't
    /// told: `git add -u` in a list would say everything was staged. The few
    /// that write files say so themselves.
    pub(crate) fn exec_in(
        &self,
        index: &TempIndex,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Output> {
        let opts = Exec {
            input,
            env: &[("GIT_INDEX_FILE", index.file.as_str())],
            ..Exec::default()
        };
        exec_command(self.command(args), opts)
    }

    /// As [`Repo::exec_in`], where a failure is an error.
    pub(crate) fn on_index(
        &self,
        index: &TempIndex,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Result<Output> {
        self.exec_in(index, args, input)?.check(self, args)
    }
}
