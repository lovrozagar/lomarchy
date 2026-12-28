//! Settings areas: the tracked paths, grouped by the app they belong to.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lm_core::{
    Config, Ctx, Result,
    config_file::NAME,
    ignore::Ignore,
    tracked::{self, Scope, Tracked},
};
use serde::Serialize;

/// Folders that hold one folder or file per app.
const PARENTS: &[&str] = &[
    ".config",
    ".local/share",
    ".local/state",
    ".local/lib",
    ".local",
    "/etc",
    "/usr/local/bin",
    "/usr/local",
    "/usr",
    "/",
];

/// The area of `lomarchy.jsonc` itself.
pub const OWN: &str = "lomarchy";

/// One tracked path.
#[derive(Clone, Debug, Serialize)]
pub struct Place {
    pub area: String,
    /// The real file or folder, with `~`.
    pub path: String,
    /// The comment next to it in `lomarchy.jsonc`.
    pub purpose: String,
    /// Whether it is on this machine.
    pub exists: bool,
    #[serde(skip)]
    pub here: PathBuf,
    #[serde(skip)]
    pub system: bool,
}

/// `lomarchy.jsonc` first, then the tracked paths by area.
pub fn places(ctx: &Ctx, config: &Config, text: &str) -> Result<Vec<Place>> {
    let mut places = vec![];
    for item in tracked::list(ctx, config)? {
        let patch = patch_of(config, &item);
        let folder = item.here.is_dir();
        let shown = match item.scope {
            Scope::Home => format!("~/{}", item.path),
            Scope::System => item.path.clone(),
        };
        places.push(Place {
            area: patch.cloned().unwrap_or_else(|| area(&item, folder)),
            path: if folder { format!("{shown}/") } else { shown },
            purpose: comment(text, patch.unwrap_or(&item.path), item.host_only),
            exists: item.here.symlink_metadata().is_ok(),
            system: item.scope == Scope::System,
            here: item.here,
        });
    }
    places.sort_by_cached_key(|place| place.area.to_lowercase());
    let own = ctx.repo()?.join(NAME);
    places.insert(
        0,
        Place {
            area: OWN.into(),
            path: ctx.paths.tilde(&own),
            purpose: "What lm keeps in sync, and how".into(),
            exists: true,
            here: own,
            system: false,
        },
    );
    Ok(places)
}

pub fn list(ctx: &Ctx) -> Result<()> {
    let file = ctx.config_file()?;
    let places = places(ctx, &file.config()?, file.text())?;
    let rows = places.iter().map(|place| {
        let note = if place.exists { "" } else { "(not on this machine)" };
        let purpose = format!("{} {note}", place.purpose);
        vec![place.area.clone(), place.path.clone(), purpose.trim().to_owned()]
    });
    ctx.ui.table(&rows.collect::<Vec<_>>());
    ctx.ui.json(&places)
}

/// The patch a system file belongs to.
pub fn patch_of<'a>(config: &'a Config, item: &Tracked) -> Option<&'a String> {
    let system = item.scope == Scope::System;
    config.system.patches.iter().find(|name| system && tracked::patch_files(name).contains(&item.path))
}

/// `.config/hypr/bindings.lua` is `hypr`, `.bashrc` is `bashrc`.
fn area(item: &Tracked, folder: bool) -> String {
    let path = Path::new(&item.path);
    let below = PARENTS
        .iter()
        .filter_map(|parent| path.strip_prefix(parent).ok())
        .find(|rest| !rest.as_os_str().is_empty())
        .unwrap_or(path);
    let first = below.components().next().map(|part| Path::new(part.as_os_str())).unwrap_or(below);
    let alone = below.components().count() == 1 && !folder && !item.repo.is_dir();
    let name = if alone { first.file_stem() } else { Some(first.as_os_str()) };
    let name = name.unwrap_or(first.as_os_str()).to_string_lossy();
    name.trim_start_matches('.').to_owned()
}

/// The comment behind a tracked path, or the one above its block:
///
/// ```jsonc
/// // Terminals
/// ".config/foot",
/// ".bashrc", // Shell
/// ```
fn comment(text: &str, path: &str, host_only: bool) -> String {
    let literal = serde_json::Value::from(path).to_string();
    let section = match (host_only, path.starts_with('/')) {
        (true, _) => "\"hosts\"",
        (false, true) => "\"system\"",
        (false, false) => "\"files\"",
    };
    let start = text.find(section).unwrap_or(0);
    let lines: Vec<_> = text[start..].lines().map(str::trim).collect();
    let Some(at) = lines.iter().position(|line| line.contains(&literal)) else { return String::new() };
    let behind = lines[at].split_once(&literal).map_or("", |(_, behind)| behind);
    if let Some((between, comment)) = behind.split_once("//")
        && !between.contains('"')
    {
        return comment.trim().to_owned();
    }
    if !lines[at].starts_with(&literal) {
        return String::new();
    }
    let above =
        lines[..at].iter().rev().take_while(|line| line.starts_with('"') || line.starts_with("//"));
    let mut comments: Vec<_> = above
        .skip_while(|line| !line.starts_with("//"))
        .take_while(|line| line.starts_with("//"))
        .map(|line| line.trim_start_matches('/').trim())
        .collect();
    comments.reverse();
    comments.join(" ")
}

/// Every file and link below `root`, or `root` itself. Unreadable folders are
/// skipped.
pub fn files(root: &Path, ignore: &Ignore) -> Vec<PathBuf> {
    fn walk(root: &Path, dir: &Path, ignore: &Ignore, found: &mut Vec<PathBuf>) {
        let Ok(children) = fs::read_dir(dir) else { return };
        for child in children.flatten() {
            let path = child.path();
            let Ok(kind) = child.file_type() else { continue };
            if path.strip_prefix(root).is_ok_and(|below| ignore.matches(below, kind.is_dir())) {
                continue;
            }
            if kind.is_dir() {
                walk(root, &path, ignore, found);
            } else if kind.is_file() || kind.is_symlink() {
                found.push(path);
            }
        }
    }
    let mut found = vec![];
    match root.symlink_metadata() {
        Ok(meta) if meta.is_dir() => walk(root, root, ignore, &mut found),
        Ok(_) => found.push(root.to_owned()),
        Err(_) => {}
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_area_comes_from_the_path() {
        for (path, folder, expected) in [
            (".config/hypr/bindings.lua", false, "hypr"),
            (".config/hypr", true, "hypr"),
            (".config/starship.toml", false, "starship"),
            (".config/environment.d", true, "environment.d"),
            (".config/Code/User/settings.json", false, "Code"),
            (".local/share/applications", true, "applications"),
            (".local/bin", true, "bin"),
            (".local/state/app/x.json", false, "app"),
            (".bashrc", false, "bashrc"),
            (".tool/settings.json", false, "tool"),
            ("notes.txt", false, "notes"),
            ("/etc/samba/smb.conf", false, "samba"),
            ("/etc/hosts", false, "hosts"),
            ("/usr/local/bin/prune", false, "prune"),
            ("/opt/app/x", false, "opt"),
        ] {
            let item = Tracked {
                scope: Scope::Home,
                host_only: false,
                path: path.into(),
                here: "/none".into(),
                repo: "/none".into(),
            };
            assert_eq!(area(&item, folder), expected, "{path}");
        }
    }

    #[test]
    fn the_purpose_is_the_comment() {
        let text = r#"{
  "save": { "secretAllow": [".a"] }, // not this one
  "files": {
    "track": [
      // Terminals
      // and shell
      ".a",
      ".b", // The b tool
      ".c",

      ".d", ".e", // Pair
      ".f"
    ]
  },
  // System things
  "system": { "track": ["/etc/x"] },
  "hosts": { "pc": { "files": [
    ".a" // Screens
  ] } }
}"#;
        let of = |path, host| comment(text, path, host);
        assert_eq!(of(".a", false), "Terminals and shell");
        assert_eq!(of(".b", false), "The b tool");
        assert_eq!(of(".c", false), "Terminals and shell");
        assert_eq!(of(".d", false), "");
        assert_eq!(of(".e", false), "Pair");
        assert_eq!(of("/etc/x", false), "");
        assert_eq!(of(".a", true), "Screens");
        assert_eq!(of(".missing", false), "");
    }
}
