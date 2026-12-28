//! Config repo to machine: apply, backup, install and patch.

mod apply;
mod backup;
mod clones;
mod files;
mod installers;
mod lists;
mod packages;
mod patches;
mod plan;
mod settle;
mod system;
mod theme;
mod work;

use lm_core::{Config, Ctx, Def, Result, Section};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Part {
    /// Your files and secrets
    Files,
    /// System files, units and patches
    System,
    /// Packages, services, groups, extensions, flatpaks and mise tools
    Packages,
    /// Git repos cloned into your home folder
    Clones,
    /// Apps from outside pacman
    Installers,
    /// Theme and wallpaper
    Theme,
}

#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    /// Only these parts, or all when empty.
    pub only: Vec<Part>,
    pub skip: Vec<Part>,
}

impl ApplyOptions {
    fn has(&self, part: Part) -> bool {
        (self.only.is_empty() || self.only.contains(&part)) && !self.skip.contains(&part)
    }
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
    /// Its script has no `--check`, so nothing was run.
    CannotCheck,
}

pub fn commands() -> Vec<Def> {
    vec![
        Def { section: Section::Sync, build: apply::command, run: apply::main },
        Def { section: Section::Config, build: installers::command, run: installers::main },
        Def { section: Section::Config, build: patches::command, run: patches::main },
        Def { section: Section::Config, build: backup::command, run: backup::main },
    ]
}

/// Everything `lm apply` does. With `--dry-run` it lists the changes only.
pub fn apply(ctx: &Ctx, options: &ApplyOptions) -> Result<Report> {
    apply::run(ctx, options).map(|outcome| outcome.report)
}

/// Runs `<patch> --check` for each patch.
pub fn patches(ctx: &Ctx, config: &Config) -> Result<Vec<Patch>> {
    patches::all(ctx, config)
}
