//! `lm track` and `lm untrack`.

use std::{collections::HashSet, fs, path::PathBuf};

use lm_core::{
    Config, ConfigFile, Ctx, Exit, Failure, Record, Result, Side,
    config_file::part,
    fsx,
    tracked::{self, Entry, Scan, Scope, Tracked, shown},
};
use serde::Serialize;
use serde_json::json;

use crate::{
    credentials::{Scanner, by_name},
    files::{self, FileChange},
    place::Place,
};

#[derive(Serialize)]
struct Report {
    path: String,
    /// Whether `lomarchy.jsonc` changed.
    config: bool,
    files: Vec<FileChange>,
}

/// `host` is empty for `--host` alone.
pub fn track(ctx: &Ctx, text: &str, host: Option<&String>) -> Result<Exit> {
    match host {
        // `--host` without a name also fills the global `--host <name>` with nothing.
        Some(name) if name.is_empty() => track_in(&ctx.with_opts(|opts| opts.host = None)?, text, true),
        host => track_in(ctx, text, host.is_some()),
    }
}

fn track_in(ctx: &Ctx, text: &str, host_only: bool) -> Result<Exit> {
    let _lock = ctx.lock()?;
    let place = Place::new(ctx, text);
    let mut file = ctx.config_file()?;
    let mut config = file.config()?;
    refuse(ctx, &config, &place)?;
    let mut record = ctx.record()?;
    let mut found = tracked::scan(ctx, &config, &record)?;

    let known = covered(ctx, &config, &place, &found, host_only)?;
    if !known {
        let Ok(meta) = fs::symlink_metadata(&place.here) else {
            return Err(Failure::usage(format!("{} does not exist", place.shown())));
        };
        if !meta.is_dir() && !meta.is_file() && !meta.is_symlink() {
            return Err(Failure::usage(format!("{} is not a file or folder", place.shown())));
        }
        let host = if host_only { Some(ctx.host()?) } else { None };
        file.push(&list_key(place.scope, host.as_deref()), &json!(place.path))?;
        config = file.config()?;
        found = tracked::scan(ctx, &config, &record)?;
    }
    let entries: Vec<_> =
        found.entries.iter().filter(|entry| place.covers(entry.scope, &entry.path)).collect();
    if entries.iter().any(|entry| entry.too_large && place.is(entry.scope, &entry.path)) {
        let max = config.save.max_file_size;
        return Err(Failure::usage(format!("{} is over save.maxFileSize, {max}", place.shown())));
    }
    if let Some(item) = found.unreadable.iter().find(|item| place.is(item.scope, &item.path)) {
        return Err(Failure::usage(format!("{} cannot be read: {}", place.shown(), item.reason)));
    }
    let copy: Vec<_> =
        entries.iter().copied().filter(|e| matches!(e.side, Side::Here | Side::Both)).collect();
    refuse_credentials(&config, &copy)?;

    let report = Report {
        path: place.shown(),
        config: !known,
        files: copy.iter().map(|entry| FileChange::of(entry)).collect(),
    };
    let would = if ctx.opts.dry_run { "would track" } else { "Tracking" };
    ctx.ui.title(format!("{would} {}", report.path));
    for item in &report.files {
        ctx.ui.info(format!("{:<8} {}", item.change.word(), item.path));
    }
    for entry in entries.iter().filter(|entry| entry.too_large) {
        let path = shown(entry.scope, &entry.path);
        ctx.ui.warn(format!("{path} is over save.maxFileSize and is not saved"));
    }
    for item in found.unreadable.iter().filter(|item| place.covers(item.scope, &item.path)) {
        let path = shown(item.scope, &item.path);
        ctx.ui.warn(format!("{path} cannot be read, so it is not saved: {}", item.reason));
    }
    let newer = entries.iter().filter(|entry| entry.side == Side::Repo).count();
    if newer > 0 {
        ctx.ui.info(format!("{newer} changed only in the repo; lm apply brings them"));
    }
    if !ctx.opts.dry_run {
        if !known {
            file.write()?;
        }
        make_room(ctx, &copy, &found, &mut record)?;
        let copied = files::copy(&ctx.repo()?, &copy, &mut record);
        record.write()?;
        copied?;
        ctx.ui.info("lm save commits it");
    }
    ctx.ui.json(&report)?;
    Ok(Exit::Ok)
}

/// Deletes repo files that stand where a chosen file has to go, such as a file
/// that is a folder here.
fn make_room(ctx: &Ctx, copy: &[&Entry], found: &Scan, record: &mut Record) -> Result<()> {
    let repo = ctx.repo()?;
    for entry in found.entries.iter().filter(|entry| entry.side == Side::Repo) {
        let in_the_way = copy
            .iter()
            .filter(|new| new.here_print.is_some())
            .any(|new| new.repo.starts_with(&entry.repo) || entry.repo.starts_with(&new.repo));
        if in_the_way {
            files::delete(&repo, &entry.repo)?;
            record.files.remove(&entry.key);
        }
    }
    Ok(())
}

/// Paths that can never be tracked.
fn refuse(ctx: &Ctx, config: &Config, place: &Place) -> Result<()> {
    let name = place.shown();
    let no = |why: String| Err(Failure::usage(why));
    if place.path.is_empty() {
        return no("the whole home folder cannot be tracked; name the files you want".into());
    }
    if place.path == "/" {
        return no("the whole system cannot be tracked; name the files you want".into());
    }
    let repo = ctx.repo()?;
    let real = fs::canonicalize(&repo).unwrap_or_else(|_| repo.clone());
    if [&repo, &real].iter().any(|r| place.full.starts_with(r) || r.starts_with(&place.full)) {
        return no(format!("{name} is or contains the config repo, which cannot track itself"));
    }
    let machine = ctx.paths.machine();
    let own = [machine.parent().map(PathBuf::from), Some(ctx.paths.state())];
    if own.iter().flatten().any(|dir| place.here.starts_with(dir)) {
        return no(format!("{name} is about this machine only and is never tracked"));
    }
    if place.is_secret(config) {
        return no(format!("{name} is already tracked as a secret; lm secret remove stops that"));
    }
    Ok(())
}

fn refuse_credentials(config: &Config, copy: &[&Entry]) -> Result<()> {
    if !config.save.secret_scan {
        return Ok(());
    }
    let scanner = Scanner::new(config)?;
    let mut found = vec![];
    for entry in copy.iter().filter(|entry| entry.here_print.is_some() && !entry.here.is_symlink()) {
        if scanner.allows(&entry.path) {
            continue;
        }
        let name = shown(entry.scope, &entry.path);
        if by_name(&entry.path) {
            found.push(format!("  {name}"));
        } else if let Some(hit) = scanner.content(&fs::read(&entry.here)?).first() {
            found.push(format!("  {name}:{}  {}", hit.line, hit.what));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    Err(Failure::usage(format!(
        "nothing was changed, because this looks like a credential:\n{}\n\
         Files below ~ can be stored encrypted with lm secret add <path>. If it is harmless, list it \
         in save.secretAllow.",
        found.join("\n")
    )))
}

/// Whether the config already includes this path. An ignored file inside a
/// tracked folder is not included, and naming it includes it.
fn covered(ctx: &Ctx, config: &Config, place: &Place, found: &Scan, host_only: bool) -> Result<bool> {
    let tracked = tracked::list(ctx, config)?;
    let mut above = tracked
        .iter()
        .filter(|item| item.host_only || !host_only)
        .filter(|item| place.is_below(item.scope, &item.path))
        .peekable();
    if above.peek().is_none() {
        return Ok(false);
    }
    Ok(above.any(|item| place.is(item.scope, &item.path))
        || found.entries.iter().any(|entry| place.covers(entry.scope, &entry.path)))
}

/// The key of the list a path belongs to, shared or of one host.
fn list_key(scope: Scope, host: Option<&str>) -> String {
    match (scope, host.map(part)) {
        (Scope::Home, None) => "files.track".into(),
        (Scope::System, None) => "system.track".into(),
        (Scope::Home, Some(host)) => format!("hosts.{host}.files"),
        (Scope::System, Some(host)) => format!("hosts.{host}.system"),
    }
}

/// Takes a path off a list, however its trailing slash is written.
fn take(file: &mut ConfigFile, host: Option<&str>, place: &Place, written: &[String]) -> Result<bool> {
    let mut taken = false;
    for path in written.iter().filter(|path| place.is(place.scope, path)) {
        taken |= file.pull(&list_key(place.scope, host), &json!(path))?;
    }
    Ok(taken)
}

pub fn untrack(ctx: &Ctx, text: &str) -> Result<Exit> {
    let _lock = ctx.lock()?;
    let place = Place::new(ctx, text);
    let mut file = ctx.config_file()?;
    let old = file.config()?;
    let host = ctx.host()?;
    let own = old.hosts.get(&host).cloned().unwrap_or_default();
    let (shared, own) = match place.scope {
        Scope::Home => (&old.files.track, &own.files),
        Scope::System => (&old.system.track, &own.system),
    };
    let in_shared = take(&mut file, None, &place, shared)?;
    let in_own = take(&mut file, Some(&host), &place, own)?;
    let tracked = tracked::list(ctx, &old)?;
    if !in_shared && !in_own {
        return Err(Failure::usage(not_listed(&old, &place, &tracked)));
    }

    let mut record = ctx.record()?;
    // What the rest of the config still covers stays in the repo.
    let new = tracked::entries(ctx, &file.config()?, &record)?;
    let keep: HashSet<_> = new.iter().map(|entry| &entry.repo).collect();
    let (mut drop_files, mut only_copy) = (vec![], false);
    for item in tracked.iter().filter(|item| place.is(item.scope, &item.path)) {
        let mut names = fsx::below(&item.repo)?;
        if names.is_empty() && item.repo.symlink_metadata().is_ok_and(|meta| !meta.is_dir()) {
            names.push(PathBuf::new());
        }
        for name in names {
            let at = |base: &PathBuf| {
                if name.as_os_str().is_empty() { base.clone() } else { base.join(&name) }
            };
            if !keep.contains(&at(&item.repo)) {
                only_copy |= at(&item.here).symlink_metadata().is_err();
                drop_files.push(at(&item.repo));
            }
        }
    }

    let count = drop_files.len();
    let files = if count == 1 { "1 file" } else { &format!("{count} files") };
    let name = place.shown();
    let would = if ctx.opts.dry_run { "would stop" } else { "Stop" };
    ctx.ui.title(format!("{would} tracking {name}: {files} leave the repo, nothing here is deleted"));
    if !ctx.opts.dry_run {
        if only_copy {
            ctx.ui.warn(format!("some of {name} exists only in the repo, not on this machine"));
            if !ctx.ui.confirm(&format!("Delete {files} from the repo?"))? {
                return Ok(Exit::Ok);
            }
        }
        file.write()?;
        let repo = ctx.repo()?;
        for path in &drop_files {
            files::delete(&repo, path)?;
        }
        let kept: HashSet<_> = new.iter().map(|entry| &entry.key).collect();
        record.files.retain(|key, _| kept.contains(key));
        record.write()?;
        ctx.ui.info("lm save commits it");
    }
    ctx.ui.json(&json!({ "path": name, "removed": count }))?;
    Ok(Exit::Ok)
}

fn not_listed(config: &Config, place: &Place, tracked: &[Tracked]) -> String {
    let name = place.shown();
    let patch = |patch: &&String| tracked::patch_files(patch).contains(&place.path);
    if let Some(patch) = config.system.patches.iter().find(patch) {
        return format!("{name} belongs to the patch {patch}; take it out of system.patches");
    }
    if place.is_secret(config) {
        return format!("{name} is a secret; lm secret remove stops tracking it");
    }
    match tracked.iter().find(|item| place.is_below(item.scope, &item.path)) {
        Some(item) => format!(
            "{name} is part of {}; add it to files.ignore to leave it out",
            shown(item.scope, &item.path)
        ),
        None => format!("{name} is not tracked"),
    }
}
