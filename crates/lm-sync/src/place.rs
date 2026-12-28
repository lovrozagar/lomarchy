//! A path as typed on the command line, turned into one the config can hold.

use std::{
    fs,
    path::{Component, Path, PathBuf},
};

use lm_core::{
    Config, Ctx,
    tracked::{self, Scope, shown},
};

#[derive(Debug)]
pub struct Place {
    pub scope: Scope,
    /// Relative to `~`, or absolute. Empty for `~` itself.
    pub path: String,
    /// The full path, without `.` and `..`.
    pub full: PathBuf,
    /// Where the file really is.
    pub here: PathBuf,
}

impl Place {
    /// Accepts `~/x`, an absolute path, and a relative one. That is relative to
    /// the current folder if it exists there, and else to `~`, as in the config.
    pub fn new(ctx: &Ctx, text: &str) -> Self {
        let expanded = ctx.paths.expand(text);
        let local = ctx.env("PWD").map(|dir| Path::new(dir).join(text));
        let full = match local {
            Some(local) if !text.starts_with('~') && local.symlink_metadata().is_ok() => local,
            _ => expanded,
        };
        let full = tidy(&full);
        let home = &ctx.paths.home;
        let real_home = fs::canonicalize(home).unwrap_or_else(|_| home.clone());
        if let Ok(rest) = full.strip_prefix(home).or_else(|_| full.strip_prefix(&real_home)) {
            let path = rest.to_string_lossy().into_owned();
            return Self { scope: Scope::Home, here: home.join(rest), path, full };
        }
        let rest = full.strip_prefix(&ctx.paths.root).or_else(|_| full.strip_prefix("/"));
        let path = format!("/{}", rest.unwrap_or(&full).display());
        Self { scope: Scope::System, here: ctx.paths.system(&path), path, full }
    }

    pub fn shown(&self) -> String {
        shown(self.scope, &self.path)
    }

    pub fn is_secret(&self, config: &Config) -> bool {
        self.scope == Scope::Home && tracked::is_secret(config, &self.path)
    }

    /// Whether a tracked path is this one or lies below it.
    pub fn covers(&self, scope: Scope, path: &str) -> bool {
        self.scope == scope && Path::new(path).starts_with(&self.path)
    }

    /// Whether this path is, or lies below, a tracked one.
    pub fn is_below(&self, scope: Scope, path: &str) -> bool {
        self.scope == scope && Path::new(&self.path).starts_with(path)
    }

    pub fn is(&self, scope: Scope, path: &str) -> bool {
        self.scope == scope && Path::new(&self.path) == Path::new(path)
    }
}

/// Removes `.` and `..` without following links.
fn tidy(path: &Path) -> PathBuf {
    let mut tidy = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                tidy.pop();
            }
            part => tidy.push(part),
        }
    }
    tidy
}
