//! Copies of what apply replaces or deletes: `<backupDir>/<time>/` with
//! `backup.json` and the files below `home/`, `system/` and `secrets/`.

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

use clap::{Arg, ArgMatches, Command};
use lm_core::{Config, Context, Ctx, Exit, Failure, Result, bail, fsx};
use serde::{Deserialize, Serialize};

use crate::{
    plan::{Answer, Plan},
    system,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Area {
    Home,
    System,
    /// Written by `lm_secret::apply`, so these are not in the list.
    Secrets,
}

impl Area {
    fn dir(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::System => "system",
            Self::Secrets => "secrets",
        }
    }
}

/// One file with what a plain copy would lose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub area: Area,
    /// Relative to `~`, or absolute for system files.
    pub path: String,
    mode: u32,
    uid: u32,
    gid: u32,
}

impl Item {
    pub fn new(area: Area, path: &str) -> Self {
        Self { area, path: path.into(), mode: 0o600, uid: 0, gid: 0 }
    }

    fn here(&self, ctx: &Ctx) -> PathBuf {
        match self.area {
            Area::System => ctx.paths.system(&self.path),
            Area::Home | Area::Secrets => ctx.paths.home.join(&self.path),
        }
    }

    fn stored(&self, dir: &Path) -> PathBuf {
        dir.join(self.area.dir()).join(self.path.trim_start_matches('/'))
    }

    fn shown(&self) -> String {
        match self.area {
            Area::System => self.path.clone(),
            Area::Home | Area::Secrets => format!("~/{}", self.path),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    items: Vec<Item>,
}

/// The backup of the running command.
#[derive(Default)]
pub struct Backup {
    pub dir: Option<PathBuf>,
    /// Files that could not be copied, and why. They must not be replaced.
    failed: BTreeMap<PathBuf, String>,
}

impl Backup {
    /// Copies the files before anything changes, so an interruption never
    /// leaves a changed file without its backup.
    pub fn create(ctx: &Ctx, config: &Config, items: &[Item], secrets: bool) -> Self {
        let mut backup = Self::default();
        let items: Vec<_> =
            items.iter().filter(|item| fs::symlink_metadata(item.here(ctx)).is_ok()).collect();
        if items.is_empty() && !secrets {
            return backup;
        }
        let dir = match new_dir(&root(ctx, config)) {
            Ok(dir) => dir,
            Err(error) => {
                backup.fail(ctx, &items, &format!("{error:#}"));
                return backup;
            }
        };
        let mut manifest = Manifest::default();
        for item in &items {
            match store(ctx, item, &dir) {
                Ok(item) => manifest.items.push(item),
                Err(error) => backup.fail(ctx, &[item], &format!("{error:#}")),
            }
        }
        let written = serde_json::to_string_pretty(&manifest)
            .map_err(Into::into)
            .and_then(|text| fsx::write_atomic(&dir.join("backup.json"), text.as_bytes(), Some(0o600)));
        if let Err(error) = written {
            backup.fail(ctx, &items, &format!("{error:#}"));
        }
        backup.dir = Some(dir);
        backup
    }

    fn fail(&mut self, ctx: &Ctx, items: &[&Item], reason: &str) {
        self.failed.extend(items.iter().map(|item| (item.here(ctx), reason.to_owned())));
    }

    /// An error when a file should have been backed up and was not.
    pub fn covers(&self, here: &Path) -> Result<()> {
        match self.failed.get(here) {
            Some(reason) => bail!("left alone, because its backup failed: {reason}"),
            None => Ok(()),
        }
    }

    pub fn secrets(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|dir| dir.join(Area::Secrets.dir()))
    }

    /// Says where the backup is, or removes it when it stayed empty.
    pub fn finish(&self, ctx: &Ctx) -> Result<()> {
        let Some(dir) = &self.dir else { return Ok(()) };
        if load(dir)?.is_empty() {
            return Ok(fs::remove_dir_all(dir)?);
        }
        ctx.ui.info(format!("The old versions are in {}", ctx.paths.tilde(dir)));
        Ok(())
    }
}

fn root(ctx: &Ctx, config: &Config) -> PathBuf {
    ctx.paths.expand(&config.apply.backup_dir)
}

fn new_dir(root: &Path) -> Result<PathBuf> {
    fs::create_dir_all(root).with_context(|| format!("cannot create {}", root.display()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    for count in 1.. {
        let dir = root.join(if count == 1 { stamp.clone() } else { format!("{stamp}-{count}") });
        match fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error).with_context(|| format!("cannot create {}", dir.display())),
        }
    }
    bail!("no free name for a backup")
}

fn store(ctx: &Ctx, item: &Item, dir: &Path) -> Result<Item> {
    let here = item.here(ctx);
    let meta = fs::symlink_metadata(&here)?;
    fsx::copy(&here, &item.stored(dir))?;
    Ok(Item { mode: meta.mode() & 0o7777, uid: meta.uid(), gid: meta.gid(), ..item.clone() })
}

/// Everything in one backup. An interrupted one may have no list yet.
fn load(dir: &Path) -> Result<Vec<Item>> {
    let path = dir.join("backup.json");
    let manifest: Manifest = if path.exists() {
        let text = fs::read_to_string(&path)?;
        serde_json::from_str(&text).with_context(|| format!("{} is damaged", path.display()))?
    } else {
        Manifest::default()
    };
    let mut items = manifest.items;
    let secrets = dir.join(Area::Secrets.dir());
    let mut folders = vec![secrets.clone()];
    while let Some(folder) = folders.pop() {
        let Ok(children) = fs::read_dir(&folder) else { continue };
        for child in children {
            let child = child?;
            if child.file_type()?.is_dir() {
                folders.push(child.path());
                continue;
            }
            let item = Item::new(Area::Secrets, &child.path().strip_prefix(&secrets)?.to_string_lossy());
            if !items.iter().any(|known| known.area == item.area && known.path == item.path) {
                items.push(item);
            }
        }
    }
    items.retain(|item| fs::symlink_metadata(item.stored(dir)).is_ok());
    items.sort_by_key(Item::shown);
    Ok(items)
}

/// `20250131-120000` or `20250131-120000-2`, as time and count.
fn parse_id(name: &str) -> Option<(&str, u32)> {
    let (stamp, rest) = name.split_at_checked(15)?;
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    let valid = digits(&stamp[..8]) && &stamp[8..9] == "-" && digits(&stamp[9..]);
    let count = match rest.strip_prefix('-') {
        Some(count) => count.parse().ok()?,
        None if rest.is_empty() => 1,
        None => return None,
    };
    valid.then_some((stamp, count))
}

/// Backup names, oldest first. Anything else in the folder is not ours.
fn ids(root: &Path) -> Result<Vec<String>> {
    if !root.exists() {
        return Ok(vec![]);
    }
    let mut names = vec![];
    for child in fs::read_dir(root)? {
        let child = child?;
        let name = child.file_name().to_string_lossy().into_owned();
        if child.file_type()?.is_dir() && parse_id(&name).is_some() {
            names.push(name);
        }
    }
    names.sort_by(|a, b| parse_id(a).cmp(&parse_id(b)));
    Ok(names)
}

/// Backups over `apply.backupKeep`.
fn old(ctx: &Ctx, config: &Config) -> Result<Vec<String>> {
    let mut names = ids(&root(ctx, config))?;
    names.truncate(names.len().saturating_sub(config.apply.backup_keep as usize));
    Ok(names)
}

/// Deletes all but the newest `apply.backupKeep`. Returns the deleted names.
pub fn prune(ctx: &Ctx, config: &Config) -> Result<Vec<String>> {
    let names = old(ctx, config)?;
    for name in &names {
        let dir = root(ctx, config).join(name);
        fs::remove_dir_all(&dir).with_context(|| format!("cannot delete {}", dir.display()))?;
    }
    Ok(names)
}

pub fn command() -> Command {
    Command::new("backup")
        .about("Copies of files that apply replaced")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("List the backups, oldest first")
                .after_help("Example:\n  lm backup list"),
        )
        .subcommand(
            Command::new("restore")
                .about("Put back a backup, or one file or folder from it")
                .arg(Arg::new("id").required(true).help("Backup name, as shown by lm backup list"))
                .arg(Arg::new("path").help("Only this file or folder, such as ~/.bashrc or /etc/hosts"))
                .after_help("Example:\n  lm backup restore 20250131-120000 ~/.bashrc"),
        )
        .subcommand(
            Command::new("prune")
                .about("Delete all but the newest backups, as many as apply.backupKeep says")
                .after_help("Example:\n  lm backup prune"),
        )
        .after_help("Examples:\n  lm backup list\n  lm backup restore 20250131-120000")
}

pub fn main(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let config = ctx.config()?;
    match matches.subcommand() {
        Some(("restore", args)) => {
            let text = |name: &str| args.get_one::<String>(name).map(String::as_str);
            restore(ctx, &config, text("id").unwrap_or_default(), text("path"))
        }
        Some(("prune", _)) => prune_command(ctx, &config),
        _ => list(ctx, &config),
    }
}

#[derive(Serialize)]
struct Listed {
    id: String,
    files: Vec<String>,
}

fn list(ctx: &Ctx, config: &Config) -> Result<Exit> {
    let mut found = vec![];
    for id in ids(&root(ctx, config))? {
        let files = load(&root(ctx, config).join(&id))?.iter().map(Item::shown).collect();
        found.push(Listed { id, files });
    }
    if found.is_empty() {
        ctx.ui.print("No backups yet.");
    }
    for backup in &found {
        ctx.ui.print(ctx.ui.bold(&format!("{} ({})", backup.id, backup.files.len())));
        backup.files.iter().for_each(|file| ctx.ui.print(format!("  {file}")));
    }
    ctx.ui.json(&found)?;
    Ok(Exit::Ok)
}

fn prune_command(ctx: &Ctx, config: &Config) -> Result<Exit> {
    let mut plan = Plan::default();
    plan.add("Delete old backups", old(ctx, config)?);
    if plan.is_empty() {
        ctx.ui.info("No old backups to delete.");
    }
    let deleted = match plan.agree(ctx, "Delete these backups?")? {
        Answer::Go => prune(ctx, config)?,
        Answer::No | Answer::DryRun => vec![],
    };
    ctx.ui.json(&serde_json::json!({ "plan": plan, "deleted": deleted }))?;
    Ok(Exit::Ok)
}

/// Turns what the user typed into the name a file has in a backup.
fn typed(ctx: &Ctx, path: &str) -> String {
    let full = ctx.paths.expand(path);
    match full.strip_prefix(&ctx.paths.home) {
        Ok(below) => format!("~/{}", below.display()),
        Err(_) => full.display().to_string(),
    }
    .trim_end_matches('/')
    .to_owned()
}

fn restore(ctx: &Ctx, config: &Config, id: &str, path: Option<&str>) -> Result<Exit> {
    if !ids(&root(ctx, config))?.iter().any(|name| name == id) {
        return Err(Failure::usage(format!("there is no backup `{id}`; see lm backup list")));
    }
    let dir = root(ctx, config).join(id);
    let mut items = load(&dir)?;
    if let Some(path) = path {
        let wanted = typed(ctx, path);
        items.retain(|item| {
            let shown = item.shown();
            wanted == "~" || shown == wanted || shown.starts_with(&format!("{wanted}/"))
        });
        if items.is_empty() {
            return Err(Failure::usage(format!("{wanted} is not in backup {id}")));
        }
    }
    let mut changed = vec![];
    for item in items {
        if !same(ctx, &item, &dir)? {
            changed.push(item);
        }
    }
    let mut plan = Plan::default();
    let of = |system: bool| {
        let items = changed.iter().filter(|item| (item.area == Area::System) == system);
        items.map(Item::shown).collect()
    };
    plan.add("Restore files", of(false));
    plan.add_sudo("Restore system files", of(true));
    if plan.is_empty() {
        ctx.ui.info("These files are already as they were.");
    }
    let (mut restored, mut failed) = (vec![], vec![]);
    if plan.agree(ctx, "Restore these files? The current ones are backed up first.")? == Answer::Go
        && !plan.is_empty()
    {
        let backup = Backup::create(ctx, config, &changed, false);
        let mut system = vec![];
        for item in &changed {
            match backup.covers(&item.here(ctx)).and_then(|()| put_back(ctx, item, &dir)) {
                Ok(()) => {
                    restored.push(item.shown());
                    if item.area == Area::System {
                        system.push(item.path.clone());
                    }
                }
                Err(error) => failed.push(format!("{}: {error:#}", item.shown())),
            }
        }
        failed.extend(system::reload(ctx, &system));
        backup.finish(ctx)?;
        failed.iter().for_each(|failure| ctx.ui.warn(failure));
        ctx.ui.info(format!("Restored {} of {} files.", restored.len(), changed.len()));
    }
    ctx.ui.json(&serde_json::json!({ "plan": plan, "restored": restored, "failed": failed }))?;
    Ok(if failed.is_empty() { Exit::Ok } else { Exit::Code(1) })
}

fn same(ctx: &Ctx, item: &Item, dir: &Path) -> Result<bool> {
    let here = item.here(ctx);
    if fsx::fingerprint(&here)? != fsx::fingerprint(&item.stored(dir))? {
        return Ok(false);
    }
    let meta = fs::symlink_metadata(&here)?;
    Ok(meta.is_symlink() || meta.mode() & 0o7777 == item.mode)
}

fn put_back(ctx: &Ctx, item: &Item, dir: &Path) -> Result<()> {
    let (stored, here) = (item.stored(dir), item.here(ctx));
    if item.area == Area::System {
        return system::install_as(ctx, &stored, &here, item.mode, Some((item.uid, item.gid)));
    }
    if item.area == Area::Secrets
        && let Some(parent) = here.parent()
    {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(parent)?;
        fs::set_permissions(&stored, fs::Permissions::from_mode(0o600))?;
    }
    fsx::copy(&stored, &here)
}
