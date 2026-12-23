//! An index of Braid's own, so that neither the person's index nor their
//! files change while it reads or puts something together.

use std::path::Path;

use crate::run::{Exec, Output};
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
            std::fs::copy(path, index.dir.path().join("index"))
                .map_err(|e| Error::Invalid(format!("Braid couldn't copy the index: {e}")))?;
        }
        Ok(index)
    }
}

impl Repo {
    /// A copy of this checkout's index as it is now.
    pub(crate) fn index_copy(&self) -> Result<TempIndex> {
        TempIndex::copy_of(&self.git_dir()?.join("index"))
    }

    /// Runs a command that reads and writes `index` in place of the
    /// person's. Its exit code is left to the caller.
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
        self.exec(args, opts)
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
