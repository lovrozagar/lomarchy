//! Scratch folders and build output in your projects.

use std::path::{Path, PathBuf};

use lm_core::{Result, config::ComesBack::Rebuild, ignore::Ignore};
use walkdir::WalkDir;

use super::Finder;
use crate::{glob, item::Found};

/// Every existing folder that `clean.scratchDirs` names.
pub fn scratch_dirs(f: Finder<'_>) -> Result<Vec<PathBuf>> {
    let mut dirs = vec![];
    for pattern in &f.settings.clean.scratch_dirs {
        let patterns = match pattern.contains("{project}") {
            true => {
                let project = |path: &PathBuf| glob::escape(&path.display().to_string());
                f.settings.projects.iter().map(|p| pattern.replace("{project}", &project(p))).collect()
            }
            false => vec![pattern.clone()],
        };
        for pattern in patterns {
            let home = glob::escape(&f.ctx.paths.home.display().to_string());
            let pattern = match pattern.strip_prefix("~/") {
                Some(rest) => format!("{home}/{rest}"),
                None if pattern.starts_with('/') => pattern,
                None => format!("{home}/{pattern}"),
            };
            dirs.extend(glob::expand(&pattern)?);
        }
    }
    dirs.retain(|dir| dir.is_dir());
    dirs.sort();
    dirs.dedup();
    Ok(dirs)
}

pub fn scratch(f: Finder<'_>) -> Result<Vec<Found>> {
    let patterns = &f.settings.clean.scratch_keep;
    let keep = Ignore::new(patterns)?;
    let dirs = scratch_dirs(f)?;
    // A pattern with a folder in it can also name something further down.
    let deep = patterns.iter().any(|pattern| pattern.trim_end_matches('/').contains('/'));
    let mut found = vec![];
    for dir in &dirs {
        for path in glob::children(dir) {
            // A scratch folder inside another one is looked at on its own.
            if dirs.iter().any(|other| other.starts_with(&path)) {
                continue;
            }
            let title = format!("Old scratch in {}", f.ctx.paths.tilde(dir));
            let mut item = Found::new("scratch", &title, Rebuild, f.setting);
            item.kept = kept(&keep, dir, &path, deep);
            found.push(item.path(path));
        }
    }
    Ok(found)
}

fn kept(keep: &Ignore, dir: &Path, path: &Path, deep: bool) -> Option<String> {
    let hit = |path: &Path| {
        let is_dir = path.symlink_metadata().is_ok_and(|meta| meta.is_dir());
        keep.matches(path.strip_prefix(dir).unwrap_or(path), is_dir)
    };
    if hit(path) {
        return Some("Named in clean.scratchKeep".into());
    }
    let inside = |entry: walkdir::DirEntry| {
        // Plain names only protect what is directly in the scratch folder.
        let below = entry.path().strip_prefix(dir).unwrap_or(entry.path());
        let name = Path::new(entry.file_name());
        hit(entry.path()) && !keep.matches(name, entry.file_type().is_dir()) && below != name
    };
    (deep && WalkDir::new(path).into_iter().flatten().any(inside))
        .then(|| "Holds something named in clean.scratchKeep".into())
}

pub fn next_output(f: Finder<'_>) -> Result<Vec<Found>> {
    let mut found = vec![];
    for dir in &f.settings.clean.project_dirs {
        let mut entries = WalkDir::new(f.ctx.paths.expand(dir)).max_depth(6).into_iter();
        while let Some(entry) = entries.next() {
            let Ok(entry) = entry else { continue };
            if !entry.file_type().is_dir() {
                continue;
            }
            let name = entry.file_name();
            if name == ".next" {
                let item = Found::new("next-output", "Next.js build output", Rebuild, f.setting);
                found.push(item.path(entry.path()));
            }
            if name == ".next" || name == "node_modules" || name == ".git" {
                entries.skip_current_dir();
            }
        }
    }
    Ok(found)
}
