//! Deleting what was chosen. Each item is looked at once more right before.

use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Result, bail};
use walkdir::WalkDir;

use crate::{
    decide::Group,
    find, guard,
    in_use::InUse,
    item::{How, Item},
    scan::gather,
    settings::Settings,
    trash,
    walk::Walker,
};

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Deleted,
    Trashed,
    /// It changed since the scan.
    LeftAlone(String),
    Failed(String),
}

/// What happened to one item.
#[derive(Clone, Debug, PartialEq)]
pub struct Done {
    pub name: String,
    pub outcome: Outcome,
    pub freed: u64,
}

pub struct Deleter<'a> {
    ctx: &'a Ctx,
    settings: &'a Settings,
    walker: &'a mut Walker,
    in_use: InUse,
    /// Repos that still list a worktree that is gone.
    prune: BTreeSet<PathBuf>,
    pub root_works: bool,
}

/// What needs root goes first, while the password is fresh.
pub fn order(items: &mut [Item]) {
    items.sort_by_key(|item| !item.found.needs_root());
}

/// Asks for the sudo password now, so nothing asks in the middle.
pub fn password(ctx: &Ctx) -> bool {
    ctx.sudo("-v").status().is_ok_and(|code| code == 0)
}

impl<'a> Deleter<'a> {
    pub fn new(ctx: &'a Ctx, settings: &'a Settings, walker: &'a mut Walker) -> Self {
        Self {
            ctx,
            settings,
            walker,
            in_use: InUse::look(ctx),
            prune: BTreeSet::new(),
            root_works: true,
        }
    }

    pub fn delete(&mut self, item: &Item) -> Done {
        let name = item.name.clone();
        let done = |outcome, freed| Done { name: name.clone(), outcome, freed };
        if item.found.needs_root() && !self.root_works {
            return done(Outcome::Failed("sudo was not allowed".into()), 0);
        }
        let now = match self.look_again(item) {
            Ok(now) => now,
            Err(reason) => return done(Outcome::LeftAlone(reason), 0),
        };
        let to_trash = now.goes_to_trash(self.settings.options.permanent);
        let result = match &now.found.how {
            How::Run(lines) => lines.iter().try_for_each(|line| line.cmd(self.ctx).text().map(drop)),
            How::Delete if to_trash => {
                now.found.paths.iter().try_for_each(|path| trash::put(self.ctx, &guard::real(path)?))
            }
            How::Delete => now.found.paths.iter().try_for_each(|path| remove(&guard::real(path)?)),
        };
        // Its folder has a new date now, which is no use by anyone.
        self.walker
            .touched
            .extend(now.found.paths.iter().filter_map(|path| Some(path.parent()?.to_owned())));
        if !to_trash && result.is_ok() {
            self.prune.extend(now.worktree_of.iter().cloned());
        }
        let freed = match (&result, now.found.paths.is_empty()) {
            _ if to_trash => 0,
            // The difference also counts when only a part could be deleted.
            (_, false) => now.bytes.frees.saturating_sub(self.left(&now)),
            (Ok(()), true) => now.bytes.sure(),
            (Err(_), true) => 0,
        };
        match result {
            Ok(()) if to_trash => done(Outcome::Trashed, freed),
            Ok(()) => done(Outcome::Deleted, freed),
            Err(error) => done(Outcome::Failed(format!("{error:#}")), freed),
        }
    }

    fn left(&self, item: &Item) -> u64 {
        let there: Vec<_> =
            item.found.paths.iter().filter(|path| path.symlink_metadata().is_ok()).cloned().collect();
        self.walker.walk(&there).frees
    }

    /// The item as it is now, or why it may no longer go.
    fn look_again(&mut self, item: &Item) -> Result<Item, String> {
        if !self.in_use.is_fresh() {
            self.in_use = InUse::look(self.ctx);
        }
        let found = if item.found.from_tool {
            let again = find::again(self.ctx, self.settings, &item.found);
            again.map_err(|error| format!("{error:#}"))?.ok_or("it changed since the scan")?
        } else {
            item.found.clone()
        };
        let now = gather(self.ctx, self.settings, self.walker, &self.in_use, found);
        let now = now.ok_or("it is already gone")?;
        if now.ids != item.ids || now.found.paths != item.found.paths {
            return Err("it was replaced since the scan".into());
        }
        // A person said yes to an item of theirs to decide, but only as it was.
        let allowed = match item.group() {
            Group::Goes => now.group() == Group::Goes,
            Group::YourCall => now.group() != Group::Stays,
            Group::Stays => false,
        };
        if allowed { Ok(now) } else { Err(now.why.text()) }
    }

    /// Tells git about deleted worktrees.
    pub fn finish(self) {
        for repo in &self.prune {
            // The list also heals by itself, so a failure changes nothing.
            let _ = self.ctx.git_at(repo).cmd().args(["worktree", "prune"]).change().capture();
        }
    }
}

/// Deletes a file, a link or a folder. A link is never followed.
fn remove(path: &Path) -> Result<()> {
    let once = || {
        if fs::symlink_metadata(path)?.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    };
    let result = match once() {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            unlock(path);
            once()
        }
        other => other,
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => bail!("cannot delete {}: {error}", path.display()),
    }
}

/// Some tools write-protect their folders, which stops deletion inside them.
fn unlock(path: &Path) {
    for entry in WalkDir::new(path).follow_links(false).follow_root_links(false) {
        let Ok(entry) = entry else { continue };
        if let Ok(meta) = entry.metadata()
            && meta.is_dir()
        {
            let mode = meta.permissions().mode() | 0o700;
            let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(mode));
        }
    }
}

#[cfg(test)]
mod tests;
