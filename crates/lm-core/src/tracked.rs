//! Every tracked file on both sides, compared with the last sync. Save, apply,
//! status and diff all work from this one view.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::Result;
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
    /// The file here, or a folder above it, may not be read. Nobody can tell
    /// whether it changed, so both sides are left alone.
    pub unreadable: bool,
}

impl Entry {
    /// Not compared, so nothing may be concluded from its fingerprints.
    pub fn skipped(&self) -> bool {
        self.too_large || self.unreadable
    }
}

/// A copy in the repo that no longer belongs there: ignored in the config by
/// now, or stored encrypted instead.
#[derive(Clone, Debug)]
pub struct Stale {
    pub scope: Scope,
    pub path: String,
    pub repo: PathBuf,
}

/// A tracked file or folder here that may not be read, and why.
#[derive(Clone, Debug)]
pub struct Unreadable {
    pub scope: Scope,
    pub path: String,
    pub reason: String,
}

/// Every tracked file on both sides.
#[derive(Default)]
pub struct Scan {
    pub entries: Vec<Entry>,
    pub stale: Vec<Stale>,
    /// Folders with a `.git` of their own, which git cannot store.
    pub checkouts: Vec<(Scope, String)>,
    pub unreadable: Vec<Unreadable>,
}

/// `~/.bashrc` or `/etc/hosts`.
pub fn shown(scope: Scope, path: &str) -> String {
    match scope {
        Scope::Home => format!("~/{path}"),
        Scope::System => path.to_owned(),
    }
}

/// Whether `path`, relative to `~`, is stored encrypted. It is then never
/// copied as it is, also when a tracked folder contains it.
pub fn is_secret(config: &Config, path: &str) -> bool {
    config.secrets.track.iter().any(|secret| Path::new(path).starts_with(secret))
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

/// The systemd user units behind `save.schedule`.
pub const SAVE_SERVICE: &str = "lm-save.service";
pub const SAVE_TIMER: &str = "lm-save.timer";
/// `systemctl enable` makes this link.
pub const SAVE_LINK: &str = "timers.target.wants/lm-save.timer";

/// The script and pacman hook of a patch.
pub fn patch_files(name: &str) -> [String; 2] {
    [format!("/usr/local/bin/{name}"), format!("/etc/pacman.d/hooks/{name}.hook")]
}

/// The files of `scan`.
pub fn entries(ctx: &Ctx, config: &Config, record: &Record) -> Result<Vec<Entry>> {
    Ok(scan(ctx, config, record)?.entries)
}

/// Compares every tracked file. Reads both sides fully. Left out are git's own
/// folders, the config repo, what belongs to this machine only, secrets, and
/// files that are reached through a link.
pub fn scan(ctx: &Ctx, config: &Config, record: &Record) -> Result<Scan> {
    let ignore = Ignore::new(&config.files.ignore)?;
    let tracked = list(ctx, config)?;
    let private = private(ctx)?;
    // A host path inside a shared folder belongs to the host only.
    let host_paths: Vec<_> =
        tracked.iter().filter(|item| item.host_only).map(|item| item.here.clone()).collect();
    let mut scan = Scan::default();
    let (mut found, mut known) = (BTreeMap::new(), HashSet::new());
    for item in &tracked {
        let mut here = Walk::default();
        here.go(&item.here, Path::new(""), &ignore);
        let mut repo = Walk::default();
        repo.go(&item.repo, Path::new(""), &ignore);
        if let Some((name, reason)) = repo.closed.first() {
            anyhow::bail!("cannot read {}: {reason}", join(&item.repo, name).display());
        }
        for name in here.names.union(&repo.names) {
            let file = join(&item.here, name);
            if !item.host_only && host_paths.iter().any(|path| file.starts_with(path)) {
                continue;
            }
            let copy = join(&item.repo, name);
            known.insert(copy.clone());
            let path = join(Path::new(&item.path), name).to_string_lossy().into_owned();
            if let Some(depth) = path.split('/').position(|part| part == ".git") {
                let folder: Vec<_> = path.split('/').take(depth).collect();
                let folder = (item.scope, folder.join("/"));
                if here.names.contains(name) && !scan.checkouts.contains(&folder) {
                    scan.checkouts.push(folder);
                }
                continue;
            }
            if private.iter().any(|dir| file.starts_with(dir)) || fsx::is_leftover(&copy) {
                continue;
            }
            if !repo.names.contains(name) && is_theme_icon(ctx, &file) {
                continue;
            }
            if item.scope == Scope::Home && is_secret(config, &path) {
                if repo.names.contains(name) {
                    scan.stale.push(Stale { scope: item.scope, path, repo: copy });
                }
                continue;
            }
            let shut = here.closed.iter().any(|(closed, _)| name.starts_with(closed));
            let mut entry = Entry {
                key: match item.scope {
                    Scope::Home => format!("home:{path}"),
                    Scope::System => format!("system:{path}"),
                },
                scope: item.scope,
                path,
                too_large: is_too_large(&file, config.save.max_file_size.0),
                here: file,
                repo: copy,
                here_print: None,
                repo_print: None,
                side: Side::Same,
                unreadable: shut,
            };
            compare(&mut entry, &tracked, record, &mut scan.unreadable)?;
            if entry.skipped() || entry.here_print.is_some() || entry.repo_print.is_some() {
                found.insert(entry.key.clone(), entry);
            }
        }
        for (name, reason) in here.closed {
            let path = join(Path::new(&item.path), &name).to_string_lossy().into_owned();
            scan.unreadable.push(Unreadable { scope: item.scope, path, reason });
        }
    }
    scan.entries = found.into_values().collect();
    stale(&ignore, &tracked, &known, &mut scan.stale)?;
    Ok(scan)
}

fn is_too_large(file: &Path, max: u64) -> bool {
    fs::symlink_metadata(file).is_ok_and(|meta| meta.is_file() && meta.len() > max)
}

/// Fills in the fingerprints and the side.
fn compare(
    entry: &mut Entry,
    tracked: &[Tracked],
    record: &Record,
    unreadable: &mut Vec<Unreadable>,
) -> Result<()> {
    if !behind_link(tracked.iter().map(|item| &item.repo), &entry.repo) {
        entry.repo_print = fsx::fingerprint(&entry.repo)?;
    }
    if behind_link(tracked.iter().map(|item| &item.here), &entry.here) {
        entry.too_large = false;
    } else if !entry.skipped() {
        match fsx::fingerprint(&entry.here) {
            Ok(print) => entry.here_print = print,
            Err(error) => {
                entry.unreadable = true;
                let reason = error.root_cause().to_string();
                unreadable.push(Unreadable { scope: entry.scope, path: entry.path.clone(), reason });
            }
        }
    }
    if !entry.skipped() {
        let last = record.files.get(&entry.key);
        entry.side = side(last, entry.here_print.as_ref(), entry.repo_print.as_ref());
    }
    Ok(())
}

/// The config repo, what belongs to this machine only and what `lm` installs
/// and writes by itself.
fn private(ctx: &Ctx) -> Result<Vec<PathBuf>> {
    let repo = ctx.repo()?;
    let mut dirs = vec![ctx.paths.machine(), ctx.paths.state(), ctx.paths.program()];
    dirs.extend([SAVE_SERVICE, SAVE_TIMER, SAVE_LINK].map(|name| ctx.paths.user_units().join(name)));
    // The installer leaves another program with this name alone.
    let alias = ctx.paths.program().with_file_name("lomarchy");
    if fs::read_link(&alias).is_ok_and(|to| to == Path::new("lm")) {
        dirs.push(alias);
    }
    dirs.extend(fs::canonicalize(&repo));
    dirs.push(repo);
    Ok(dirs)
}

/// Omarchy links the icons of its current theme into the icon folder, and does
/// so on every machine by itself.
fn is_theme_icon(ctx: &Ctx, file: &Path) -> bool {
    let icons = ctx.paths.home.join(".local/state/omarchy/current/icons");
    fs::read_link(file).is_ok_and(|to| to.starts_with(icons))
}

/// Whether a folder between a tracked path and `file` is a link. The file is
/// then not part of the tracked folder, although it can be opened.
fn behind_link<'a>(mut roots: impl Iterator<Item = &'a PathBuf>, file: &Path) -> bool {
    let Some(parent) = file.parent() else { return false };
    roots.any(|root| {
        parent.ancestors().take_while(|dir| dir.starts_with(root)).any(|dir| dir.is_symlink())
    })
}

/// Repo copies that `files.ignore` covers and no other tracked path includes.
fn stale(
    ignore: &Ignore,
    tracked: &[Tracked],
    known: &HashSet<PathBuf>,
    found: &mut Vec<Stale>,
) -> Result<()> {
    for item in tracked {
        for name in fsx::below(&item.repo)? {
            let ignored = name.ancestors().filter(|part| !part.as_os_str().is_empty()).any(|part| {
                let is_dir = part != name;
                ignore.matches(part, is_dir)
            });
            let repo = item.repo.join(&name);
            if ignored && !known.contains(&repo) && !found.iter().any(|stale| stale.repo == repo) {
                let path = Path::new(&item.path).join(&name).to_string_lossy().into_owned();
                found.push(Stale { scope: item.scope, path, repo });
            }
        }
    }
    Ok(())
}

fn join(base: &Path, name: &Path) -> PathBuf {
    if name.as_os_str().is_empty() { base.to_owned() } else { base.join(name) }
}

/// What is below a tracked path, relative to it. A path that is a file itself
/// gives an empty name and is never ignored.
#[derive(Default)]
struct Walk {
    /// Files and links.
    names: BTreeSet<PathBuf>,
    /// What could not be opened, and why.
    closed: Vec<(PathBuf, String)>,
}

impl Walk {
    fn go(&mut self, root: &Path, below: &Path, ignore: &Ignore) {
        if let Err(error) = self.look(root, below, ignore)
            && !matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
        {
            self.closed.push((below.to_owned(), error.to_string()));
        }
    }

    fn look(&mut self, root: &Path, below: &Path, ignore: &Ignore) -> std::io::Result<()> {
        let path = join(root, below);
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_dir() {
            if meta.is_file() || meta.is_symlink() {
                self.names.insert(below.to_owned());
            }
            return Ok(());
        }
        for child in fs::read_dir(&path)? {
            let child = child?;
            let name = below.join(child.file_name());
            if !ignore.matches(&name, child.file_type()?.is_dir()) {
                self.go(root, &name, ignore);
            }
        }
        Ok(())
    }
}
