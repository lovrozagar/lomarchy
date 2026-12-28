//! Config repo to machine: apply, backup, install and patch.

use lm_core::{Config, Ctx, Def, Result};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Part {
    Files,
    System,
    Packages,
    Clones,
    Installers,
    Theme,
}

#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    /// Only these parts, or all when empty.
    pub only: Vec<Part>,
    pub skip: Vec<Part>,
}

/// Whether anything failed. Failures were already printed.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    pub changed: usize,
    pub failed: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Patch {
    pub name: String,
    pub state: PatchState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatchState {
    Applied,
    /// Its script or hook is not installed.
    Missing,
    /// `--check` says it no longer fits the installed Omarchy.
    Broken,
}

pub fn commands() -> Vec<Def> {
    vec![]
}

/// Everything `lm apply` does. With `--dry-run` it lists the changes only.
pub fn apply(_ctx: &Ctx, _options: &ApplyOptions) -> Result<Report> {
    lm_core::bail!("apply is not built yet")
}

/// Runs `<patch> --check` for each patch.
pub fn patches(_ctx: &Ctx, _config: &Config) -> Result<Vec<Patch>> {
    Ok(vec![])
}
