//! Tracked files: which ones to write or delete, and doing it.

use std::{
    collections::BTreeSet,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use lm_core::{
    Ctx, Result, Side, bail, fsx,
    tracked::{self, Entry, Scope},
};

use crate::{
    backup::{Area, Backup, Item},
    plan::Plan,
    system,
    work::Work,
};

#[derive(Default)]
pub struct Found {
    /// Changed in the repo only.
    pub ready: Vec<Entry>,
    /// Changed on both sides, so the user decides.
    pub both: Vec<Entry>,
    /// What is in the way of a file.
    pub blocked: Vec<String>,
}

/// `~/.bashrc`, or the absolute path of a system file.
pub fn shown(entry: &Entry) -> String {
    tracked::shown(entry.scope, &entry.path)
}

fn deletes(entry: &Entry) -> bool {
    entry.repo_print.is_none()
}

/// Sorts entries by what to do. `wanted` limits them to the chosen parts.
pub fn sort(ctx: &Ctx, entries: &[Entry], wanted: impl Fn(Scope) -> bool) -> Found {
    let mut found = Found::default();
    let going = going(entries.iter().filter(|entry| wanted(entry.scope) && entry.side == Side::Repo));
    let links = links(entries);
    for entry in entries.iter().filter(|entry| wanted(entry.scope)) {
        let list = match entry.side {
            Side::Repo => &mut found.ready,
            Side::Both => &mut found.both,
            Side::Same | Side::Here => continue,
        };
        match in_the_way(ctx, entry, &links, &going) {
            Some(reason) => found.blocked.push(format!("{}: {reason}", shown(entry))),
            None => list.push(entry.clone()),
        }
    }
    found
}

fn going<'e>(entries: impl Iterator<Item = &'e Entry>) -> BTreeSet<PathBuf> {
    entries.filter(|entry| deletes(entry)).map(|entry| entry.here.clone()).collect()
}

/// Tracked paths that are links here. Writing below one would land elsewhere.
fn links(entries: &[Entry]) -> BTreeSet<PathBuf> {
    let link =
        |entry: &&Entry| entry.here_print.as_ref().is_some_and(|print| print.starts_with("link:"));
    entries.iter().filter(link).map(|entry| entry.here.clone()).collect()
}

fn in_the_way(
    ctx: &Ctx,
    entry: &Entry,
    links: &BTreeSet<PathBuf>,
    going: &BTreeSet<PathBuf>,
) -> Option<String> {
    if deletes(entry) {
        return None;
    }
    if fs::symlink_metadata(&entry.here).is_ok_and(|meta| meta.is_dir()) {
        return Some("a folder is in the way; move it and apply again".into());
    }
    let top = match entry.scope {
        Scope::Home => &ctx.paths.home,
        Scope::System => &ctx.paths.root,
    };
    for parent in entry.here.ancestors().skip(1).take_while(|parent| parent != top) {
        if going.contains(parent) {
            return None;
        }
        let kind = match fs::symlink_metadata(parent) {
            Ok(_) if links.contains(parent) => "link",
            Ok(_) if !parent.is_dir() => "file",
            _ => continue,
        };
        let place = match (entry.scope, parent.strip_prefix(top)) {
            (Scope::System, Ok(below)) => format!("/{}", below.display()),
            _ => ctx.paths.tilde(parent),
        };
        return Some(format!("{place} is a {kind} here, not a folder; move it and apply again"));
    }
    None
}

pub fn plan(plan: &mut Plan, entries: &[Entry]) {
    let list = |scope: Scope, chosen: fn(&Entry) -> bool| {
        entries.iter().filter(|entry| entry.scope == scope && chosen(entry)).map(shown).collect()
    };
    plan.add("Add files", list(Scope::Home, |entry| !deletes(entry) && entry.here_print.is_none()));
    plan.add("Replace files", list(Scope::Home, |entry| !deletes(entry) && entry.here_print.is_some()));
    plan.add("Delete files the repo no longer has", list(Scope::Home, deletes));
    plan.add_sudo("Install system files", list(Scope::System, |entry| !deletes(entry)));
    plan.add_sudo("Delete system files the repo no longer has", list(Scope::System, deletes));
}

/// How a file that differs on both sides is listed.
pub fn describe(entry: &Entry) -> String {
    let detail = match (&entry.here_print, &entry.repo_print) {
        (None, _) => " (deleted here)",
        (_, None) => " (deleted in the repo)",
        _ => "",
    };
    format!("{}{detail}", shown(entry))
}

/// Writes and deletes the entries of one scope. Returns those that changed.
pub fn put(work: &mut Work, entries: &[Entry], scope: Scope, backup: &Backup) -> Vec<Entry> {
    let mut changed = vec![];
    // A file may have become a folder in the repo, so deletions come first.
    let (delete, write): (Vec<_>, Vec<_>) =
        entries.iter().filter(|entry| entry.scope == scope).partition(|entry| deletes(entry));
    for entry in delete.into_iter().chain(write) {
        let result = check(entry, backup).and_then(|()| match scope {
            Scope::Home if deletes(entry) => Ok(fs::remove_file(&entry.here)?),
            Scope::Home => write_home(entry),
            Scope::System if deletes(entry) => system::delete(work.ctx, &entry.here),
            Scope::System => system::install(work.ctx, &entry.repo, &entry.here),
        });
        if work.done(&shown(entry), result) {
            work.ctx.ui.info(shown(entry));
            changed.push(entry.clone());
        }
    }
    changed
}

/// Nothing is replaced that has no backup or that changed since it was compared.
fn check(entry: &Entry, backup: &Backup) -> Result<()> {
    backup.covers(&entry.here)?;
    if fsx::fingerprint(&entry.here)? != entry.here_print {
        bail!("changed while lm was running, so it was left alone");
    }
    Ok(())
}

/// Runs a step that hands control to other programs: setups, installers and the
/// theme. They edit files such as `.bashrc` or an editor's settings, but the
/// repo decides about tracked ones. So those that were as in the repo before are
/// put back after, and what the program wrote is backed up.
pub fn guard(work: &mut Work, entries: &[Entry], step: impl FnOnce(&mut Work)) {
    let same = |entry: &&Entry| {
        fsx::fingerprint(&entry.here).is_ok_and(|here| here.is_some() && here == entry.repo_print)
    };
    let watched: Vec<_> =
        entries.iter().filter(|entry| entry.scope == Scope::Home && !entry.skipped()).collect();
    let watched: Vec<_> = watched.into_iter().filter(same).collect();
    step(work);
    let edited: Vec<_> = watched.into_iter().filter(|entry| !same(entry)).collect();
    if edited.is_empty() {
        return;
    }
    let ctx = work.ctx;
    ctx.ui.title("Putting back files that another program changed");
    let items: Vec<_> = edited.iter().map(|entry| Item::new(Area::Home, &entry.path)).collect();
    let backup = if work.config.apply.backup {
        Backup::create(ctx, &work.config, &items, false)
    } else {
        Backup::default()
    };
    for entry in edited {
        ctx.ui.info(shown(entry));
        let result = backup.covers(&entry.here).and_then(|()| write_home(entry));
        work.done(&shown(entry), result);
    }
    work.step("backup", |work| backup.finish(work.ctx));
}

fn write_home(entry: &Entry) -> Result<()> {
    let mode = private_mode(&entry.repo, &entry.here);
    fsx::copy(&entry.repo, &entry.here)?;
    if let Some(mode) = mode {
        fs::set_permissions(&entry.here, fs::Permissions::from_mode(mode))?;
    }
    Ok(())
}

/// Git keeps only the executable bit, so the other bits of a file that is
/// already here stay. None for links and new files.
pub fn private_mode(from: &Path, to: &Path) -> Option<u32> {
    let mode = |path: &Path| {
        let meta = fs::symlink_metadata(path).ok().filter(fs::Metadata::is_file)?;
        Some(meta.permissions().mode() & 0o7777)
    };
    let (from, to) = (mode(from)?, mode(to)?);
    let readable = (to & 0o444) >> 2;
    Some(if from & 0o100 != 0 { to & !0o111 | readable } else { to & !0o111 })
}
