//! `lm secret ...`

use std::path::{Component, Path, PathBuf};

use clap::{Arg, ArgMatches, Command};
use lm_core::{Ctx, Def, Exit, Failure, Result, Section, Side, config::Config};
use serde::Serialize;
use serde_json::{Value, json};

use crate::{live, passphrase, store::Store, sync};

const TRACK: &str = "secrets.track";
const HISTORY: &str = "Git history keeps the old copies. After a leak, replace the secrets themselves too: \
                       new passwords, new keys";

pub fn commands() -> Vec<Def> {
    vec![Def { section: Section::Sync, build, run }]
}

fn build() -> Command {
    let sub = |name: &'static str, about: &'static str, after: &'static str| {
        Command::new(name).about(about).after_help(after)
    };
    let path = |help: &'static str| Arg::new("path").value_name("path").required(true).help(help);
    Command::new("secret")
        .about("Files stored encrypted in the config repo")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .after_help("Example:\n  lm secret add ~/.ssh/id_ed25519")
        .subcommand(sub(
            "init",
            "Create the key and set its passphrase",
            "Asks for the passphrase in the terminal. Enter skips: no key is created, and lm save leaves the\n\
             secrets out of the repo. A long one is harder to guess if someone gets the repo.\n\n\
             Example:\n  lm secret init",
        ))
        .subcommand(sub(
            "passphrase",
            "Change the passphrase",
            "The key stays the same. The old passphrase still opens copies of the key in git history.\n\n\
             Example:\n  lm secret passphrase",
        ))
        .subcommand(sub(
            "rotate",
            "Make a new key and passphrase and encrypt everything again",
            "Git history keeps the old copies, so after a leak replace the secrets themselves too.\n\n\
             Example:\n  lm secret rotate",
        ))
        .subcommand(sub(
            "list",
            "List encrypted files and whether they are in sync",
            "Examples:\n  lm secret list\n  lm secret list --json",
        ))
        .subcommand(
            sub(
                "add",
                "Track a file encrypted",
                "Examples:\n  lm secret add ~/.ssh/id_ed25519\n  lm secret add .config/vpn/work.ovpn",
            )
            .arg(path("A file in your home folder")),
        )
        .subcommand(
            sub(
                "remove",
                "Stop tracking an encrypted file; the live file stays",
                "Example:\n  lm secret remove ~/.config/vpn/work.ovpn",
            )
            .arg(path("A file listed by lm secret list")),
        )
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let path = |matches: &ArgMatches| matches.get_one::<String>("path").cloned().unwrap_or_default();
    let _lock = if matches.subcommand_name() == Some("list") { None } else { ctx.lock()? };
    match matches.subcommand() {
        Some(("init", _)) => init(ctx),
        Some(("passphrase", _)) => change_passphrase(ctx),
        Some(("rotate", _)) => rotate(ctx),
        Some(("list", _)) => list(ctx),
        Some(("add", matches)) => add(ctx, &path(matches)),
        Some(("remove", matches)) => remove(ctx, &path(matches)),
        _ => Err(Failure::usage("no command given; see lm secret --help")),
    }?;
    Ok(Exit::Ok)
}

/// The end of a command: a sentence for people, one value for scripts.
fn finish(ctx: &Ctx, text: &str, value: Value) -> Result<()> {
    ctx.ui.print(text);
    ctx.ui.json(&value)
}

fn init(ctx: &Ctx) -> Result<()> {
    let config = ctx.config()?;
    let store = Store::open(ctx)?;
    sync::check_no_key(&store)?;
    if ctx.opts.dry_run {
        let text = "would ask for a passphrase, create the key and encrypt the tracked files";
        return finish(ctx, text, json!({ "encrypted": sync::tracked(&config) }));
    }
    let Some(pass) = passphrase::choose(ctx)? else {
        let text = "Skipped: no key was created, so secrets are not saved. Run lm secret init to add them later.";
        return finish(ctx, text, json!({ "recipient": null, "encrypted": [] }));
    };
    let mut record = ctx.record()?;
    let (recipient, encrypted) = sync::create(ctx, &config, &mut record, &pass)?;
    for item in sync::items(ctx, &store, &config, &record)? {
        if item.plain.is_none() && item.blocked.is_none() {
            ctx.ui.warn(format!(
                "~/{0} is not on this machine, so it has no encrypted copy. Run lm secret add ~/{0} on a \
                 machine that has it",
                item.path
            ));
        }
    }
    let text = format!(
        "Created the key and encrypted {}. Keep the passphrase safe: without it the copies cannot be \
         opened.\nlm save stores them in the repo.",
        files(encrypted.len())
    );
    finish(ctx, &text, json!({ "recipient": recipient.to_string(), "encrypted": encrypted }))
}

fn files(count: usize) -> String {
    if count == 1 { "1 file".into() } else { format!("{count} files") }
}

fn change_passphrase(ctx: &Ctx) -> Result<()> {
    let store = Store::open(ctx)?;
    if !store.has_key() {
        store.recipient()?;
    }
    if ctx.opts.dry_run {
        return finish(ctx, "would lock the key with a new passphrase", json!({ "changed": true }));
    }
    let key = passphrase::require(ctx, &store)?;
    let Some(pass) = passphrase::choose(ctx)? else {
        return finish(ctx, "Nothing was changed.", json!({ "changed": false }));
    };
    store.write_key(&key, &pass)?;
    let text = "Changed the passphrase. lm save stores it in the repo.\n\
                Git history keeps the key under the old passphrase. If that one leaked, run lm secret rotate";
    finish(ctx, text, json!({ "changed": true }))
}

fn rotate(ctx: &Ctx) -> Result<()> {
    let store = Store::open(ctx)?;
    if !store.has_key() {
        store.recipient()?;
    }
    ctx.ui.info("This makes a new key and passphrase and encrypts every file in secrets/ again.");
    if ctx.opts.dry_run {
        return finish(
            ctx,
            "would replace the key and encrypt everything again",
            json!({ "changed": true }),
        );
    }
    if !ctx.ui.confirm("Replace the key?")? {
        return finish(ctx, "Nothing was changed.", json!({ "changed": false }));
    }
    let key = passphrase::require(ctx, &store)?;
    let Some(pass) = passphrase::choose(ctx)? else {
        return finish(ctx, "Nothing was changed.", json!({ "changed": false }));
    };
    let encrypted = sync::rotate(ctx, &mut ctx.record()?, &key, &pass)?;
    let text = format!(
        "Made a new key and encrypted {} again. Run lm save now, then lm apply on your other machines.",
        files(encrypted.len())
    );
    ctx.ui.warn(HISTORY);
    finish(ctx, &text, json!({ "changed": true, "encrypted": encrypted }))
}

#[derive(Serialize)]
struct Listed<'a> {
    path: &'a str,
    side: Side,
    here: bool,
    stored: bool,
    problem: Option<&'a str>,
}

fn list(ctx: &Ctx) -> Result<()> {
    let items = sync::items(ctx, &Store::open(ctx)?, &ctx.config()?, &ctx.record()?)?;
    if items.is_empty() {
        ctx.ui.info("No encrypted files. Add one with lm secret add <path>");
    }
    let rows: Vec<_> = items.iter().map(|item| vec![format!("~/{}", item.path), item.state()]).collect();
    ctx.ui.table(&rows);
    let listed: Vec<_> = items
        .iter()
        .map(|item| Listed {
            path: &item.path,
            side: item.side,
            here: item.plain.is_some() || item.blocked.is_some(),
            stored: item.locked.is_some(),
            problem: item.blocked.as_deref(),
        })
        .collect();
    ctx.ui.json(&listed)
}

/// Turns what the user typed into a path relative to `~`. A relative path is
/// looked up in the current folder first, then in `~`.
fn relative(ctx: &Ctx, typed: &str) -> Result<String> {
    let current = ctx.env("PWD").map(|folder| Path::new(folder).join(typed));
    let full = if typed == "~" || typed.starts_with("~/") || Path::new(typed).is_absolute() {
        ctx.paths.expand(typed)
    } else {
        current
            .filter(|path| path.symlink_metadata().is_ok())
            .unwrap_or_else(|| ctx.paths.home.join(typed))
    };
    let mut clean = PathBuf::new();
    for part in full.components() {
        match part {
            Component::ParentDir => drop(clean.pop()),
            Component::CurDir => {}
            part => clean.push(part),
        }
    }
    let real_home = ctx.paths.home.canonicalize()?;
    match clean.strip_prefix(&ctx.paths.home).or_else(|_| clean.strip_prefix(&real_home)) {
        Ok(path) => Ok(path.to_string_lossy().into_owned()),
        Err(_) => Err(Failure::usage(format!(
            "{} is outside your home folder; only files below ~ can be stored encrypted",
            clean.display()
        ))),
    }
}

fn check_addable(ctx: &Ctx, config: &Config, path: &str) -> Result<()> {
    let refuse = |reason: String| Err(Failure::usage(format!("cannot add ~/{path}: {reason}")));
    match live::read(ctx, path, config.save.max_file_size.0) {
        Err(error) => return refuse(format!("{error:#}")),
        Ok(None) => return refuse("there is no such file".into()),
        Ok(Some(_)) => {}
    }
    match sync::copied_by(config, path) {
        Some(entry) => refuse(format!(
            "`{entry}` in files.track already copies it without encryption. Run lm untrack ~/{entry}, \
             then try again"
        )),
        None => Ok(()),
    }
}

fn add(ctx: &Ctx, typed: &str) -> Result<()> {
    let path = relative(ctx, typed)?;
    let mut file = ctx.config_file()?;
    let config = file.config()?;
    check_addable(ctx, &config, &path)?;
    let store = Store::open(ctx)?;
    let recipient = store.recipient()?;
    let value = json!({ "path": path, "encrypted": true });

    let is_tracked = sync::tracked(&config).contains(&path);
    if !is_tracked {
        file.push(TRACK, &json!(path))?;
    }
    let mut record = ctx.record()?;
    let items = sync::items(ctx, &store, &file.config()?, &record)?;
    let item = items.iter().find(|item| item.path == path);
    match item.map(|item| (item.side, item.locked.is_some())) {
        Some((Side::Same, _)) if is_tracked => {
            return finish(ctx, &format!("~/{path} is already stored encrypted"), value);
        }
        Some((Side::Repo | Side::Both, true)) => {
            ctx.ui.info(format!("The repo has another version of ~/{path}. This one replaces it."));
            if !ctx.opts.dry_run && !ctx.ui.confirm("Replace the version in the repo?")? {
                let value = json!({ "path": path, "encrypted": false });
                return finish(ctx, "Nothing was changed.", value);
            }
        }
        _ => {}
    }
    if ctx.opts.dry_run {
        return finish(ctx, &format!("would track and encrypt ~/{path}"), value);
    }
    // Encrypted first: a stop in between leaves an unused copy, not a file that
    // is listed but not stored.
    sync::store_live(ctx, &store, &config, &mut record, &recipient, &path)?;
    if !is_tracked {
        file.write()?;
    }
    finish(ctx, &format!("Encrypted ~/{path}. lm save stores it in the repo."), value)
}

fn remove(ctx: &Ctx, typed: &str) -> Result<()> {
    let mut file = ctx.config_file()?;
    let config = file.config()?;
    let is_tracked = |path: &String| config.secrets.track.iter().any(|entry| sync::tidy(entry) == *path);
    let as_listed = Some(sync::tidy(typed)).filter(is_tracked);
    let path = as_listed.map_or_else(|| relative(ctx, typed), Ok)?;
    if !is_tracked(&path) {
        return Err(Failure::usage(format!("~/{path} is not in {TRACK}; see lm secret list")));
    }
    let value = |removed: bool| json!({ "path": path, "removed": removed });
    let store = Store::open(ctx)?;
    let stored = store.read(&path)?.is_some();
    if ctx.paths.home.join(&path).symlink_metadata().is_ok() {
        ctx.ui.info(format!("The encrypted copy of ~/{path} is deleted. The file itself stays."));
    } else {
        ctx.ui.warn(format!("~/{path} is not on this machine; this deletes its encrypted copy"));
    }
    if ctx.opts.dry_run {
        return finish(ctx, &format!("would stop tracking ~/{path}"), value(true));
    }
    if !ctx.ui.confirm(&format!("Stop tracking ~/{path}?"))? {
        return finish(ctx, "Nothing was changed.", value(false));
    }
    for entry in config.secrets.track.iter().filter(|entry| sync::tidy(entry) == path) {
        file.pull(TRACK, &json!(entry))?;
    }
    file.write()?;
    if stored {
        store.delete(&path)?;
    }
    sync::forget(ctx, &mut ctx.record()?, &path)?;
    finish(
        ctx,
        &format!("Stopped tracking ~/{path}. Git history keeps the old encrypted copies."),
        value(true),
    )
}
