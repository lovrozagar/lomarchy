//! What was changed on this machine compared with a fresh Omarchy.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use lm_core::{Context, Ctx, Result, bail, ignore::Ignore, state::List};

use crate::{
    link::without_login,
    looks::{is_credential, is_profile, is_script, is_text},
};

/// Written into every new config: caches, databases, logs and backups.
pub const IGNORE: &[&str] = &[
    ".git",
    "node_modules/",
    "__pycache__/",
    "Cache/",
    "cache/",
    ".cache/",
    "*.log",
    "*.bak",
    "*.bak.*",
    "*~",
    "*.db",
    "*.db-*",
    "*.sqlite*",
    "*.ldb",
    "*.sock",
    "*.pid",
];

/// Settings of the screens connected to one computer.
const HOST_FILES: &[&str] = &[".config/hypr/monitors.lua", ".config/hypr/monitors.conf"];

/// Settings files directly in the home folder.
const HOME_FILES: &[&str] = &[
    ".XCompose",
    ".Xresources",
    ".bash_aliases",
    ".bash_profile",
    ".bashrc",
    ".curlrc",
    ".editorconfig",
    ".gitconfig",
    ".gitignore_global",
    ".ideavimrc",
    ".inputrc",
    ".nanorc",
    ".npmrc",
    ".profile",
    ".tmux.conf",
    ".vimrc",
    ".wgetrc",
    ".zprofile",
    ".zshenv",
    ".zshrc",
];

/// The part of an editor's app folder that is settings.
const EDITOR_FILES: &[&str] = &["User/settings.json", "User/keybindings.json", "User/snippets"];

/// Not settings: this program's own link to the repo, and state of apps.
const SKIP: &[&str] = &["lomarchy", "configstore", "dconf", "ibus", "pulse"];

const LAUNCHERS: &str = ".local/share/applications";
const MAX_FILES: usize = 1000;
const MAX_BYTES: u64 = 25 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub group: Group,
    pub label: String,
    /// Shown after the label.
    pub note: String,
    pub ticked: bool,
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Config,
    Host,
    Scripts,
    Launchers,
    Clones,
    Packages,
    Aur,
    RemovedPackages,
    RemovedLaunchers,
    More,
}

impl Group {
    pub fn title(self) -> &'static str {
        match self {
            Self::Config => "Config files",
            Self::Host => "For this computer only",
            Self::Scripts => "Scripts in ~/.local/bin",
            Self::Launchers => "App launchers you added or changed",
            Self::Clones => "Folders that are git clones, cloned again on the next machine",
            Self::Packages => "Packages you added",
            Self::Aur => "AUR packages you added",
            Self::RemovedPackages => "Omarchy packages you removed",
            Self::RemovedLaunchers => "Omarchy launchers you removed",
            Self::More => "Services, theme and more",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum What {
    /// Files or folders relative to `~`.
    Files(Vec<String>),
    /// Never written to the config: it has to be stored encrypted.
    Credential(String),
    Host(String),
    Clone {
        path: String,
        url: String,
    },
    Package(String),
    RemovedPackage(String),
    RemovedLauncher(String),
    List(List),
}

pub type Lists = BTreeMap<List, BTreeSet<String>>;

/// Everything worth offering, in groups. `lists` is what `lm_sync::capture`
/// found.
pub fn find(ctx: &Ctx, lists: &Lists, max_file: u64) -> Result<Vec<Item>> {
    let mut scan = Scan { ctx, max_file, ignore: ignore()?, items: vec![] };
    for name in HOME_FILES {
        scan.home_file(name);
    }
    for name in names(&ctx.paths.home.join(".config"))? {
        if !SKIP.contains(&name.as_str()) {
            scan.entry(&format!(".config/{name}"), true)?;
        }
    }
    scan.entry(".local/share/fonts", false)?;
    scan.scripts()?;
    scan.launchers()?;
    scan.packages(lists)?;
    scan.items.sort_by_key(|item| item.group);
    Ok(scan.items)
}

fn ignore() -> Result<Ignore> {
    Ignore::new(&IGNORE.iter().map(ToString::to_string).collect::<Vec<_>>())
}

/// The names in a folder, sorted. A missing folder is empty, and names that are
/// not valid text are left out because the config cannot hold them.
fn names(dir: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(error) => bail!("cannot read {}: {error}", dir.display()),
    };
    let mut names: Vec<_> =
        entries.filter_map(|entry| entry.ok()?.file_name().into_string().ok()).collect();
    names.sort();
    Ok(names)
}

/// What is below a folder.
#[derive(Default)]
struct Content {
    /// Relative to `~`.
    files: Vec<String>,
    bytes: u64,
    /// An app's data, not its settings.
    profile: bool,
    huge: bool,
}

struct Scan<'a> {
    ctx: &'a Ctx,
    /// Larger files are never copied.
    max_file: u64,
    ignore: Ignore,
    items: Vec<Item>,
}

impl Scan<'_> {
    fn here(&self, path: &str) -> PathBuf {
        self.ctx.paths.home.join(path)
    }

    fn add(&mut self, group: Group, label: &str, note: impl Into<String>, ticked: bool, what: What) {
        self.items.push(Item { group, label: label.into(), note: note.into(), ticked, what });
    }

    fn add_file(&mut self, group: Group, path: &str) {
        if is_credential(&self.here(path)) {
            self.add(group, path, "looks like a credential", false, What::Credential(path.into()));
        } else {
            let note = if self.defaults(path).is_empty() { "" } else { "changed" };
            self.add(group, path, note, true, What::Files(vec![path.into()]));
        }
    }

    /// Where a fresh Omarchy has this file or folder.
    fn defaults(&self, path: &str) -> Vec<PathBuf> {
        let paths = &self.ctx.paths;
        let mut found = vec![paths.system("/etc/skel").join(path)];
        if let Some(below) = path.strip_prefix(".config/") {
            found.push(paths.omarchy.join("config").join(below));
        } else if let Ok(below) = Path::new(path).strip_prefix(LAUNCHERS) {
            found.push(paths.omarchy.join("applications").join(below));
        } else if path == ".bashrc" {
            found.push(paths.omarchy.join("etc-overrides/dot.bashrc"));
        }
        found.retain(|path| path.symlink_metadata().is_ok());
        found
    }

    /// As Omarchy ships it, or a link into files of the system.
    fn is_default(&self, path: &str) -> bool {
        let here = self.here(path);
        if let Ok(link) = fs::read_link(&here) {
            let paths = &self.ctx.paths;
            // systemd links the units it enables to the ones packages ship.
            return link.starts_with("/usr/lib")
                || link.starts_with(&paths.omarchy)
                || link.starts_with(paths.home.join(".local/state/omarchy"));
        }
        let defaults = self.defaults(path);
        if defaults.is_empty() || !here.is_file() {
            return false;
        }
        let Ok(bytes) = fs::read(&here) else { return false };
        defaults.iter().any(|default| fs::read(default).is_ok_and(|other| other == bytes))
    }

    fn home_file(&mut self, name: &str) {
        if self.here(name).is_file() && !self.is_default(name) {
            self.add_file(Group::Config, name);
        }
    }

    /// A file or folder of one app. A folder of Omarchy's own that is too big
    /// is offered in parts when `split` is set.
    fn entry(&mut self, path: &str, split: bool) -> Result<()> {
        let here = self.here(path);
        let Ok(meta) = here.symlink_metadata() else { return Ok(()) };
        let name = Path::new(path).file_name().unwrap_or_default();
        if self.ignore.matches(Path::new(name), meta.is_dir()) || self.is_default(path) {
            return Ok(());
        }
        if meta.is_symlink() {
            let target = fs::read_link(&here)?;
            let note = format!("a link to {}; only the link is copied", self.ctx.paths.tilde(&target));
            self.add(Group::Config, path, note, false, What::Files(vec![path.into()]));
            return Ok(());
        }
        if meta.is_file() {
            if meta.len() <= self.max_file && is_text(&here) {
                self.add_file(Group::Config, path);
            }
            return Ok(());
        }
        if !meta.is_dir() || self.git_clone(path) {
            return Ok(());
        }

        let mut content = Content::default();
        self.walk(path, Path::new(""), &mut content)?;
        let known = !self.defaults(path).is_empty();
        if content.profile {
            for file in EDITOR_FILES {
                self.entry(&format!("{path}/{file}"), false)?;
            }
            return Ok(());
        }
        if content.huge {
            if known && split {
                for name in names(&here)? {
                    self.entry(&format!("{path}/{name}"), false)?;
                }
            }
            return Ok(());
        }
        let changed: Vec<_> = content.files.into_iter().filter(|file| !self.is_default(file)).collect();
        let (secret, plain): (Vec<_>, Vec<_>) =
            changed.into_iter().partition(|file| is_credential(&self.here(file)));
        let (host, plain): (Vec<_>, Vec<_>) =
            plain.into_iter().partition(|file| HOST_FILES.contains(&file.as_str()));
        if plain.iter().any(|file| is_text(&self.here(file))) {
            let new = plain.iter().filter(|file| self.defaults(file).is_empty()).count();
            let note =
                if known { format!("{} changed, {new} new", plain.len() - new) } else { String::new() };
            self.add(Group::Config, path, note, true, What::Files(vec![path.into()]));
        }
        for file in host {
            self.add(Group::Host, &file, "screens", true, What::Host(file.clone()));
        }
        for file in secret {
            self.add_file(Group::Config, &file);
        }
        Ok(())
    }

    /// A folder cloned from somewhere is cloned again instead of copied.
    fn git_clone(&mut self, path: &str) -> bool {
        let here = self.here(path);
        if !here.join(".git").is_dir() {
            return false;
        }
        let url = self.ctx.git_at(&here).text(&["remote", "get-url", "origin"]);
        let Ok(url) = url.map(|url| without_login(&url)) else { return false };
        self.add(Group::Clones, path, url.clone(), true, What::Clone { path: path.into(), url });
        true
    }

    fn walk(&self, top: &str, below: &Path, content: &mut Content) -> Result<()> {
        let dir = self.here(top).join(below);
        let names = names(&dir)?;
        if names.iter().any(|name| is_profile(name)) {
            content.profile = true;
            return Ok(());
        }
        for name in names {
            let path = below.join(&name);
            let Ok(meta) = dir.join(&name).symlink_metadata() else { continue };
            if self.ignore.matches(&path, meta.is_dir()) {
                continue;
            }
            if meta.is_dir() {
                self.walk(top, &path, content)?;
            } else if meta.is_symlink() || (meta.is_file() && meta.len() <= self.max_file) {
                content.files.push(Path::new(top).join(&path).to_string_lossy().into_owned());
                content.bytes += meta.len();
            }
            content.huge |= content.files.len() > MAX_FILES || content.bytes > MAX_BYTES;
            if content.profile || content.huge {
                return Ok(());
            }
        }
        Ok(())
    }

    fn scripts(&mut self) -> Result<()> {
        for name in names(&self.here(".local/bin"))? {
            let path = format!(".local/bin/{name}");
            let here = self.here(&path);
            let Ok(meta) = here.symlink_metadata() else { continue };
            let skip = self.ignore.matches(Path::new(&name), false)
                || ["lm", "lomarchy"].contains(&name.as_str());
            if !skip && meta.is_file() && meta.len() <= self.max_file && is_script(&here) {
                self.add_file(Group::Scripts, &path);
            }
        }
        Ok(())
    }

    fn launchers(&mut self) -> Result<()> {
        let launcher = |name: &String| name.strip_suffix(".desktop").map(str::to_owned);
        if !self.here(LAUNCHERS).is_dir() {
            return Ok(());
        }
        let here: Vec<_> = names(&self.here(LAUNCHERS))?.iter().filter_map(launcher).collect();
        for name in &here {
            let path = format!("{LAUNCHERS}/{name}.desktop");
            let file = self.here(&path);
            let is_file = file.symlink_metadata().is_ok_and(|meta| meta.is_file());
            if !is_file || self.is_default(&path) {
                continue;
            }
            let text = String::from_utf8_lossy(&fs::read(&file)?).into_owned();
            let icon = text.lines().find_map(|line| line.strip_prefix("Icon=")).map(PathBuf::from);
            // An icon in the home folder belongs to the launcher.
            let icon = icon.filter(|icon| icon.is_file()).and_then(|icon| {
                Some(icon.strip_prefix(&self.ctx.paths.home).ok()?.to_str()?.to_owned())
            });
            let paths = std::iter::once(path).chain(icon).collect();
            self.add(Group::Launchers, name, "", true, What::Files(paths));
        }
        for name in self.shipped_launchers()? {
            if !here.contains(&name) {
                self.add(Group::RemovedLaunchers, &name, "", true, What::RemovedLauncher(name.clone()));
            }
        }
        Ok(())
    }

    /// The launchers a fresh Omarchy puts in the home folder. It has more than
    /// it installs: each region gets its own list.
    fn shipped_launchers(&self) -> Result<Vec<String>> {
        let omarchy = &self.ctx.paths.omarchy;
        let regions = omarchy.join("default/regions");
        if regions.is_dir() {
            let region = self.ctx.cmd("omarchy-region").text()?;
            let list = regions.join(&region).join("applications");
            let text =
                fs::read_to_string(&list).with_context(|| format!("cannot read {}", list.display()))?;
            let names = text.lines().filter_map(|line| line.split('#').next()).map(str::trim);
            return Ok(names.filter(|name| !name.is_empty()).map(str::to_owned).collect());
        }
        let names = names(&omarchy.join("applications"))?;
        Ok(names.iter().filter_map(|name| name.strip_suffix(".desktop")).map(str::to_owned).collect())
    }

    fn packages(&mut self, lists: &Lists) -> Result<()> {
        for (list, group) in [(List::Packages, Group::Packages), (List::Aur, Group::Aur)] {
            for name in lists.get(&list).into_iter().flatten() {
                self.add(group, name, "", true, What::Package(name.clone()));
            }
        }
        self.removed_packages()?;
        for (list, label) in [
            (List::Services, "Services"),
            (List::Units, "Your own systemd units"),
            (List::Groups, "User groups"),
            (List::Flatpaks, "Flatpak apps"),
            (List::VscodeExtensions, "VS Code extensions"),
            (List::Theme, "Theme"),
            (List::Background, "Background"),
        ] {
            let Some(items) = lists.get(&list).filter(|items| !items.is_empty()) else { continue };
            let note = items.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
            self.add(Group::More, label, note, true, What::List(list));
        }
        Ok(())
    }

    /// Packages of a fresh Omarchy that are missing here. Its list also grows
    /// with updates and differs per region, so only those pacman really removed
    /// are ticked.
    fn removed_packages(&mut self) -> Result<()> {
        let list = self.ctx.paths.omarchy.join("install/omarchy-base.packages");
        let Ok(text) = fs::read_to_string(list) else { return Ok(()) };
        let shipped = text.lines().filter_map(|line| line.split('#').next()?.split_whitespace().next());
        // `-T` prints what is not installed, counting what other packages provide.
        let output = self.ctx.cmd("pacman").arg("-T").args(shipped).capture()?;
        if ![0, 127].contains(&output.code) {
            bail!("pacman could not compare the packages: {}", output.stderr.trim());
        }
        let log = fs::read(self.ctx.paths.system("/var/log/pacman.log")).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        for name in output.stdout.lines().map(str::trim).filter(|name| !name.is_empty()) {
            let removed = log.contains(&format!("[ALPM] removed {name} ("));
            let note = if removed { "" } else { "missing, but you did not remove it" };
            self.add(Group::RemovedPackages, name, note, removed, What::RemovedPackage(name.into()));
        }
        Ok(())
    }
}

/// `path` without the files in `leave_out`, as the largest parts that contain
/// none of them.
pub fn without(ctx: &Ctx, path: &str, leave_out: &[&str]) -> Result<Vec<String>> {
    if !leave_out.iter().any(|file| Path::new(file).starts_with(path)) {
        return Ok(vec![path.to_owned()]);
    }
    let ignore = ignore()?;
    let here = ctx.paths.home.join(path);
    let mut parts = vec![];
    if here.is_dir() {
        for name in names(&here)? {
            if !ignore.matches(Path::new(&name), here.join(&name).is_dir()) {
                parts.extend(without(ctx, &format!("{path}/{name}"), leave_out)?);
            }
        }
    }
    Ok(parts)
}
