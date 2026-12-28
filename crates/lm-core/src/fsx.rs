//! File helpers.

use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

/// Writes through a temporary file next to it, so readers see the old or the
/// new content, never half of it. A symlink is followed. `mode` None keeps the
/// existing mode, or uses 0644 for a new file.
pub fn write_atomic(path: &Path, bytes: &[u8], mode: Option<u32>) -> Result<()> {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mode = mode
        .or_else(|| fs::metadata(&path).ok().map(|meta| meta.permissions().mode() & 0o7777))
        .unwrap_or(0o644);
    let temporary = beside(&path)?;
    let write = || -> Result<()> {
        let mut file =
            fs::OpenOptions::new().write(true).create_new(true).mode(mode & 0o700).open(&temporary)?;
        file.write_all(bytes)?;
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        file.sync_all()?;
        fs::rename(&temporary, &path)?;
        Ok(())
    };
    write().map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.context(format!("cannot write {}", path.display()))
    })
}

/// Copies a file or symlink in one step, keeping mode and time.
pub fn copy(from: &Path, to: &Path) -> Result<()> {
    let temporary = beside(to)?;
    let copy = || -> Result<()> {
        let meta = fs::symlink_metadata(from)?;
        if meta.is_symlink() {
            symlink(fs::read_link(from)?, &temporary)?;
        } else {
            fs::copy(from, &temporary)?;
            fs::File::open(&temporary)?.set_modified(meta.modified()?)?;
        }
        if fs::symlink_metadata(to).is_ok_and(|meta| meta.is_dir()) {
            anyhow::bail!("a folder is in the way");
        }
        fs::rename(&temporary, to)?;
        Ok(())
    };
    copy().map_err(|error| {
        let _ = fs::remove_file(&temporary);
        error.context(format!("cannot copy {} to {}", from.display(), to.display()))
    })
}

fn beside(path: &Path) -> Result<PathBuf> {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let parent = path.parent().context("no parent folder")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot create {}", parent.display()))?;
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    Ok(parent.join(format!(".{name}.lm-{}-{count}", std::process::id())))
}

pub fn is_executable(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Identifies a file by content, executable bit and link destination. None when
/// it does not exist or is a folder or special file.
pub fn fingerprint(path: &Path) -> Result<Option<String>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("cannot read {}", path.display())),
    };
    if meta.is_symlink() {
        let link = fs::read_link(path)?;
        return Ok(Some(format!("link:{}", link.display())));
    }
    if !meta.is_file() {
        return Ok(None);
    }
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let kind = if meta.permissions().mode() & 0o100 != 0 { "exec" } else { "file" };
    Ok(Some(format!("{kind}:{}", sha256(&bytes))))
}

/// Files and links below a folder, relative to it and sorted. Empty when it is
/// no folder.
pub fn below(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    let mut open = vec![PathBuf::new()];
    while let Some(name) = open.pop() {
        let path = dir.join(&name);
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            if !name.as_os_str().is_empty() {
                found.push(name);
            }
            continue;
        }
        let read = || format!("cannot read {}", path.display());
        for child in fs::read_dir(&path).with_context(read)? {
            open.push(name.join(child.with_context(read)?.file_name()));
        }
    }
    found.sort();
    Ok(found)
}

/// Whether this is the temporary name used above, left when `lm` was killed.
pub fn is_leftover(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let Some((base, numbers)) = name.rsplit_once(".lm-") else { return false };
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    base.starts_with('.')
        && numbers.split_once('-').is_some_and(|(pid, count)| number(pid) && number(count))
}
