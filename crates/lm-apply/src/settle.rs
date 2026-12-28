//! Writing down what this machine and the repo agree on after an apply.

use std::collections::BTreeSet;

use lm_core::{
    Record, Result,
    tracked::{self, Entry, Scope},
};

use crate::work::Work;

/// Reads both sides again and records what is really equal now. System files
/// are left out when their part was skipped, or their reload or patch failed.
pub fn all(work: &mut Work, system: bool, full: bool) -> Result<()> {
    let entries = tracked::entries(work.ctx, &work.config, &work.record)?;
    let held = std::mem::take(&mut work.held);
    files(&mut work.record, &entries, |entry| match entry.scope {
        Scope::Home => true,
        Scope::System => system && !held.contains(&entry.path),
    });
    let here = lm_sync::capture(work.ctx, &work.config)?;
    for (list, here) in here {
        work.record.settle_list(list, &here, &list.read(&work.repo)?);
    }
    if full {
        work.record.commit = work.ctx.git()?.head();
    }
    Ok(())
}

fn files(record: &mut Record, entries: &[Entry], ready: impl Fn(&Entry) -> bool) {
    // A file that is gone on both sides, or no longer tracked, must be forgotten:
    // a new file with the same content would look deleted in the repo.
    let known: BTreeSet<_> = entries.iter().map(|entry| &entry.key).collect();
    record.files.retain(|key, _| known.contains(key));
    for entry in entries.iter().filter(|entry| !entry.skipped() && ready(entry)) {
        record.settle(&entry.key, entry.here_print.as_ref(), entry.repo_print.as_ref());
    }
}
