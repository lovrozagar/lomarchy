//! Shell-style patterns: `*` skips hidden files, `**` crosses folders and never
//! follows a link.

use std::{
    fs,
    path::{Path, PathBuf},
};

use globset::{GlobBuilder, GlobMatcher};
use lm_core::{Failure, Result};

pub fn escape(text: &str) -> String {
    text.chars().fold(String::new(), |mut out, c| {
        if "*?[]{}\\".contains(c) {
            out.push('\\');
        }
        out.push(c);
        out
    })
}

/// Existing paths that match an absolute pattern, sorted.
pub fn expand(pattern: &str) -> Result<Vec<PathBuf>> {
    let mut found = vec![PathBuf::from("/")];
    for part in pattern.split('/').filter(|part| !part.is_empty()) {
        if part == "**" {
            let mut all = vec![];
            found.iter().for_each(|dir| below(dir, &mut all));
            found = all;
        } else if part.contains(['*', '?', '[', '{', '\\']) {
            let matcher = matcher(part, pattern)?;
            let hidden = part.starts_with('.');
            found = found
                .iter()
                .flat_map(|dir| children(dir))
                .filter(|path| {
                    let name = path.file_name().unwrap_or_default();
                    matcher.is_match(name) && (hidden || !name.to_string_lossy().starts_with('.'))
                })
                .collect();
        } else {
            found.iter_mut().for_each(|path| path.push(part));
            found.retain(|path| path.symlink_metadata().is_ok());
        }
    }
    found.sort();
    found.dedup();
    Ok(found)
}

fn matcher(part: &str, pattern: &str) -> Result<GlobMatcher> {
    let glob = GlobBuilder::new(part).backslash_escape(true).build();
    let glob =
        glob.map_err(|error| Failure::usage(format!("`{pattern}` is not a valid pattern: {error}")))?;
    Ok(glob.compile_matcher())
}

/// Everything directly in a folder, hidden files included, sorted. An unreadable
/// folder has nothing to offer.
pub fn children(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return vec![] };
    let mut found: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
    found.sort();
    found
}

fn below(dir: &Path, found: &mut Vec<PathBuf>) {
    found.push(dir.to_owned());
    for path in children(dir) {
        if path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            below(&path, found);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn expands_like_a_shell() {
        let dir = tempfile::tempdir().unwrap();
        for file in ["a-tmp/x", "b-tmp/.hidden", "c/deep/er/x", "odd[1]/x"] {
            let path = dir.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        symlink("/", dir.path().join("c/link")).unwrap();
        let base = escape(&dir.path().display().to_string());
        let names = |pattern: &str| -> Vec<String> {
            let found = expand(&format!("{base}/{pattern}")).unwrap();
            found.iter().map(|p| p.strip_prefix(dir.path()).unwrap().display().to_string()).collect()
        };
        assert_eq!(names("*-tmp"), ["a-tmp", "b-tmp"]);
        assert_eq!(names("b-tmp/*"), Vec::<String>::new());
        assert_eq!(names("b-tmp/.h*"), ["b-tmp/.hidden"]);
        assert_eq!(names("{a,b}-tmp"), ["a-tmp", "b-tmp"]);
        assert_eq!(names("c/**/x"), ["c/deep/er/x"]);
        assert_eq!(names("missing/*"), Vec::<String>::new());
        assert_eq!(names(&format!("{}/*", escape("odd[1]"))), ["odd[1]/x"]);
        assert!(expand("/a/[").is_err());
    }
}
