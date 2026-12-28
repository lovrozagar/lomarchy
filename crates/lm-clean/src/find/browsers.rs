//! Chromium-style browsers and apps: offline copies of websites, temporary site
//! storage and the HTTP cache. Logins, extensions and site data are not touched.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Result, config::ComesBack::Itself};

use super::Finder;
use crate::{checkout::Checkouts, decide::Check, glob, item::Found};

/// Folders that hold profiles, with whether the browser is running.
fn browsers(f: Finder<'_>) -> Result<Vec<(PathBuf, Check)>> {
    let mut found = vec![];
    for place in [".config/*", ".config/*/*", ".local/share/*"] {
        let base = glob::escape(&f.ctx.paths.home.display().to_string());
        for state in glob::expand(&format!("{base}/{place}/Local State"))? {
            let root = state.parent().unwrap_or(&state).to_owned();
            let profile = glob::children(&root).iter().any(|dir| {
                let name = dir.file_name().unwrap_or_default().to_string_lossy();
                dir.is_dir() && (name == "Default" || name.starts_with("Profile "))
            });
            if profile {
                let lock = running(f.ctx, &root);
                found.push((root, lock));
            }
        }
    }
    Ok(found)
}

/// The lock is a link to `<host>-<process>`. A crashed browser leaves it behind.
fn running(ctx: &Ctx, root: &Path) -> Check {
    let place = ctx.paths.tilde(root);
    let process = match fs::read_link(root.join("SingletonLock")) {
        Ok(lock) => lock.to_string_lossy().rsplit('-').next().and_then(|id| id.parse::<u32>().ok()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Check::No,
        Err(_) => None,
    };
    match process {
        Some(id) if ctx.paths.system(&format!("/proc/{id}")).exists() => {
            Check::Yes(format!("The browser with the profile {place} is running"))
        }
        Some(_) => Check::No,
        None => Check::Unclear(format!("the browser lock in {place} cannot be read")),
    }
}

pub fn offline(f: Finder<'_>) -> Result<Vec<Found>> {
    let mut found = vec![];
    for (root, lock) in browsers(f)? {
        let base = glob::escape(&root.display().to_string());
        // One folder per website, and one per website's temporary storage.
        for place in ["*/Service Worker/CacheStorage/*", "*/File System/[0-9]*/t"] {
            for path in glob::expand(&format!("{base}/{place}"))? {
                let item =
                    Found::new("browser-offline", "Offline copies of websites", Itself, f.setting);
                let item = item.path(path).checkouts(Checkouts::Ignore);
                found.push(Found { in_use: lock.clone(), ..item });
            }
        }
    }
    Ok(found)
}

pub fn http(f: Finder<'_>) -> Result<Vec<Found>> {
    let config = f.home(".config");
    let mut caches: Vec<(PathBuf, Check)> = browsers(f)?
        .into_iter()
        .filter_map(|(root, lock)| Some((f.home(".cache").join(root.strip_prefix(&config).ok()?), lock)))
        .collect();
    // These can outlive the profiles they belonged to.
    for name in ["google-chrome", "chromium"] {
        let cache = f.home(".cache").join(name);
        if !caches.iter().any(|(path, _)| *path == cache) {
            caches.push((cache, running(f.ctx, &config.join(name))));
        }
    }
    caches.retain(|(path, _)| path.is_dir());
    let item = |(path, in_use)| {
        let item = Found::new("browser-http", "Browser caches", Itself, f.setting);
        Found { in_use, ..item.path(path).checkouts(Checkouts::Ignore) }
    };
    Ok(caches.into_iter().map(item).collect())
}
