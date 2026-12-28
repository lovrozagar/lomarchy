//! Files stored encrypted in the config repo.

use lm_core::{Config, Ctx, Def, Record, Result, Side};
use serde::Serialize;

/// One secret and which side changed. Finding out never needs the passphrase.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// Relative to `~`.
    pub path: String,
    pub side: Side,
}

/// What `apply` did with the secrets.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Applied {
    pub restored: Vec<String>,
    /// Path and reason, such as a wrong passphrase or no terminal.
    pub skipped: Vec<(String, String)>,
}

pub fn commands() -> Vec<Def> {
    vec![]
}

/// Every tracked secret that differs from the last sync.
pub fn changes(_ctx: &Ctx, _config: &Config, _record: &Record) -> Result<Vec<Change>> {
    Ok(vec![])
}

/// Encrypts what changed here into the repo and updates the record, which the
/// caller writes. Returns the paths. Never asks.
pub fn save(_ctx: &Ctx, _config: &Config, _record: &mut Record) -> Result<Vec<String>> {
    Ok(vec![])
}

/// Decrypts what changed in the repo and updates the record, which the caller
/// writes. Asks for the passphrase once, only when something must be decrypted.
/// `keep` are paths the user chose to leave as they are here. Files it replaces
/// are first copied below `backup`, with mode 0600.
pub fn apply(
    _ctx: &Ctx,
    _config: &Config,
    _record: &mut Record,
    _keep: &[String],
    _backup: Option<&std::path::Path>,
) -> Result<Applied> {
    Ok(Applied::default())
}
