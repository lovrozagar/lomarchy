//! Files stored encrypted in the config repo.

mod commands;
mod crypt;
mod live;
mod passphrase;
mod store;
mod sync;
#[cfg(test)]
mod tests;

use lm_core::{Config, Ctx, Record, Result, Side};
use serde::Serialize;

pub use commands::commands;

/// One secret and which side changed. Finding out never needs the passphrase.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Change {
    /// Relative to `~`.
    pub path: String,
    pub side: Side,
}

/// What `apply` did with the secrets. In a dry run, what it would do.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Applied {
    pub restored: Vec<String>,
    /// Deleted here after a backup, because another machine deleted them.
    pub removed: Vec<String>,
    /// Path and reason, such as a wrong passphrase or no terminal.
    pub skipped: Vec<(String, String)>,
    /// Left encrypted, because Enter was pressed instead of a passphrase.
    pub declined: Vec<String>,
}

/// Every tracked secret that differs from the last sync. One that cannot be
/// read is a warning, never a change.
pub fn changes(ctx: &Ctx, config: &Config, record: &Record) -> Result<Vec<Change>> {
    sync::changes(ctx, config, record)
}

/// Whether [`save`] will save secrets: not without a key, because its passphrase
/// was skipped. Fails when it cannot encrypt, so a caller can stop before it
/// changes anything.
pub fn check(ctx: &Ctx, config: &Config) -> Result<bool> {
    let paths = sync::tracked(config);
    if paths.is_empty() {
        return Ok(true);
    }
    let saves = sync::check(&store::Store::open(ctx)?, config, &ctx.record()?, &paths)?.is_some();
    if !saves {
        ctx.ui.warn("secrets are not saved, because there is no key for them; lm secret init makes one");
    }
    Ok(saves)
}

/// Encrypts what changed here into the repo and updates the record, which the
/// caller writes. Returns the paths. Never asks. The secrets part of the record
/// is also written at once, so a save that stops halfway continues next time.
pub fn save(ctx: &Ctx, config: &Config, record: &mut Record) -> Result<Vec<String>> {
    sync::save(ctx, config, record)
}

/// Decrypts what changed in the repo and updates the record, which the caller
/// writes. Asks for the passphrase once, only when something must be decrypted.
/// `keep` are paths the user chose to leave as they are here; if both sides had
/// changed, the next save stores the version from here. Files it replaces are
/// first copied below `backup`, with mode 0600. Without `backup` it deletes
/// nothing.
pub fn apply(
    ctx: &Ctx,
    config: &Config,
    record: &mut Record,
    keep: &[String],
    backup: Option<&std::path::Path>,
) -> Result<Applied> {
    let mut ask = |attempt| passphrase::ask(ctx, attempt, "Secrets passphrase (Enter to skip):");
    let ask: Option<passphrase::Ask> = if ctx.ui.has_terminal() { Some(&mut ask) } else { None };
    sync::apply(ctx, config, record, keep, backup, ask)
}
