//! What this machine and the repo agreed on at the last sync.
//!
//! It answers who changed something: save records only changes made here, and
//! apply notices files changed here before replacing them. Without an entry
//! nothing counts as deleted, so a machine that never applied removes nothing.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{fsx, paths::Paths, state::List};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Record {
    /// Repo commit of the last sync.
    pub commit: Option<String>,
    /// Fingerprint per file, by `Entry::key`.
    pub files: BTreeMap<String, String>,
    /// Items of each list that were both in the repo and on this machine.
    pub lists: BTreeMap<List, BTreeSet<String>>,
    /// By path relative to `~`.
    pub secrets: BTreeMap<String, SecretPrint>,
    #[serde(skip)]
    path: PathBuf,
}

/// SHA-256 of both forms of a secret. Encrypting twice never gives the same
/// bytes, so each side is compared with its own form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretPrint {
    /// Of the live file, to see a change here.
    pub plain: String,
    /// Of the encrypted file, to see a change in the repo without the passphrase.
    pub locked: String,
}

/// Which side changed since the last sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    /// Both sides are equal.
    Same,
    /// Changed, added or deleted on this machine.
    Here,
    /// Changed, added or deleted in the repo.
    Repo,
    /// Both sides changed, or they differ and were never synced.
    Both,
}

/// Compares three versions of one thing. None means it does not exist.
pub fn side<T: PartialEq>(last: Option<&T>, here: Option<&T>, repo: Option<&T>) -> Side {
    match () {
        () if here == repo => Side::Same,
        // Never synced: a missing side has not received it yet.
        () if last.is_none() && repo.is_none() => Side::Here,
        () if last.is_none() && here.is_none() => Side::Repo,
        () if last == repo => Side::Here,
        () if last == here => Side::Repo,
        () => Side::Both,
    }
}

impl Record {
    pub fn load(paths: &Paths) -> Result<Self> {
        let path = paths.state().join("sync.json");
        let mut record = if path.exists() {
            let text = std::fs::read_to_string(&path)?;
            serde_json::from_str(&text).with_context(|| format!("{} is damaged", paths.tilde(&path)))?
        } else {
            Self::default()
        };
        record.path = path;
        Ok(record)
    }

    pub fn write(&self) -> Result<()> {
        // Hashes of secrets are not public knowledge.
        fsx::write_atomic(&self.path, serde_json::to_string_pretty(self)?.as_bytes(), Some(0o600))
    }

    /// Call after a sync for each file, with the fingerprints both sides have
    /// now. Sides that still differ keep the old entry, so they stay reported.
    pub fn settle(&mut self, key: &str, here: Option<&String>, repo: Option<&String>) {
        if here != repo {
            return;
        }
        match here {
            Some(fingerprint) => drop(self.files.insert(key.to_owned(), fingerprint.clone())),
            None => drop(self.files.remove(key)),
        }
    }

    /// Call after a sync for each list. An item that failed to install was never
    /// on both sides, so it is not remembered and never counts as removed here.
    /// One that was, and is left on one side, stays known. Otherwise the next save
    /// would take one removed in the repo for new, or forget a removal here.
    pub fn settle_list(&mut self, list: List, here: &BTreeSet<String>, repo: &BTreeSet<String>) {
        let last = self.lists.remove(&list).unwrap_or_default();
        self.lists.insert(list, &(here & repo) | &(&last & &(here | repo)));
    }

    /// The list the repo should hold after a save: the repo's own items, plus
    /// what was added here, minus what was removed here since the last sync.
    pub fn merge_list(
        &self,
        list: List,
        here: &BTreeSet<String>,
        repo: &BTreeSet<String>,
    ) -> BTreeSet<String> {
        let nothing = BTreeSet::new();
        let last = self.lists.get(&list).unwrap_or(&nothing);
        let removed = last - here;
        let added = here - last;
        &(repo - &removed) | &added
    }
}
