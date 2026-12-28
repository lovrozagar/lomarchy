//! Every tracked file on both sides, compared with the last sync. Save, apply,
//! status and diff all work from this one view.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde::Serialize;

use crate::{
    config::Config,
    ctx::Ctx,
    fsx,
    ignore::Ignore,
    record::{Record, Side, side},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    /// Under `~`, in `home/`.
    Home,
    /// Under `/`, in `system/`. Needs sudo to install.
    System,
}

/// One path listed in the config.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tracked {
    pub scope: Scope,
    /// Listed under `hosts.<this host>`.
    pub host_only: bool,
    /// As in the config: relative to `~`, or absolute.
    pub path: String,
    pub here: PathBuf,
    pub repo: PathBuf,
}

/// One file below a tracked path.
#[derive(Clone, Debug)]
pub struct Entry {
    /// Name in the record: `home:.bashrc` or `system:/etc/hosts`.
    pub key: String,
    pub scope: Scope,
    /// `.config/x/y`, or an absolute path for system files.
    pub path: String,
    pub here: PathBuf,
    pub repo: PathBuf,
    pub here_print: Option<String>,
    pub repo_print: Option<String>,
    pub side: Side,
    /// Larger than `save.maxFileSize` here. Save leaves both sides alone.
    pub too_large: bool,
}

/// The tracked paths for this host, patches included.
pub fn list(ctx: &Ctx, config: &Config) -> Result<Vec<Tracked>> {
    let repo = ctx.repo()?;
    let host = ctx.host()?;
    let host_dir = repo.join("hosts").join(&host);
    let home = |path: &String, host_only: bool| {
        let base = if host_only { &host_dir } else { &repo };
        Tracked {
            scope: Scope::Home,
            host_only,
            path: path.trim_end_matches('/').to_owned(),
            here: ctx.paths.home.join(path),
            repo: base.join("home").join(path),
        }
    };
    let system = |path: &String, host_only: bool| {
        let base = if host_only { &host_dir } else { &repo };
        Tracked {
            scope: Scope::System,
            host_only,
            path: path.clone(),
            here: ctx.paths.system(path),
            repo: base.join("system").join(path.trim_start_matches('/')),
        }
    };
    let mut all: Vec<_> = config.files.track.iter().map(|path| home(path, false)).collect();
    all.extend(config.system.track.iter().map(|path| system(path, false)));
    for name in &config.system.patches {
        for path in patch_files(name) {
            all.push(system(&path, false));
        }
    }
    if let Some(extra) = config.hosts.get(&host) {
        all.extend(extra.files.iter().map(|path| home(path, true)));
        all.extend(extra.system.iter().map(|path| system(path, true)));
    }
    Ok(all)
}

/// The script and pacman hook of a patch.
pub fn patch_files(name: &str) -> [String; 2] {
    [format!("/usr/local/bin/{name}"), format!("/etc/pacman.d/hooks/{name}.hook")]
}

/// Compares every tracked file. Reads both sides fully.
pub fn entries(ctx: &Ctx, config: &Config, record: &Record) -> Result<Vec<Entry>> {
    let ignore = Ignore::new(&config.files.ignore)?;
    let max = config.save.max_file_size.0;
    let tracked = list(ctx, config)?;
    // A host path inside a shared folder belongs to the host only.
    let host_paths: Vec<_> =
        tracked.iter().filter(|item| item.host_only).map(|item| item.here.clone()).collect();
    let mut found = BTreeMap::new();
    for item in &tracked {
        let mut names = BTreeSet::new();
        walk(&item.here, Path::new(""), &ignore, &mut names)?;
        walk(&item.repo, Path::new(""), &ignore, &mut names)?;
        for name in names {
            let here = join(&item.here, &name);
            if !item.host_only && host_paths.iter().any(|path| here.starts_with(path)) {
                continue;
            }
            let path = join(Path::new(&item.path), &name).to_string_lossy().into_owned();
            let entry = compare(item, path, here, join(&item.repo, &name), max, record)?;
            found.insert(entry.key.clone(), entry);
        }
    }
    Ok(found.into_values().collect())
}

fn compare(
    item: &Tracked,
    path: String,
    here: PathBuf,
    repo: PathBuf,
    max: u64,
    record: &Record,
) -> Result<Entry> {
    let key = match item.scope {
        Scope::Home => format!("home:{path}"),
        Scope::System => format!("system:{path}"),
    };
    let too_large = fs::symlink_metadata(&here).is_ok_and(|meta| meta.is_file() && meta.len() > max);
    let repo_print = fsx::fingerprint(&repo)?;
    let here_print = if too_large { None } else { fsx::fingerprint(&here)? };
    let side = if too_large {
        Side::Same
    } else {
        side(record.files.get(&key), here_print.as_ref(), repo_print.as_ref())
    };
    Ok(Entry { key, scope: item.scope, path, here, repo, here_print, repo_print, side, too_large })
}

fn join(base: &Path, name: &Path) -> PathBuf {
    if name.as_os_str().is_empty() { base.to_owned() } else { base.join(name) }
}

/// Collects files and links below `root`, relative to it. A `root` that is a
/// file itself gives an empty name and is never ignored.
fn walk(root: &Path, below: &Path, ignore: &Ignore, names: &mut BTreeSet<PathBuf>) -> Result<()> {
    let path = join(root, below);
    let Ok(meta) = fs::symlink_metadata(&path) else { return Ok(()) };
    if !meta.is_dir() {
        if meta.is_file() || meta.is_symlink() {
            names.insert(below.to_owned());
        }
        return Ok(());
    }
    let read = || format!("cannot read {}", path.display());
    for child in fs::read_dir(&path).with_context(read)? {
        let child = child.with_context(read)?;
        let name = below.join(child.file_name());
        if !ignore.matches(&name, child.file_type()?.is_dir()) {
            walk(root, &name, ignore, names)?;
        }
    }
    Ok(())
}
