//! Results of recent searches. Only one source can look up a torrent by id, so
//! this is how `info`, `magnet`, `download` and `play` find the others.

use std::path::PathBuf;

use anyhow::Result;
use lm_core::{Ctx, fsx};

use crate::sources::SearchResult;

const KEPT: usize = 1000;

fn path(ctx: &Ctx) -> PathBuf {
    crate::state(ctx).join("results.json")
}

/// The remembered results, newest first. A damaged file counts as empty.
pub fn load(ctx: &Ctx) -> Vec<SearchResult> {
    std::fs::read(path(ctx)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

/// Remembers `results`, unless this is a dry run.
pub fn save(ctx: &Ctx, results: &[SearchResult]) -> Result<()> {
    if ctx.opts.dry_run || results.is_empty() {
        return Ok(());
    }
    let mut all = results.to_vec();
    let new = |old: &SearchResult| !results.iter().any(|r| r.handle() == old.handle());
    all.extend(load(ctx).into_iter().filter(new));
    all.truncate(KEPT);
    fsx::write_atomic(&path(ctx), &serde_json::to_vec(&all)?, Some(0o600))
}

/// A remembered result by what `info` accepts, or by its info hash.
pub fn find(ctx: &Ctx, id: &str) -> Option<SearchResult> {
    load(ctx).into_iter().find(|r| r.handle() == id || r.info_hash.eq_ignore_ascii_case(id))
}
