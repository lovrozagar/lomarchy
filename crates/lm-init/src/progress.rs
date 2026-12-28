//! What an interrupted `lm init` still has to do.

use std::{fs, io::ErrorKind, path::PathBuf};

use lm_core::{Ctx, Result, fsx};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Progress {
    pub repo: PathBuf,
    pub host: String,
    pub step: Step,
    /// The upstream given with `--remote`.
    pub remote: Option<String>,
    /// Ticked files that have to be stored encrypted.
    pub secrets: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    /// A new config: the first save.
    Save,
    /// A new config: the upstream.
    Upstream,
    /// An existing config.
    Apply,
}

fn file(ctx: &Ctx) -> PathBuf {
    ctx.paths.state().join("init.json")
}

impl Progress {
    /// None when nothing is left, or when the file is not readable.
    pub fn load(ctx: &Ctx) -> Option<Self> {
        serde_json::from_slice(&fs::read(file(ctx)).ok()?).ok()
    }

    pub fn write(&self, ctx: &Ctx) -> Result<()> {
        fsx::write_atomic(&file(ctx), &serde_json::to_vec_pretty(self)?, None)
    }

    pub fn clear(ctx: &Ctx) -> Result<()> {
        match fs::remove_file(file(ctx)) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }
}
