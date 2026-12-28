//! Folders that can never be deleted, whatever a rule or a person says.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use lm_core::{Ctx, config::Clean};

/// Folders of `~` that hold other things. They stay; what is in them may go.
const HOME_ROOTS: &[&str] = &[
    ".bun",
    ".cache",
    ".cargo",
    ".config",
    ".local",
    ".local/bin",
    ".local/lib",
    ".local/share",
    ".local/share/Trash",
    ".local/share/Trash/files",
    ".local/share/Trash/info",
    ".local/share/applications",
    ".local/share/fonts",
    ".local/state",
    ".mozilla",
    ".npm",
    ".rustup",
    ".var",
    ".var/app",
    "Desktop",
    "Documents",
    "Downloads",
    "Games",
    "Music",
    "Pictures",
    "Projects",
    "Public",
    "Templates",
    "Videos",
    "Work",
];

/// Nothing in these may go.
const HOME_WHOLE: &[&str] = &[
    ".aws",
    ".config/lomarchy",
    ".gnupg",
    ".kube",
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".local/state/lomarchy",
    ".password-store",
    ".pki",
    ".ssh",
];

/// Top-level system folders in which a rule may still name something.
const OPEN: &[&str] = &["media", "mnt", "opt", "run", "srv", "tmp", "var"];
const SYSTEM_ROOTS: &[&str] = &[
    "/run/media",
    "/run/user",
    "/var/cache/pacman/pkg",
    "/var/lib/docker",
    "/var/log/journal",
    "/var/spool",
    "/var/tmp",
];
const SYSTEM_WHOLE: &[&str] = &["/var/lib/pacman"];

#[derive(Clone, Debug)]
pub struct Protected {
    homes: Vec<PathBuf>,
    /// These and every folder above them.
    roots: Vec<PathBuf>,
    /// These, everything above and everything below.
    whole: Vec<PathBuf>,
}

/// A path with every link before its last part followed. The last part is kept,
/// because deleting a link deletes only the link.
pub fn real(path: &Path) -> io::Result<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => Ok(fs::canonicalize(parent)?.join(name)),
        _ => fs::canonicalize(path),
    }
}

impl Protected {
    pub fn new(ctx: &Ctx, clean: &Clean) -> Self {
        let home = ctx.paths.home.clone();
        let mut homes = vec![home.clone()];
        let mut roots: Vec<_> = HOME_ROOTS.iter().map(|name| home.join(name)).collect();
        roots.push(home.clone());
        roots.extend(SYSTEM_ROOTS.iter().map(PathBuf::from));
        roots.extend(clean.project_dirs.iter().map(|dir| ctx.paths.expand(dir)));
        roots.extend(user_dirs(ctx).into_iter().map(|(_, dir)| dir));
        let mut whole: Vec<_> = HOME_WHOLE.iter().map(|name| home.join(name)).collect();
        whole.extend(SYSTEM_WHOLE.iter().map(PathBuf::from));
        whole.extend(ctx.repo());
        for list in [&mut homes, &mut roots, &mut whole] {
            let followed: Vec<_> = list.iter().filter_map(|path| fs::canonicalize(path).ok()).collect();
            list.extend(followed);
        }
        Self { homes, roots, whole }
    }

    /// Why `path` may not be deleted.
    pub fn refuses(&self, path: &Path) -> Option<String> {
        if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
            return Some("it is not a full path".into());
        }
        // A folder above may be a link, so both spellings count.
        let real = real(path).unwrap_or_else(|_| path.to_owned());
        [path, &real].into_iter().find_map(|path| self.refuses_exactly(path))
    }

    fn refuses_exactly(&self, path: &Path) -> Option<String> {
        if self.roots.iter().any(|root| root.starts_with(path)) {
            return Some("It is a protected folder".into());
        }
        if self.whole.iter().any(|root| root.starts_with(path) || path.starts_with(root)) {
            return Some("It belongs to a protected folder".into());
        }
        if self.homes.iter().any(|home| path.starts_with(home)) {
            return None;
        }
        let mut parts = path.components().skip(1).map(|part| part.as_os_str());
        let open = parts.next().is_some_and(|top| OPEN.iter().any(|name| top == *name));
        let nested = parts.next().is_some();
        // `/var/cache` and the like hold what every program keeps there.
        let shared = path.starts_with("/var") && path.components().count() < 4;
        (!open || !nested || shared).then(|| "It is a system folder".into())
    }
}

/// `~/.config/user-dirs.dirs`: where Documents, Downloads and so on really are.
fn user_dirs(ctx: &Ctx) -> Vec<(String, PathBuf)> {
    let text = fs::read_to_string(ctx.paths.home.join(".config/user-dirs.dirs")).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once('=')?;
            let value = value.trim().trim_matches('"');
            let dir = match value.strip_prefix("$HOME") {
                Some(rest) => ctx.paths.home.join(rest.trim_matches('/')),
                None => PathBuf::from(value),
            };
            (key.starts_with("XDG_") && dir.is_absolute()).then(|| (key.to_owned(), dir))
        })
        .collect()
}

pub fn downloads(ctx: &Ctx) -> PathBuf {
    let found = user_dirs(ctx).into_iter().find(|(key, _)| key == "XDG_DOWNLOAD_DIR");
    // `$HOME` itself there means the folder is switched off.
    let folder = found.map(|(_, dir)| dir).filter(|dir| !ctx.paths.home.starts_with(dir));
    folder.unwrap_or_else(|| ctx.paths.expand("Downloads"))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use lm_core::testkit::Sandbox;

    use super::*;

    #[test]
    fn roots_are_refused_and_their_contents_are_not() {
        let sandbox = Sandbox::new();
        sandbox.write("home/.config/user-dirs.dirs", "XDG_DOCUMENTS_DIR=\"$HOME/Papers\"\n");
        let clean = Clean { project_dirs: vec!["~/code".into()], ..Clean::default() };
        let guard = Protected::new(&sandbox.ctx(), &clean);
        let home = sandbox.home();
        let refused = |path: &Path| guard.refuses(path).is_some();
        for path in ["/", "/home", "/usr", "/usr/lib/x", "/etc/hosts", "/var/lib", "/tmp", "/boot/x"] {
            assert!(refused(Path::new(path)), "{path}");
        }
        for name in [
            "",
            ".config",
            ".ssh",
            ".ssh/id_ed25519",
            "Documents",
            "Papers",
            "Downloads",
            ".cache",
            "code",
            ".local/state/lomarchy/record.json",
            ".cache/../.ssh",
        ] {
            assert!(refused(&home.join(name)), "~/{name}");
        }
        assert!(refused(&sandbox.repo()) && refused(&sandbox.repo().join("home")));
        assert!(refused(Path::new("relative")));
        for path in ["/tmp/x", "/var/tmp/x", "/var/cache/app"] {
            assert!(!refused(Path::new(path)), "{path}");
        }
        for name in [".cache/uv", ".config/app/Cache", "Documents/old", "code/a/.next"] {
            assert!(!refused(&home.join(name)), "~/{name}");
        }
    }

    #[test]
    fn a_folder_that_holds_the_repo_is_refused() {
        let mut sandbox = Sandbox::new();
        sandbox.write("home/mine/setup/lomarchy.jsonc", "{}");
        let mine = sandbox.home().join("mine");
        sandbox.opts.repo = Some(mine.join("setup"));
        let guard = Protected::new(&sandbox.ctx(), &Clean::default());
        assert!(guard.refuses(&mine).is_some());
        assert!(guard.refuses(&mine.join("other")).is_none());
    }

    #[test]
    fn a_link_does_not_hide_a_root() {
        let sandbox = Sandbox::new();
        sandbox.write("home/.ssh/key", "x");
        sandbox.write("home/.config/x", "x");
        symlink(sandbox.home(), sandbox.home().join("loop")).unwrap();
        let guard = Protected::new(&sandbox.ctx(), &Clean::default());
        assert!(guard.refuses(&sandbox.home().join("loop/.ssh")).is_some());
        assert!(guard.refuses(&sandbox.home().join("loop/.config")).is_some());
        // The link itself may go: only the link would be deleted.
        assert!(guard.refuses(&sandbox.home().join("loop")).is_none());
    }
}
