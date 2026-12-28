//! The first `lomarchy.jsonc`, with comments that explain it.

use std::collections::BTreeSet;

use lm_core::{Config, Ctx, Result, config_file::NAME, state::List};
use serde_json::{Map, Value, json};

use crate::scan::{IGNORE, Item, What, without};

const SCHEMA: &str = "https://raw.githubusercontent.com/lovrozagar/lomarchy/main/schema/v1.json";

/// Builds the config from what was ticked and checks it.
pub fn write(ctx: &Ctx, items: &[Item], host: &str) -> Result<String> {
    let mut leave_out = vec![];
    for item in items {
        match &item.what {
            What::Credential(path) => leave_out.push(path.as_str()),
            What::Host(path) if !item.ticked => leave_out.push(path),
            _ => {}
        }
    }

    let mut track = BTreeSet::new();
    let (mut host_files, mut clones) = (vec![], vec![]);
    let (mut ignored, mut removed, mut launchers) = (vec![], vec![], vec![]);
    let mut capture = Map::new();
    for item in items {
        match (&item.what, item.ticked) {
            (What::Files(paths), true) => {
                for path in paths {
                    track.extend(without(ctx, path, &leave_out)?);
                }
            }
            (What::Host(path), true) => host_files.push(json!(path)),
            (What::Clone { path, url }, true) => clones.push(json!({ "path": path, "url": url })),
            (What::RemovedPackage(name), true) => removed.push(json!({ "name": name })),
            (What::RemovedLauncher(name), true) => launchers.push(json!(name)),
            (What::Package(name), false) => ignored.push(json!(name)),
            (What::List(list), false) => {
                capture.insert(capture_key(*list).into(), json!(false));
            }
            _ => {}
        }
    }
    let mut packages = Map::new();
    for (key, list) in [("ignore", ignored), ("remove", removed), ("removeLaunchers", launchers)] {
        if !list.is_empty() {
            packages.insert(key.into(), list.into());
        }
    }

    let mut parts = vec![
        format!("  // Lets your editor check this file.\n  \"$schema\": {}", json!(SCHEMA)),
        "  \"version\": 1".to_owned(),
        section(
            "Copied as they are, relative to your home folder. `lm track <path>` adds more.",
            "files",
            &json!({ "track": track, "ignore": IGNORE }),
        ),
    ];
    if !host_files.is_empty() {
        let hosts = json!({ host: { "files": host_files } });
        parts.push(section("Only for the computer with this name.", "hosts", &hosts));
    }
    if !packages.is_empty() {
        let comment = "ignore: installed here but not recorded. remove, removeLaunchers: Omarchy defaults to take away.";
        parts.push(section(comment, "packages", &packages.into()));
    }
    if !clones.is_empty() {
        parts.push(section("Cloned from their own address on every machine.", "clones", &clones.into()));
    }
    if !capture.is_empty() {
        parts.push(section("Lists that are not recorded.", "capture", &capture.into()));
    }
    let text = format!("{{\n{}\n}}\n", parts.join(",\n\n"));
    Config::parse(&text, NAME)?;
    Ok(text)
}

fn section(comment: &str, key: &str, value: &Value) -> String {
    let text = format!("{value:#}").replace('\n', "\n  ");
    format!("  // {comment}\n  \"{key}\": {text}")
}

fn capture_key(list: List) -> &'static str {
    match list {
        List::Packages => "packages",
        List::Aur => "aur",
        List::Services => "services",
        List::Units => "units",
        List::Groups => "groups",
        List::Flatpaks => "flatpaks",
        List::VscodeExtensions => "vscodeExtensions",
        List::Theme => "theme",
        List::Background => "background",
    }
}
