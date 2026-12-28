//! Small helpers shared by the commands of this crate.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Result};

/// The user can fix this by giving another link, so `lm init` asks again.
#[derive(Debug)]
pub struct Refused(pub String);

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub fn refused(message: impl Into<String>) -> anyhow::Error {
    Refused(message.into()).into()
}

pub fn is_refused(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<Refused>())
}

/// A folder typed by the user: `~/x`, absolute, or relative to the current folder.
pub fn folder(ctx: &Ctx, text: &str) -> Result<PathBuf> {
    if text == "~" || text.starts_with("~/") {
        return Ok(ctx.paths.expand(text));
    }
    Ok(std::path::absolute(text)?.components().collect())
}

/// Whether `path` is missing or an empty folder.
pub fn is_free(path: &Path) -> Result<bool> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(path.symlink_metadata().is_err())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => Ok(false),
        Err(error) => Err(lm_core::anyhow!("cannot read {}: {error}", path.display())),
    }
}
