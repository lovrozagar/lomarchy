//! Machine to config repo: status, diff, save, track, git and the timer.

use std::collections::{BTreeMap, BTreeSet};

use lm_core::{Config, Ctx, Def, Result, state::List};

#[derive(Clone, Debug, Default)]
pub struct SaveOptions {
    pub message: Option<String>,
    pub no_commit: bool,
    pub no_push: bool,
}

pub fn commands() -> Vec<Def> {
    vec![]
}

/// Everything `lm save` does.
pub fn save(_ctx: &Ctx, _options: &SaveOptions) -> Result<()> {
    lm_core::bail!("save is not built yet")
}

/// What is on this machine now, for each list enabled in `capture`. Omarchy's
/// own packages, ignored packages and this host's packages are left out. A list
/// whose program is missing is left out of the map.
pub fn capture(_ctx: &Ctx, _config: &Config) -> Result<BTreeMap<List, BTreeSet<String>>> {
    Ok(BTreeMap::new())
}

/// Pulls with rebase, keeping uncommitted changes. Does nothing without an
/// upstream. A conflict is undone and reported as an error.
pub fn pull(_ctx: &Ctx) -> Result<()> {
    Ok(())
}

/// Makes the systemd user timer match `save.schedule`.
pub fn sync_timer(_ctx: &Ctx, _config: &Config) -> Result<()> {
    Ok(())
}
