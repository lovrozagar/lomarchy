//! Tool versions installed by mise, and what it downloaded for them.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lm_core::{
    Context, Result,
    config::ComesBack::{Itself, Rebuild},
};
use serde_json::Value;

use super::Finder;
use crate::{
    checkout::Checkouts,
    decide::Check,
    glob,
    item::{Found, Line},
};

/// Files that name one version of one tool.
const SINGLE: &[(&str, &str)] = &[
    (".nvmrc", "node"),
    (".node-version", "node"),
    (".python-version", "python"),
    (".ruby-version", "ruby"),
    (".go-version", "go"),
    (".java-version", "java"),
    (".terraform-version", "terraform"),
    ("rust-toolchain", "rust"),
];
const MISE: &[&str] =
    &["mise.toml", ".mise.toml", "mise.local.toml", ".mise.local.toml", ".config/mise.toml"];

/// A version some file asks for.
struct Wanted {
    tool: String,
    version: String,
    by: PathBuf,
}

pub fn versions(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("mise") {
        return Ok(vec![]);
    }
    let list = |which: &str| -> Result<Value> {
        let text = f.ctx.cmd("mise").args(["ls", which, "--json"]).cwd(&f.ctx.paths.home).text()?;
        if text.is_empty() {
            Ok(Value::Null)
        } else {
            serde_json::from_str(&text).context("unexpected list")
        }
    };
    let (installed, unused) = (list("--installed")?, list("--prunable")?);
    let wanted = wanted(f);
    let mut found = vec![];
    for (tool, versions) in installed.as_object().into_iter().flatten() {
        let versions = versions.as_array().cloned().unwrap_or_default();
        for (index, entry) in versions.iter().enumerate() {
            let version = entry["version"].as_str().unwrap_or_default();
            let Some(path) = entry["install_path"].as_str().filter(|_| !version.is_empty()) else {
                continue;
            };
            let name = format!("{tool}@{version}");
            let mut item = Found::new("mise-versions", "Unused tool versions", Rebuild, f.setting)
                .label(&name)
                .path(path)
                .run([Line::new(&["mise", "uninstall", &name])]);
            item.from_tool = true;
            let prunable =
                unused[tool].as_array().into_iter().flatten().any(|old| old["version"] == version);
            item.in_use = match &wanted {
                _ if !prunable => match entry["source"]["path"].as_str() {
                    Some(by) => named(f, Path::new(by)),
                    None => Check::Yes("mise says a config or a program still uses it".into()),
                },
                Err(error) => Check::Unclear(error.clone()),
                Ok(wanted) => {
                    let newest = index + 1 == versions.len();
                    let asks = wanted
                        .iter()
                        .find(|want| want.tool == *tool && fits(&want.version, version, newest));
                    asks.map_or(Check::No, |want| named(f, &want.by))
                }
            };
            found.push(item);
        }
    }
    Ok(found)
}

fn named(f: Finder<'_>, by: &Path) -> Check {
    Check::Yes(format!("{} names this version", f.ctx.paths.tilde(by)))
}

/// `20` fits `20.11.1`, and `latest` is the newest one. Which version another
/// word such as `lts` means is not known here, so it fits all of them.
fn fits(wanted: &str, version: &str, newest: bool) -> bool {
    let wanted = wanted.trim().trim_start_matches('v').trim_start_matches("prefix:");
    let word = !wanted.contains(|c: char| c.is_ascii_digit());
    let rest = version.strip_prefix(wanted);
    (word && (newest || wanted != "latest"))
        || rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(['.', '-', '+']))
}

/// Every version named in `~` and in the projects. mise itself only knows the
/// files it has read, so a project it never saw counts here.
fn wanted(f: Finder<'_>) -> Result<Vec<Wanted>, String> {
    let mut found = vec![];
    let home = std::iter::once(&f.ctx.paths.home);
    for dir in home.chain(&f.settings.projects) {
        for (file, tool) in SINGLE {
            let by = dir.join(file);
            let Some(text) = read(f, &by)? else { continue };
            let version =
                text.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('#'));
            if let Some(version) = version {
                found.push(Wanted { tool: tool.to_string(), version: version.into(), by });
            }
        }
        let by = dir.join(".tool-versions");
        for line in read(f, &by)?.unwrap_or_default().lines() {
            let mut words = line.split('#').next().unwrap_or("").split_whitespace();
            let Some(tool) = words.next() else { continue };
            found.extend(words.map(|word| Wanted {
                tool: tool.into(),
                version: word.into(),
                by: by.clone(),
            }));
        }
        for file in MISE.iter().copied().chain([".config/mise/config.toml", "rust-toolchain.toml"]) {
            let by = dir.join(file);
            let Some(text) = read(f, &by)? else { continue };
            let table: toml::Table =
                text.parse().map_err(|_| format!("{} cannot be read", f.ctx.paths.tilde(&by)))?;
            if let Some(channel) = table.get("toolchain").and_then(|t| t.get("channel")?.as_str()) {
                found.push(Wanted { tool: "rust".into(), version: channel.into(), by: by.clone() });
            }
            for (tool, value) in
                table.get("tools").and_then(|tools| tools.as_table()).into_iter().flatten()
            {
                let one = std::slice::from_ref(value);
                for value in value.as_array().map_or(one, Vec::as_slice) {
                    let version = value.as_str().or_else(|| value.get("version")?.as_str());
                    let version = version.unwrap_or("latest").to_owned();
                    found.push(Wanted { tool: tool.clone(), version, by: by.clone() });
                }
            }
        }
    }
    Ok(found)
}

fn read(f: Finder<'_>, path: &Path) -> Result<Option<String>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(path);
    text.map(Some).map_err(|_| format!("{} cannot be read", f.ctx.paths.tilde(path)))
}

pub fn stale_downloads(f: Finder<'_>) -> Result<Vec<Found>> {
    let tools = glob::children(&f.home(".cache/mise"));
    let item = || {
        Found::new("mise-stale-downloads", "Tool downloads", Itself, f.setting)
            .checkouts(Checkouts::Ignore)
    };
    Ok(tools.iter().flat_map(|dir| f.each(dir, item)).collect())
}

pub fn all_downloads(f: Finder<'_>) -> Result<Vec<Found>> {
    let dir = f.home(".cache/mise");
    if !f.ctx.have("mise") || !dir.is_dir() {
        return Ok(vec![]);
    }
    let item = Found::new("mise-all-downloads", "All tool downloads", Itself, f.setting).path(dir);
    Ok(vec![item.run([Line::new(&["mise", "cache", "clear"])])])
}

#[cfg(test)]
mod tests {
    use super::fits;

    #[test]
    fn a_short_version_covers_the_longer_ones() {
        assert!(fits("20", "20.11.1", false) && fits("v20.11.1", "20.11.1", false));
        assert!(fits("temurin-21", "temurin-21.0.13", false));
        assert!(!fits("20", "200.1", false) && !fits("20.1", "20.11.1", false));
        assert!(
            fits("latest", "3.1", true) && fits("lts/*", "3.0", false) && !fits("latest", "3.0", false)
        );
    }
}
