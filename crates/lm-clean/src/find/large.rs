//! Large and old things that no task covers. These are only ever asked about.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use lm_core::{
    Result,
    config::ComesBack::{Never, Rebuild},
};
use walkdir::WalkDir;

use super::{Finder, projects::scratch_dirs};
use crate::{checkout::Checkouts, glob, guard::downloads, item::Found};

/// Caches in `~/.cache` that a task looks after, even when it is off.
const COVERED: &[&str] = &[
    ".bun",
    "chromium",
    "go-build",
    "google-chrome",
    "mise",
    "node-compile-cache",
    "pip",
    "thumbnails",
    "uv",
    "yay",
];

pub fn find(f: Finder<'_>, before: &[Found]) -> Result<Vec<Found>> {
    let clean = &f.settings.clean;
    let over = clean.report_over;
    let large = |title: &str, path: &Path| {
        let mut item = Found::new("large", title, Rebuild, f.setting).path(path);
        item.at_least = over.0;
        item.no_task(format!("Larger than {over}, and no task covers it"))
    };
    let mut found = vec![];

    let scratch = scratch_dirs(f)?;
    for path in glob::children(&f.home(".cache")) {
        let known = |name: &OsStr| COVERED.iter().any(|covered| name == *covered);
        let task = path.file_name().is_some_and(known)
            || scratch.iter().any(|dir| dir.starts_with(&path) || path.starts_with(dir))
            || before
                .iter()
                .flat_map(|item| &item.paths)
                .any(|p| p.starts_with(&path) || path.starts_with(p));
        if !task {
            found.push(large("Large caches", &path));
        }
    }

    for dir in &clean.project_dirs {
        let dir = f.ctx.paths.expand(dir);
        for tree in
            glob::expand(&format!("{}/*/.worktrees/*", glob::escape(&dir.display().to_string())))?
        {
            if tree.join(".git").exists() {
                found.push(large("Old worktrees", &tree));
            }
        }
        for (path, project) in rebuilt(&dir) {
            let mut item = large("Old build folders", &path).checkouts(Checkouts::Ignore);
            // An active project still needs them, however old they are.
            item.used_with = Some(project);
            found.push(item);
        }
    }

    let limit = u64::from(clean.report_downloads_days);
    for path in glob::children(&downloads(f.ctx)) {
        let mut setting = f.setting;
        setting.days = clean.report_downloads_days;
        let item = Found::new("downloads", "Old downloads", Never, setting).path(path);
        found.push(item.no_task(format!("In Downloads for over {limit} days; these do not come back")));
    }
    Ok(found)
}

/// `node_modules` and Rust's `target`, each with its project.
fn rebuilt(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut found = vec![];
    let mut entries = WalkDir::new(dir).max_depth(4).into_iter();
    while let Some(entry) = entries.next() {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name();
        let Some(project) = entry.path().parent() else { continue };
        let built = name == "target" && project.join("Cargo.toml").is_file();
        if name == "node_modules" || built {
            found.push((entry.path().to_owned(), project.to_owned()));
        }
        if name == "node_modules" || built || name == ".git" {
            entries.skip_current_dir();
        }
    }
    found
}

/// What a folder browsed by hand is, so it is deleted the right way.
pub fn by_hand(path: &Path, home: &Path) -> lm_core::config::ComesBack {
    use lm_core::config::ComesBack::Itself;
    let sibling = |name: &str| path.parent().is_some_and(|dir| dir.join(name).is_file());
    let name = path.file_name().unwrap_or_default();
    if path.starts_with(home.join(".cache")) {
        Itself
    } else if (name == "node_modules" && sibling("package.json"))
        || (name == "target" && sibling("Cargo.toml"))
    {
        Rebuild
    } else {
        Never
    }
}
