//! Comparing, saving and applying secrets.

use std::path::{Path, PathBuf};

use age::{pq, secrecy::ExposeSecret};
use lm_core::{Config, Ctx, Failure, Record, Result, Side, bail, fsx, record::SecretPrint};

use crate::{
    Applied, Change,
    crypt::{self, Pass, Plain},
    live,
    passphrase::{self, Ask, Unlocked},
    store::Store,
};

/// One tracked secret on both sides.
pub struct Item {
    /// Relative to `~`.
    pub path: String,
    /// Hash of the live file.
    pub plain: Option<String>,
    /// Hash of the encrypted file.
    pub locked: Option<String>,
    /// Why the live file cannot be used. It is left alone on both sides.
    pub blocked: Option<String>,
    pub side: Side,
}

impl Item {
    pub fn state(&self) -> String {
        if let Some(reason) = &self.blocked {
            return format!("not synced: {reason}");
        }
        let text = match (self.side, self.plain.is_some(), self.locked.is_some()) {
            (Side::Same, true, _) => "in sync",
            (Side::Same, false, _) => "missing here and in the repo",
            (Side::Here, true, true) => "changed here; lm save stores it",
            (Side::Here, true, false) => "not stored yet; lm save stores it",
            (Side::Here, false, _) => "deleted here; lm save deletes the encrypted copy",
            (Side::Repo, true, true) => "changed in the repo; lm apply restores it",
            (Side::Repo, false, _) => "not on this machine yet; lm apply restores it",
            (Side::Repo, true, false) => "deleted in the repo; lm apply deletes it here after a backup",
            (Side::Both, ..) => "changed on both sides",
        };
        text.into()
    }
}

/// `secrets.track` without repeats, `./` and trailing slashes.
pub fn tracked(config: &Config) -> Vec<String> {
    let mut paths = vec![];
    for path in &config.secrets.track {
        let path = tidy(path);
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

pub fn tidy(path: &str) -> String {
    Path::new(path).components().collect::<PathBuf>().to_string_lossy().into_owned()
}

/// The entry of `files.track`, on any host, that names `path` itself. A tracked
/// folder may contain a secret, which is then left out of its copy.
pub fn copied_by<'a>(config: &'a Config, path: &str) -> Option<&'a String> {
    let hosts = config.hosts.values().flat_map(|host| &host.files);
    config.files.track.iter().chain(hosts).find(|tracked| tidy(tracked) == path)
}

pub fn items(ctx: &Ctx, store: &Store, config: &Config, record: &Record) -> Result<Vec<Item>> {
    let has_key = store.has_key();
    let mut items = vec![];
    for path in tracked(config) {
        let locked = store.read(&path)?.map(|bytes| fsx::sha256(&bytes));
        let (plain, blocked) = match live::read(ctx, &path, config.save.max_file_size.0) {
            Ok(plain) => (plain.map(|plain| hash(&plain)), None),
            Err(error) => (None, Some(format!("{error:#}"))),
        };
        // Without a key the folder is new or lost, so nothing in it was deleted
        // on purpose.
        let last = record.secrets.get(&path).filter(|_| has_key);
        let side = compare(last, plain.as_ref(), locked.as_ref());
        items.push(Item { path, plain, locked, blocked, side });
    }
    Ok(items)
}

fn hash(plain: &Plain) -> String {
    fsx::sha256(plain.expose_secret())
}

/// Like `record::side`, but each side is compared with its own hash.
fn compare(last: Option<&SecretPrint>, plain: Option<&String>, locked: Option<&String>) -> Side {
    let here = plain != last.map(|last| &last.plain);
    let repo = locked != last.map(|last| &last.locked);
    match (here, repo) {
        _ if plain.is_none() && locked.is_none() => Side::Same,
        (false, false) => Side::Same,
        (true, false) => Side::Here,
        (false, true) => Side::Repo,
        (true, true) => Side::Both,
    }
}

/// Remembers one secret, on disk too: both sides are already written, and a run
/// that stops before the caller writes the record would look like a conflict.
fn settle(ctx: &Ctx, record: &mut Record, path: &str, print: Option<SecretPrint>) -> Result<()> {
    let mut disk = ctx.record()?;
    for record in [&mut *record, &mut disk] {
        match &print {
            Some(print) => drop(record.secrets.insert(path.to_owned(), print.clone())),
            None => drop(record.secrets.remove(path)),
        }
    }
    disk.write()
}

/// Forgets a secret that is gone on both sides or no longer tracked.
pub fn forget(ctx: &Ctx, record: &mut Record, path: &str) -> Result<()> {
    if ctx.opts.dry_run || !record.secrets.contains_key(path) {
        return Ok(());
    }
    settle(ctx, record, path, None)
}

fn warn_blocked(ctx: &Ctx, item: &Item) -> bool {
    if let Some(reason) = &item.blocked {
        ctx.ui.warn(format!("~/{} is not synced: {reason}", item.path));
    }
    item.blocked.is_some()
}

pub fn changes(ctx: &Ctx, config: &Config, record: &Record) -> Result<Vec<Change>> {
    let mut items = items(ctx, &Store::open(ctx)?, config, record)?;
    items.retain(|item| !warn_blocked(ctx, item) && item.side != Side::Same);
    Ok(items.into_iter().map(|Item { path, side, .. }| Change { path, side }).collect())
}

pub fn save(ctx: &Ctx, config: &Config, record: &mut Record) -> Result<Vec<String>> {
    let store = Store::open(ctx)?;
    let paths = tracked(config);
    let mut saved = drop_untracked(ctx, &store, &paths, record)?;
    if paths.is_empty() {
        return Ok(saved);
    }
    let Some(recipient) = check(&store, config, record, &paths)? else { return Ok(saved) };
    for item in items(ctx, &store, config, record)? {
        if warn_blocked(ctx, &item) {
            continue;
        }
        let path = &item.path;
        match item.side {
            Side::Same if item.plain.is_none() => forget(ctx, record, path)?,
            Side::Same | Side::Repo => {}
            Side::Both => ctx.ui.warn(format!(
                "~/{path} changed here and in the repo, so it was not saved. lm apply uses the repo's \
                 version, lm secret add ~/{path} keeps this one"
            )),
            Side::Here => {
                if !ctx.opts.dry_run {
                    store_live(ctx, &store, config, record, &recipient, path)?;
                }
                saved.push(item.path);
            }
        }
    }
    Ok(saved)
}

/// What saving `paths` needs: a key, and no plain copy of a secret in the repo.
/// Nothing when no key was ever made; a lost one is an error.
pub fn check(
    store: &Store,
    config: &Config,
    record: &Record,
    paths: &[String],
) -> Result<Option<pq::Recipient>> {
    for path in paths {
        if let Some(entry) = copied_by(config, path) {
            return Err(Failure::usage(format!(
                "`{path}` is in secrets.track, but `{entry}` in files.track copies it without \
                 encryption; remove one of them"
            )));
        }
    }
    if store.is_empty() && record.secrets.is_empty() {
        return Ok(None);
    }
    store.recipient().map(Some)
}

/// Deletes the encrypted copies of files taken off the list, if they are still
/// the ones this machine knew.
fn drop_untracked(
    ctx: &Ctx,
    store: &Store,
    paths: &[String],
    record: &mut Record,
) -> Result<Vec<String>> {
    let gone: Vec<_> = record
        .secrets
        .iter()
        .filter(|(path, _)| !paths.contains(path))
        .map(|(path, print)| (path.clone(), print.locked.clone()))
        .collect();
    let mut deleted = vec![];
    for (path, last) in gone {
        if store.read(&path)?.is_some_and(|bytes| fsx::sha256(&bytes) == last) {
            if !ctx.opts.dry_run {
                store.delete(&path)?;
            }
            deleted.push(path.clone());
        }
        forget(ctx, record, &path)?;
    }
    Ok(deleted)
}

/// Makes the encrypted copy match the live file: written, or deleted with it.
pub fn store_live(
    ctx: &Ctx,
    store: &Store,
    config: &Config,
    record: &mut Record,
    recipient: &pq::Recipient,
    path: &str,
) -> Result<()> {
    let Some(plain) = live::read(ctx, path, config.save.max_file_size.0)? else {
        if store.read(path)?.is_some() {
            store.delete(path)?;
        }
        return settle(ctx, record, path, None);
    };
    let locked = crypt::encrypt(recipient, &plain)?;
    store.write(path, &locked)?;
    let print = SecretPrint { plain: hash(&plain), locked: fsx::sha256(&locked) };
    settle(ctx, record, path, Some(print))
}

/// `ask` is None without a terminal.
pub fn apply(
    ctx: &Ctx,
    config: &Config,
    record: &mut Record,
    keep: &[String],
    backup: Option<&Path>,
    ask: Option<Ask>,
) -> Result<Applied> {
    let store = Store::open(ctx)?;
    let mut done = Applied::default();
    let mut locked = vec![];
    for item in items(ctx, &store, config, record)? {
        if let Some(reason) = item.blocked {
            // Only worth a word if the repo has something new for it.
            if item.locked.is_some()
                && item.locked.as_ref() != record.secrets.get(&item.path).map(|last| &last.locked)
            {
                done.skipped.push((item.path, reason));
            }
            continue;
        }
        let kept = keep.contains(&item.path);
        match item.side {
            Side::Same if item.plain.is_none() => forget(ctx, record, &item.path)?,
            Side::Same | Side::Here => {}
            Side::Both if kept => keep_here(ctx, record, item)?,
            Side::Repo if kept => {}
            Side::Repo | Side::Both if item.locked.is_some() => locked.push(item),
            Side::Repo | Side::Both => delete_here(ctx, config, record, backup, item.path, &mut done)?,
        }
    }
    if locked.is_empty() {
        return Ok(done);
    }
    if ctx.opts.dry_run {
        done.restored = locked.into_iter().map(|item| item.path).collect();
        return Ok(done);
    }
    let key = match open_key(&store, ask) {
        Ok(Some(key)) => key,
        Ok(None) => {
            done.declined = locked.into_iter().map(|item| item.path).collect();
            return Ok(done);
        }
        Err(reason) => {
            done.skipped.extend(locked.into_iter().map(|item| (item.path, reason.clone())));
            return Ok(done);
        }
    };
    if store.recipient().is_ok_and(|recipient| recipient != key.to_public()) {
        ctx.ui.warn(
            "secrets/recipient.txt does not belong to secrets/key.age, so saved files cannot be opened. \
             lm secret passphrase corrects it",
        );
    }
    for item in locked {
        match restore(ctx, config, &store, record, &key, backup, &item) {
            Ok(true) => done.restored.push(item.path),
            Ok(false) => {}
            Err(error) => done.skipped.push((item.path, format!("{error:#}"))),
        }
    }
    Ok(done)
}

/// The key, or nothing if the passphrase was skipped, or the reason there is none.
fn open_key(store: &Store, ask: Option<Ask>) -> Result<Option<Box<pq::Identity>>, String> {
    if !store.has_key() {
        return Err("secrets/key.age is missing from the config repo".into());
    }
    let ask = ask.ok_or("a terminal is needed to type the secrets passphrase")?;
    match passphrase::unlock(store, ask) {
        Ok(Unlocked::Key(key)) => Ok(Some(key)),
        Ok(Unlocked::Wrong) => Err("wrong passphrase".into()),
        Ok(Unlocked::Skipped) => Ok(None),
        Err(error) => Err(format!("{error:#}")),
    }
}

/// The user chose the version here, so from now on only this side differs.
fn keep_here(ctx: &Ctx, record: &mut Record, item: Item) -> Result<()> {
    if ctx.opts.dry_run {
        return Ok(());
    }
    let plain = record.secrets.get(&item.path).map(|last| last.plain.clone()).unwrap_or_default();
    let print = item.locked.map(|locked| SecretPrint { plain, locked });
    settle(ctx, record, &item.path, print)
}

/// Decrypts one file. False means the live file was already the same.
fn restore(
    ctx: &Ctx,
    config: &Config,
    store: &Store,
    record: &mut Record,
    key: &pq::Identity,
    backup: Option<&Path>,
    item: &Item,
) -> Result<bool> {
    let path = &item.path;
    let Some(locked) = store.read(path)? else { bail!("the encrypted copy is gone") };
    let plain = crypt::decrypt(key, &locked)?;
    let print = SecretPrint { plain: hash(&plain), locked: fsx::sha256(&locked) };
    let differs = item.plain.as_ref() != Some(&print.plain);
    if differs {
        back_up(ctx, config, backup, path)?;
        live::write(ctx, path, &plain)?;
    }
    settle(ctx, record, path, Some(print))?;
    Ok(differs)
}

fn back_up(ctx: &Ctx, config: &Config, backup: Option<&Path>, path: &str) -> Result<()> {
    let Some(backup) = backup else { return Ok(()) };
    match live::read(ctx, path, config.save.max_file_size.0)? {
        Some(plain) => live::write_private(&backup.join(path), &plain),
        None => Ok(()),
    }
}

/// Follows a deletion made on another machine. The repo no longer has the file,
/// so without a backup this could be the last copy.
fn delete_here(
    ctx: &Ctx,
    config: &Config,
    record: &mut Record,
    backup: Option<&Path>,
    path: String,
    done: &mut Applied,
) -> Result<()> {
    if backup.is_none() {
        let reason = "deleted in the repo; kept here because backups are off";
        done.skipped.push((path, reason.into()));
        return Ok(());
    }
    if !ctx.opts.dry_run {
        let delete = back_up(ctx, config, backup, &path).and_then(|()| live::delete(ctx, &path));
        if let Err(error) = delete {
            done.skipped.push((path, format!("{error:#}")));
            return Ok(());
        }
        settle(ctx, record, &path, None)?;
    }
    done.removed.push(path);
    Ok(())
}

/// Fails when a key or encrypted files exist already.
pub fn check_no_key(store: &Store) -> Result<()> {
    if store.is_empty() {
        return Ok(());
    }
    bail!(
        "{} already holds a key or encrypted files, and a new key could not open them.\n  \
         Change the passphrase: lm secret passphrase\n  \
         Make a new key: lm secret rotate\n  \
         If the passphrase is lost: on a machine that still has the files, delete that folder and run \
         lm secret init again",
        store.dir().display()
    )
}

/// Makes the first key and encrypts what is tracked already. Returns the public
/// key and the paths.
pub fn create(
    ctx: &Ctx,
    config: &Config,
    record: &mut Record,
    pass: &Pass,
) -> Result<(pq::Recipient, Vec<String>)> {
    let store = Store::open(ctx)?;
    check_no_key(&store)?;
    let key = pq::Identity::generate();
    store.create(&key, pass)?;
    // Prints of an earlier key would make every file look deleted in the repo.
    let known: Vec<_> = record.secrets.keys().cloned().collect();
    for path in known {
        forget(ctx, record, &path)?;
    }
    Ok((key.to_public(), save(ctx, config, record)?))
}

/// Encrypts everything again with a new key. Returns the paths.
pub fn rotate(ctx: &Ctx, record: &mut Record, old: &pq::Identity, pass: &Pass) -> Result<Vec<String>> {
    let store = Store::open(ctx)?;
    let new = pq::Identity::generate();
    let recipient = new.to_public();
    let mut prints = vec![];
    let paths = store.replace(&new, pass, |path, locked| {
        let changed = crypt::encrypt(&recipient, &crypt::decrypt(old, locked)?)?;
        prints.push((path.to_owned(), fsx::sha256(locked), fsx::sha256(&changed)));
        Ok(changed)
    })?;
    for (path, before, after) in prints {
        // A copy that had changed in the repo still counts as changed.
        if let Some(last) = record.secrets.get(&path).filter(|last| last.locked == before) {
            let print = SecretPrint { plain: last.plain.clone(), locked: after };
            settle(ctx, record, &path, Some(print))?;
        }
    }
    Ok(paths)
}
