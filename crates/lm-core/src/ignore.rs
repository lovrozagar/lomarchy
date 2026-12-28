//! `files.ignore`: the part of rsync's exclude patterns people use.
//!
//! - `*.log` matches that name at any depth
//! - `/uv` matches only directly inside the tracked directory
//! - `a/b` matches those last path parts at any depth
//! - `cache/` matches directories only
//! - `*` stops at `/`, `**` does not

use std::path::Path;

use anyhow::Result;
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};

use crate::failure::Failure;

#[derive(Clone, Debug)]
pub struct Ignore {
    any: GlobSet,
    dirs: GlobSet,
}

impl Ignore {
    pub fn new(patterns: &[String]) -> Result<Self> {
        let (mut any, mut dirs) = (GlobSetBuilder::new(), GlobSetBuilder::new());
        for pattern in patterns {
            let (body, only_dirs) = match pattern.strip_suffix('/') {
                Some(body) => (body, true),
                None => (pattern.as_str(), false),
            };
            let glob = match body.strip_prefix('/') {
                Some(anchored) => anchored.to_owned(),
                None => format!("**/{body}"),
            };
            let glob = GlobBuilder::new(&glob).literal_separator(true).build().map_err(|error| {
                Failure::usage(format!("`{pattern}` in files.ignore is not a valid pattern: {error}"))
            })?;
            if only_dirs {
                dirs.add(glob)
            } else {
                any.add(glob)
            };
        }
        Ok(Self { any: any.build()?, dirs: dirs.build()? })
    }

    /// `path` is relative to the tracked directory.
    pub fn matches(&self, path: &Path, is_dir: bool) -> bool {
        self.any.is_match(path) || (is_dir && self.dirs.is_match(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_rsync() {
        let patterns = ["*.log", "/uv", "a/b", "cache/", "python3.*"].map(String::from);
        let ignore = Ignore::new(&patterns).unwrap();
        let hit = |path: &str, dir| ignore.matches(Path::new(path), dir);
        assert!(hit("x.log", false) && hit("deep/er/x.log", false));
        assert!(hit("uv", false) && !hit("sub/uv", false));
        assert!(hit("a/b", false) && hit("x/a/b", false) && !hit("b", false));
        assert!(hit("cache", true) && !hit("cache", false));
        assert!(hit("python3.15", false) && !hit("python3", false));
    }
}
