//! Flatpak runtimes that no installed app needs.

use std::collections::BTreeSet;

use lm_core::{Result, config::ComesBack::Rebuild};

use super::{Finder, printed_size};
use crate::{
    decide::Age,
    item::{Found, Line, Sizing},
};

const PLACES: [&str; 2] = ["--user", "--system"];

/// What the metadata of an app or runtime says it needs, or belongs to.
#[derive(Default)]
struct Needs {
    refs: Vec<String>,
    /// Name and versions of each extension it can load.
    extensions: Vec<(String, Vec<String>)>,
    extends: Option<String>,
}

struct Runtime {
    place: &'static str,
    name: String,
    size: Option<u64>,
    needs: Needs,
}

pub fn find(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("flatpak") {
        return Ok(vec![]);
    }
    let flatpak = |args: &[&str]| f.ctx.cmd("flatpak").args(args).env("LC_ALL", "C").lines();
    let needs = |place: &str, name: &str| {
        flatpak(&["info", place, "--show-metadata", name]).map(|lines| parse(name, &lines))
    };
    // Apps of both places can use a runtime of either one.
    let (mut apps, mut runtimes, mut pins) = (vec![], vec![], vec![]);
    for place in PLACES {
        for name in flatpak(&["list", "--app", "--columns=ref", place])? {
            apps.push(needs(place, name.trim())?);
        }
        for line in flatpak(&["list", "--runtime", "--columns=ref,size", place])? {
            let Some((name, size)) = line.split_once('\t') else { continue };
            runtimes.push(Runtime {
                place,
                name: name.to_owned(),
                size: printed_size(size, 1000.0),
                needs: needs(place, name)?,
            });
        }
        pins.extend(flatpak(&["pin", place])?);
    }
    let needed = needed(&apps, &runtimes, &pins);
    let unused = runtimes.into_iter().filter(|runtime| !needed.contains(&runtime.name));
    Ok(unused.map(|runtime| item(f, runtime)).collect())
}

/// Removes this one runtime. Flatpak refuses if an app needs it after all.
fn item(f: Finder<'_>, Runtime { place, name, size, .. }: Runtime) -> Found {
    let words = ["flatpak", "uninstall", place, "--runtime", "--assumeyes", "--noninteractive", &name];
    let line = if place == "--system" { Line::root(&words) } else { Line::new(&words) };
    let mut item = Found::new("flatpak", "Unused Flatpak runtimes", Rebuild, f.setting)
        .label(name.clone())
        .age(Age::Unused("No installed app needs it, it downloads again when needed".into()))
        .sizing(size.map_or(Sizing::Unknown, Sizing::Known))
        .run([line]);
    item.from_tool = true;
    item
}

/// Starts at the apps and pinned runtimes and follows what each one needs.
fn needed(apps: &[Needs], runtimes: &[Runtime], pins: &[String]) -> BTreeSet<String> {
    let pinned = |name: &str| pins.iter().any(|pin| pin.contains(id_and_branch(name).0));
    let mut needed: BTreeSet<String> = BTreeSet::new();
    loop {
        let users = || {
            let runtimes = runtimes.iter().filter(|runtime| needed.contains(&runtime.name));
            apps.iter().chain(runtimes.map(|runtime| &runtime.needs))
        };
        let more: Vec<_> = runtimes
            .iter()
            .filter(|runtime| !needed.contains(&runtime.name))
            .filter(|Runtime { name, needs, .. }| {
                pinned(name)
                    || needs.extends.as_ref().is_some_and(|parent| needed.contains(parent))
                    || users().any(|user| user.refs.contains(name) || loads(user, name))
            })
            .map(|runtime| runtime.name.clone())
            .collect();
        if more.is_empty() {
            return needed;
        }
        needed.extend(more);
    }
}

fn loads(user: &Needs, name: &str) -> bool {
    let (id, branch) = id_and_branch(name);
    user.extensions.iter().any(|(point, versions)| {
        let below = id.strip_prefix(point.as_str());
        below.is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
            && versions.iter().any(|version| version == branch)
    })
}

/// `org.example.Platform/x86_64/2` is `org.example.Platform` in version `2`.
fn id_and_branch(name: &str) -> (&str, &str) {
    let mut parts = name.split('/');
    (parts.next().unwrap_or(""), parts.nth(1).unwrap_or(""))
}

fn parse(name: &str, lines: &[String]) -> Needs {
    let mut needs = Needs::default();
    let mut section = "";
    for line in lines.iter().map(|line| line.trim()) {
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            section = name;
            if let Some(point) = section.strip_prefix("Extension ") {
                let point = point.split('@').next().unwrap_or(point);
                needs.extensions.push((point.to_owned(), vec![]));
            }
        } else if let Some((key, value)) = line.split_once('=') {
            let (key, value) = (key.trim(), value.trim());
            match (section, key) {
                ("Application", "runtime" | "sdk") => needs.refs.push(value.to_owned()),
                ("ExtensionOf", "ref") => {
                    needs.extends = Some(value.trim_start_matches("runtime/").to_owned());
                }
                (_, "version" | "versions") if section.starts_with("Extension ") => {
                    let versions = value.split(';').filter(|version| !version.is_empty());
                    if let Some((_, all)) = needs.extensions.last_mut() {
                        all.extend(versions.map(str::to_owned));
                    }
                }
                _ => {}
            }
        }
    }
    for (_, versions) in &mut needs.extensions {
        if versions.is_empty() {
            versions.push(id_and_branch(name).1.to_owned());
        }
    }
    needs
}
