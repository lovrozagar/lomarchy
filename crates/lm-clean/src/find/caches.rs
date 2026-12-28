//! Downloads and compiled files that programs keep to be faster.

use std::path::{Path, PathBuf};

use lm_core::{
    Result,
    config::ComesBack::{Itself, Rebuild},
};
use walkdir::WalkDir;

use super::Finder;
use crate::{
    checkout::Checkouts,
    decide::Age,
    glob,
    item::{Found, Line, Sizing},
};

impl Finder<'_> {
    /// A whole cache that its own tool empties.
    fn cache(&self, task: &str, title: &str, dir: PathBuf, words: &[&str]) -> Vec<Found> {
        if !self.ctx.have(words[0]) || !dir.is_dir() {
            return vec![];
        }
        vec![Found::new(task, title, Itself, self.setting).path(dir).run([Line::new(words)])]
    }

    /// Entries of a cache that can go one by one.
    fn entries(&self, task: &str, title: &str, dir: &Path) -> Vec<Found> {
        self.each(dir, || Found::new(task, title, Itself, self.setting).checkouts(Checkouts::Ignore))
    }

    /// Single files of a cache.
    fn files(&self, task: &str, title: &str, dir: &Path) -> Vec<Found> {
        WalkDir::new(dir)
            .into_iter()
            .flatten()
            .filter(|entry| !entry.file_type().is_dir())
            .map(|entry| Found::new(task, title, Itself, self.setting).path(entry.into_path()))
            .collect()
    }

    /// A folder that a program names, or its usual place.
    fn asked(&self, words: &[&str], usual: &str) -> PathBuf {
        let said = self.ctx.cmd(words[0]).args(&words[1..]).cwd(&self.ctx.paths.home).text();
        let said = said.ok().map(|path| PathBuf::from(path.trim())).filter(|path| path.is_absolute());
        said.unwrap_or_else(|| self.home(usual))
    }
}

pub fn npm(f: Finder<'_>) -> Result<Vec<Found>> {
    Ok(f.cache("npm", "npm cache", f.home(".npm/_cacache"), &["npm", "cache", "clean", "--force"]))
}

pub fn pnpm(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("pnpm") {
        return Ok(vec![]);
    }
    let store = f.asked(&["pnpm", "store", "path"], ".local/share/pnpm/store");
    let unused = Age::Unused("No project uses these packages, they download again when needed".into());
    let found = f.cache("pnpm", "pnpm packages", store, &["pnpm", "store", "prune"]);
    Ok(found.into_iter().map(|item| item.age(unused.clone()).sizing(Sizing::AtMost)).collect())
}

pub fn bun(f: Finder<'_>) -> Result<Vec<Found>> {
    let dirs = [".bun/install/cache", ".cache/.bun/install/cache"];
    Ok(dirs.iter().flat_map(|dir| f.entries("bun", "bun packages", &f.home(dir))).collect())
}

pub fn uv(f: Finder<'_>) -> Result<Vec<Found>> {
    let dir = f.home(".cache/uv");
    let unused = Age::Unused("uv no longer uses these entries, they come back when needed".into());
    let found = f.cache("uv", "uv cache", dir, &["uv", "cache", "prune"]);
    Ok(found.into_iter().map(|item| item.age(unused.clone()).sizing(Sizing::AtMost)).collect())
}

pub fn pip(f: Finder<'_>) -> Result<Vec<Found>> {
    Ok(f.files("pip", "pip downloads", &f.home(".cache/pip")))
}

pub fn go_cache(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("go") {
        return Ok(vec![]);
    }
    let dir = f.asked(&["go", "env", "GOCACHE"], ".cache/go-build");
    Ok(f.cache("go-cache", "Go build cache", dir, &["go", "clean", "-cache"]))
}

pub fn go_modules(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("go") {
        return Ok(vec![]);
    }
    let dir = f.asked(&["go", "env", "GOMODCACHE"], "go/pkg/mod");
    Ok(f.cache("go-modules", "Go modules", dir, &["go", "clean", "-modcache"]))
}

pub fn cargo_sources(f: Finder<'_>) -> Result<Vec<Found>> {
    let registries = glob::children(&f.home(".cargo/registry/src"));
    Ok(registries.iter().flat_map(|dir| f.entries("cargo-sources", "Rust crate sources", dir)).collect())
}

pub fn cargo_crates(f: Finder<'_>) -> Result<Vec<Found>> {
    let registries = glob::children(&f.home(".cargo/registry/cache"));
    Ok(registries
        .iter()
        .flat_map(|dir| f.entries("cargo-crates", "Rust crate downloads", dir))
        .collect())
}

pub fn node_compile_cache(f: Finder<'_>) -> Result<Vec<Found>> {
    let task = "node-compile-cache";
    let caches = WalkDir::new(f.home(".cache")).max_depth(3).into_iter().flatten();
    let caches = caches.filter(|entry| entry.file_type().is_dir() && entry.file_name() == task);
    Ok(caches.flat_map(|entry| f.entries(task, "Compiled Node.js code", entry.path())).collect())
}

pub fn thumbnails(f: Finder<'_>) -> Result<Vec<Found>> {
    Ok(f.files("thumbnails", "Thumbnails", &f.home(".cache/thumbnails")))
}

pub fn yay(f: Finder<'_>) -> Result<Vec<Found>> {
    Ok(f.each(&f.home(".cache/yay"), || {
        Found::new("yay", "AUR build folders", Rebuild, f.setting).checkouts(Checkouts::Packages)
    }))
}
