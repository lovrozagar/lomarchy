//! The tracked files as save, status, diff and track see them, and copying them
//! into the repo.

use std::{fs, io::ErrorKind, os::unix::fs::PermissionsExt, path::Path};

use lm_core::{
    Context, Record, Result, Side, fsx,
    tracked::{Entry, Scan, Scope, shown},
};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Change {
    New,
    Changed,
    Deleted,
}

impl Change {
    pub fn word(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::Changed => "changed",
            Self::Deleted => "deleted",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct FileChange {
    /// `~/.bashrc` or `/etc/hosts`.
    pub path: String,
    pub side: Side,
    pub change: Change,
}

impl FileChange {
    pub fn of(entry: &Entry) -> Self {
        let change = match (entry.side, &entry.here_print, &entry.repo_print) {
            (Side::Here, _, None) | (Side::Repo, None, _) => Change::New,
            (Side::Here, None, _) | (Side::Repo, _, None) => Change::Deleted,
            _ => Change::Changed,
        };
        Self { path: shown(entry.scope, &entry.path), side: entry.side, change }
    }
}

/// What save cannot decide: files changed on both sides, and files whose
/// place in the repo is taken by something this machine has not received.
pub fn conflicts(found: &Scan) -> Vec<String> {
    let waiting: Vec<_> = found.entries.iter().filter(|entry| entry.side == Side::Repo).collect();
    let blocked = |entry: &Entry| {
        entry.here_print.is_some()
            && waiting
                .iter()
                .any(|other| entry.repo.starts_with(&other.repo) || other.repo.starts_with(&entry.repo))
    };
    found
        .entries
        .iter()
        .filter(|entry| entry.side == Side::Both || (entry.side == Side::Here && blocked(entry)))
        .map(|entry| shown(entry.scope, &entry.path))
        .collect()
}

pub fn too_large(found: &Scan) -> Vec<TooLarge> {
    found
        .entries
        .iter()
        .filter(|entry| entry.too_large)
        .map(|entry| TooLarge {
            path: shown(entry.scope, &entry.path),
            size: fs::metadata(&entry.here).map_or(0, |meta| meta.len()),
        })
        .collect()
}

pub fn changes(found: &Scan, side: impl Fn(Side) -> bool) -> Vec<FileChange> {
    let entries = found.entries.iter().filter(|entry| side(entry.side)).map(FileChange::of);
    let stale = found.stale.iter().filter(|_| side(Side::Here)).map(|stale| FileChange {
        path: shown(stale.scope, &stale.path),
        side: Side::Here,
        change: Change::Deleted,
    });
    entries.filter(|change| change.side != Side::Same).chain(stale).collect()
}

/// Tracked, but this user may not read it.
#[derive(Clone, Debug, Serialize)]
pub struct Unreadable {
    pub path: String,
    pub reason: String,
}

pub fn unreadable(found: &Scan) -> Vec<Unreadable> {
    let all = found.unreadable.iter();
    all.map(|item| Unreadable { path: shown(item.scope, &item.path), reason: item.reason.clone() })
        .collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct TooLarge {
    pub path: String,
    pub size: u64,
}

/// Deletes what a killed `lm` left behind.
pub fn remove_leftovers(repo: &Path) -> Result<()> {
    for name in ["home", "hosts", "secrets", "state", "system"] {
        let dir = repo.join(name);
        for file in fsx::below(&dir)?.into_iter().filter(|file| fsx::is_leftover(file)) {
            delete(repo, &dir.join(file))?;
        }
    }
    Ok(())
}

/// Brings the repo copy of each entry in line with this machine and remembers it.
pub fn copy(repo: &Path, entries: &[&Entry], record: &mut Record) -> Result<()> {
    // Deleting first makes room where a file became a folder or the reverse.
    let (gone, present): (Vec<&Entry>, Vec<&Entry>) =
        entries.iter().copied().partition(|entry: &&Entry| entry.here_print.is_none());
    for entry in gone {
        delete(repo, &entry.repo)?;
        record.files.remove(&entry.key);
    }
    for entry in present {
        if let Err(error) = fsx::copy(&entry.here, &entry.repo) {
            // Apps replace their files all the time; the next save sees the result.
            if fs::symlink_metadata(&entry.here).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
                continue;
            }
            return Err(error);
        }
        let meta = fs::symlink_metadata(&entry.repo)?;
        if entry.scope == Scope::System && !meta.is_symlink() {
            let mode = meta.permissions().mode() | 0o644;
            fs::set_permissions(&entry.repo, fs::Permissions::from_mode(mode))?;
        }
        let print = fsx::fingerprint(&entry.repo)?;
        record.settle(&entry.key, print.as_ref(), print.as_ref());
    }
    Ok(())
}

/// Deletes a file in the repo, and the folders it leaves empty.
pub fn delete(repo: &Path, file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            return Err(error).with_context(|| format!("cannot delete {}", file.display()));
        }
        _ => {}
    }
    let folders = file.ancestors().skip(1).take_while(|dir| *dir != repo && dir.starts_with(repo));
    for dir in folders {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
    Ok(())
}
