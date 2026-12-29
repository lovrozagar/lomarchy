//! What is on this machine, for the lists in `state/`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
};

use lm_core::{Config, Context, Ctx, Result, bail, state::List, tracked};

type Set = BTreeSet<String>;

/// Every enabled list that could be read. One that could not is left out with a
/// warning, so it never looks empty.
pub fn all(ctx: &Ctx, config: &Config) -> BTreeMap<List, Set> {
    let capture = &config.capture;
    let mut found = BTreeMap::new();
    let mut add = |list: List, result: Result<Option<Set>>| match result {
        Ok(Some(items)) => drop(found.insert(list, items)),
        Ok(None) => {}
        Err(error) => {
            let name = list.file().trim_end_matches(".txt");
            ctx.ui.warn(format!("{name} could not be read, so the saved list stays: {error:#}"));
        }
    };

    if capture.packages || capture.aur || capture.services {
        match packages(ctx, config) {
            Ok((native, foreign)) => {
                if capture.services {
                    add(List::Services, services(ctx, native.union(&foreign)).map(Some));
                }
                if capture.packages {
                    add(List::Packages, Ok(Some(native)));
                }
                if capture.aur {
                    add(List::Aur, Ok(Some(foreign)));
                }
            }
            Err(error) => add(List::Packages, Err(error)),
        }
    }
    type Read = fn(&Ctx, &Config) -> Result<Option<Set>>;
    let others: [(List, Read); 6] = [
        (List::Units, units),
        (List::Groups, |ctx, _| groups(ctx).map(Some)),
        (List::Flatpaks, |ctx, _| flatpaks(ctx)),
        (List::VscodeExtensions, |ctx, _| extensions(ctx)),
        (List::Theme, |ctx, _| theme(ctx)),
        (List::Background, |ctx, _| background(ctx)),
    ];
    for (list, read) in others {
        if list.enabled(capture) {
            add(list, read(ctx, config));
        }
    }
    found
}

/// Packages that never belong in the shared lists.
pub fn unshared(config: &Config) -> Set {
    let hosts = config.hosts.values().flat_map(|host| &host.packages);
    config.packages.ignore.iter().chain(hosts).cloned().collect()
}

/// Packages you asked for, from the repos and from the AUR. What Omarchy brings
/// is not yours. Another version of it may not have brought it, so one that is
/// saved already counts here too. Otherwise it would look removed.
fn packages(ctx: &Ctx, config: &Config) -> Result<(Set, Set)> {
    let repo = ctx.repo()?;
    let saved = &List::Packages.read(&repo)? | &List::Aur.read(&repo)?;
    let without = &(&(&omarchy(ctx)? | &image(ctx)) - &saved) | &unshared(config);
    let native = explicit(ctx, "-Qqen")?;
    if native.is_empty() {
        bail!("pacman lists no installed packages");
    }
    Ok((&native - &without, &explicit(ctx, "-Qqem")? - &without))
}

fn explicit(ctx: &Ctx, query: &str) -> Result<Set> {
    let output = ctx.cmd("pacman").arg(query).env("LC_ALL", "C").capture()?;
    // Finding nothing exits with 1 too, but without a message.
    if !output.ok() && !(output.stdout.is_empty() && output.stderr.trim().is_empty()) {
        bail!("pacman {query} failed: {}", output.stderr.trim());
    }
    Ok(output.stdout.split_whitespace().map(str::to_owned).collect())
}

/// The packages every Omarchy install has.
fn omarchy(ctx: &Ctx) -> Result<Set> {
    let dir = ctx.paths.omarchy.join("install");
    let missing = || format!("Omarchy's own package lists are not in {}", dir.display());
    let mut found = None;
    for file in fs::read_dir(&dir).with_context(missing)? {
        let file = file?;
        let name = file.file_name().to_string_lossy().into_owned();
        if name.starts_with("omarchy-") && name.ends_with(".packages") {
            let text = fs::read_to_string(file.path()).with_context(missing)?;
            let names =
                text.lines().filter_map(|line| line.split('#').next()?.split_whitespace().next());
            found.get_or_insert_with(Set::new).extend(names.map(str::to_owned));
        }
    }
    found.with_context(missing)
}

/// The packages Omarchy's installer put on the empty disk, which is the first
/// thing pacman logs. Its package lists leave out the kernel, the boot loader
/// and the like. Without the log nothing is left out.
fn image(ctx: &Ctx) -> Set {
    let log = fs::read(ctx.paths.system("/var/log/pacman.log")).unwrap_or_default();
    let log = String::from_utf8_lossy(&log);
    let mut lines = log.lines();
    // An installer works on a disk mounted elsewhere. A log that starts another
    // way was cleared, and its first packages are yours.
    let installer =
        lines.next().is_some_and(|line| line.contains("[PACMAN] Running") && line.contains(" -r "));
    if !installer {
        return Set::new();
    }
    lines
        .take_while(|line| !line.contains("[ALPM] transaction completed"))
        .filter_map(|line| line.split_once("[ALPM] installed ")?.1.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

/// Enabled services that come with your packages.
fn services<'a>(ctx: &Ctx, packages: impl Iterator<Item = &'a String>) -> Result<Set> {
    let packages: Vec<_> = packages.collect();
    if packages.is_empty() {
        return Ok(Set::new());
    }
    let files = ctx.cmd("pacman").arg("-Qlq").args(packages).lines()?;
    let shipped = files
        .iter()
        .filter_map(|file| unit(file, "/usr/lib/systemd/system/", &["service", "socket", "timer"]));
    only_enabled(ctx, shipped)
}

/// The file name of a unit directly inside `dir`, templates left out.
fn unit<'a>(path: &'a str, dir: &str, kinds: &[&str]) -> Option<&'a str> {
    let name = path.strip_prefix(dir)?;
    let (base, kind) = name.rsplit_once('.')?;
    (!base.is_empty() && !name.contains(['/', '@']) && kinds.contains(&kind)).then_some(name)
}

fn only_enabled<'a>(ctx: &Ctx, units: impl Iterator<Item = &'a str>) -> Result<Set> {
    let mut found = Set::new();
    for name in units.collect::<BTreeSet<_>>() {
        if is_enabled(ctx, name)? {
            found.insert(name.to_owned());
        }
    }
    Ok(found)
}

pub fn is_enabled(ctx: &Ctx, unit: &str) -> Result<bool> {
    // Anything but "enabled" exits with an error code, so only the word counts.
    let output = ctx.cmd("systemctl").args(["is-enabled", unit]).capture()?;
    let word = output.stdout.trim();
    if word.is_empty() && !output.stderr.trim().is_empty() {
        bail!("systemctl is-enabled {unit} failed: {}", output.stderr.trim());
    }
    Ok(word == "enabled")
}

/// Names of the units among the tracked system files.
pub fn tracked_units(ctx: &Ctx, config: &Config) -> Result<Set> {
    let kinds = ["service", "socket", "timer", "path"];
    let tracked = tracked::list(ctx, config)?;
    let names = tracked.iter().filter_map(|item| unit(&item.path, "/etc/systemd/system/", &kinds));
    Ok(names.map(str::to_owned).collect())
}

fn units(ctx: &Ctx, config: &Config) -> Result<Option<Set>> {
    let units = tracked_units(ctx, config)?;
    let installed = |name: &&String| {
        ctx.paths.system(&format!("/etc/systemd/system/{name}")).symlink_metadata().is_ok()
    };
    only_enabled(ctx, units.iter().filter(installed).map(String::as_str)).map(Some)
}

/// Your groups besides your own and `wheel`, which every Omarchy user has. Asking
/// by name includes groups that only take effect at the next login.
fn groups(ctx: &Ctx) -> Result<Set> {
    let user = match ctx.env("USER") {
        Some(user) if !user.is_empty() => user.to_owned(),
        _ => ctx.cmd("id").arg("-un").text()?,
    };
    let own = ctx.cmd("id").args(["-gn", &user]).text()?;
    let all = ctx.cmd("id").args(["-nG", &user]).text()?;
    let others = all.split_whitespace().filter(|group| *group != own && *group != "wheel");
    Ok(others.map(str::to_owned).collect())
}

fn flatpaks(ctx: &Ctx) -> Result<Option<Set>> {
    if !ctx.have("flatpak") {
        return Ok(None);
    }
    let apps = ctx.cmd("flatpak").args(["list", "--user", "--app", "--columns=application"]).lines()?;
    Ok(Some(apps.iter().map(|app| app.trim().to_owned()).collect()))
}

fn extensions(ctx: &Ctx) -> Result<Option<Set>> {
    if !ctx.have("code") {
        return Ok(None);
    }
    let names = ctx.cmd("code").arg("--list-extensions").lines()?;
    Ok(Some(names.into_iter().filter(|name| !name.starts_with("local.")).collect()))
}

fn theme(ctx: &Ctx) -> Result<Option<Set>> {
    let path = ctx.paths.home.join(".local/state/omarchy/current/theme.name");
    match fs::read_to_string(&path) {
        Ok(name) => Ok((!name.trim().is_empty()).then(|| Set::from([name.trim().to_owned()]))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn background(ctx: &Ctx) -> Result<Option<Set>> {
    let current = ctx.paths.home.join(".local/state/omarchy/current");
    let Ok(target) = fs::read_link(current.join("background")) else { return Ok(None) };
    Ok(Some(Set::from([ctx.paths.tilde(&current.join(target))])))
}
