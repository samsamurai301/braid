use std::path::PathBuf;

use crate::{Error, Result};

/// Where Braid keeps its local data: `$BRAID_HOME`, or `~/.braid`.
pub fn braid_home() -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os("BRAID_HOME").filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or(Error::NoHome)?;
    Ok(PathBuf::from(home).join(".braid"))
}
