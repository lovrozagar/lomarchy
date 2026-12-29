//! Omarchy defaults to take away, and packages to install.

use std::collections::BTreeSet;

use lm_core::{Ctx, Result, bail, config::RemovePackage, state::List};

use crate::{
    backup::{Area, Backup, Item},
    lists::{split, wanted},
    plan::Plan,
    work::Work,
};

const LAUNCHERS: &str = ".local/share/applications";

/// The launcher and icons of one name that exist here, relative to `~`.
fn launcher_files(ctx: &Ctx, name: &str) -> Vec<String> {
    let files = [
        format!("{LAUNCHERS}/{name}.desktop"),
        format!(".local/share/icons/hicolor/256x256/apps/{name}.png"),
        format!("{LAUNCHERS}/icons/{name}.png"),
    ];
    let exists = |path: &String| ctx.paths.home.join(path).symlink_metadata().is_ok();
    if exists(&files[0]) { files.into_iter().filter(exists).collect() } else { vec![] }
}

fn launchers(work: &Work) -> Vec<(String, Vec<String>)> {
    let names = work.config.packages.remove_launchers.iter().filter(|name| !name.contains('/'));
    names
        .map(|name| (name.clone(), launcher_files(work.ctx, name)))
        .filter(|(_, files)| !files.is_empty())
        .collect()
}

/// Launcher files that need a backup before they go.
pub fn doomed(work: &Work) -> Vec<Item> {
    launchers(work).iter().flat_map(|(_, files)| files).map(|path| Item::new(Area::Home, path)).collect()
}

#[derive(Default)]
struct Removals {
    /// Removed with their own command.
    commands: Vec<(String, String)>,
    plain: Vec<String>,
    /// Name, and the packages that need it.
    needed: Vec<(String, Vec<String>)>,
}

/// This host's own packages.
fn host_packages(work: &Work) -> Result<BTreeSet<String>> {
    let host = work.config.hosts.get(&work.ctx.host()?);
    Ok(host.map(|host| host.packages.iter().cloned().collect()).unwrap_or_default())
}

/// Packages to take away. One that this host asks for stays.
fn unwanted<'a>(work: &'a Work) -> Result<Vec<&'a RemovePackage>> {
    let own = host_packages(work)?;
    Ok(work.config.packages.remove.iter().filter(|package| !own.contains(&package.name)).collect())
}

fn installed(ctx: &Ctx) -> Result<BTreeSet<String>> {
    Ok(ctx.cmd("pacman").arg("-Qq").lines()?.into_iter().collect())
}

fn removals(work: &Work) -> Result<Removals> {
    let unwanted = unwanted(work)?;
    let mut found = Removals::default();
    if unwanted.is_empty() {
        return Ok(found);
    }
    let installed = installed(work.ctx)?;
    for package in unwanted.into_iter().filter(|package| installed.contains(&package.name)) {
        match &package.command {
            Some(command) => found.commands.push((package.name.clone(), command.clone())),
            None => found.plain.push(package.name.clone()),
        }
    }
    if found.plain.is_empty() {
        return Ok(found);
    }
    let mut needs = needed_by(work.ctx, &found.plain)?;
    // A package that stays also keeps what it needs itself.
    loop {
        let leaving: BTreeSet<_> =
            found.plain.iter().chain(found.commands.iter().map(|(name, _)| name)).cloned().collect();
        needs.iter_mut().for_each(|(_, by)| by.retain(|name| !leaving.contains(name)));
        needs.retain(|(_, by)| !by.is_empty());
        let stay = needs;
        if stay.is_empty() {
            return Ok(found);
        }
        found.plain.retain(|name| !stay.iter().any(|(kept, _)| kept == name));
        found.needed.extend(stay);
        needs = needed_by(work.ctx, &found.plain)?;
    }
}

/// The installed packages that depend on each of these.
fn needed_by(ctx: &Ctx, names: &[String]) -> Result<Vec<(String, Vec<String>)>> {
    if names.is_empty() {
        return Ok(vec![]);
    }
    let text = ctx.cmd("pacman").arg("-Qi").args(names).env("LC_ALL", "C").text()?;
    let mut found: Vec<(String, Vec<String>)> = vec![];
    let mut field = "";
    for line in text.lines() {
        let value = match line.split_once(" : ") {
            Some((name, value)) if !line.starts_with(' ') => {
                field = name.trim();
                value
            }
            _ => line,
        };
        match field {
            "Name" if !value.trim().is_empty() => found.push((value.trim().into(), vec![])),
            "Required By" if value.trim() != "None" => {
                if let Some((_, by)) = found.last_mut() {
                    by.extend(value.split_whitespace().map(str::to_owned));
                }
            }
            _ => {}
        }
    }
    Ok(found)
}

/// The names nothing installed provides.
fn missing(ctx: &Ctx, names: &BTreeSet<String>) -> Result<Vec<String>> {
    if names.is_empty() {
        return Ok(vec![]);
    }
    let output = ctx.cmd("pacman").arg("-T").args(names).capture()?;
    // 127 means that some are missing.
    if !matches!(output.code, 0 | 127) {
        bail!("pacman -T failed: {}", output.stderr.trim());
    }
    Ok(output.stdout.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect())
}

#[derive(Default)]
struct Installs {
    pacman: Vec<String>,
    aur: Vec<String>,
    removed_here: Vec<String>,
}

fn installs(work: &Work) -> Result<Installs> {
    let own = host_packages(work)?;
    let unwanted: BTreeSet<_> = unwanted(work)?.iter().map(|package| package.name.clone()).collect();
    let mut found = Installs::default();
    for (list, target) in [(List::Packages, &mut found.pacman), (List::Aur, &mut found.aur)] {
        let names = &(&wanted(work, list)? - &own) - &unwanted;
        let needed = split(work, list, missing(work.ctx, &names)?);
        target.extend(needed.missing);
        found.removed_here.extend(needed.removed_here);
    }
    for name in missing(work.ctx, &own)? {
        let in_repos = work.ctx.cmd("pacman").args(["-Si", &name]).ok();
        if in_repos { found.pacman.push(name) } else { found.aur.push(name) }
    }
    Ok(found)
}

/// Returns whether packages will be installed.
pub fn plan(work: &Work, plan: &mut Plan) -> bool {
    let launchers = launchers(work);
    plan.add("Remove launchers", launchers.into_iter().map(|(name, _)| name).collect());
    for name in work.config.packages.remove_launchers.iter().filter(|name| name.contains('/')) {
        plan.problems.push(bad_launcher(name));
    }
    plan.step("package removal", |plan| {
        let found = removals(work)?;
        let commands = found.commands.iter().map(|(name, command)| format!("{name} (runs: {command})"));
        plan.add_sudo("Remove packages", found.plain.iter().cloned().chain(commands).collect());
        for (name, by) in found.needed {
            plan.notes.push(format!("{name} stays, because {} needs it.", by.join(", ")));
        }
        Ok(())
    });
    let mut coming = false;
    plan.step("packages", |plan| {
        let found = installs(work)?;
        coming = !found.pacman.is_empty() || !found.aur.is_empty();
        plan.note_kept("Packages you removed", &found.removed_here);
        plan.add_sudo("Install packages", found.pacman);
        plan.add_sudo("Install packages from the AUR", found.aur);
        Ok(())
    });
    coming
}

fn bad_launcher(name: &str) -> String {
    format!("launcher `{name}` may not contain `/`")
}

pub fn run(work: &mut Work, backup: &Backup) {
    remove_launchers(work, backup);
    work.step("package removal", remove_packages);
    work.step("packages", install_packages);
}

fn remove_launchers(work: &mut Work, backup: &Backup) {
    for name in work.config.packages.remove_launchers.clone() {
        if name.contains('/') {
            work.fail(bad_launcher(&name));
        }
    }
    let launchers = launchers(work);
    if !launchers.is_empty() {
        work.ctx.ui.title("Removing launchers");
    }
    for (name, files) in launchers {
        let remove = || {
            // The launcher goes last, so an interrupted removal is finished later.
            for path in files.iter().rev().map(|path| work.ctx.paths.home.join(path)) {
                backup.covers(&path)?;
                std::fs::remove_file(path)?;
            }
            Ok(())
        };
        let result = remove();
        work.ctx.ui.info(&name);
        work.done(&format!("launcher {name}"), result);
    }
}

fn remove_packages(work: &mut Work) -> Result<()> {
    let found = removals(work)?;
    if found.commands.is_empty() && found.plain.is_empty() {
        return Ok(());
    }
    let ctx = work.ctx;
    ctx.ui.title("Removing packages");
    for (name, command) in found.commands {
        ctx.ui.info(&name);
        let result = ctx.shell(&command).cwd(&ctx.paths.home).change().run();
        work.done(&format!("package {name} not removed"), result);
    }
    let all = |names: &[String]| ctx.sudo("pacman").args(["-Rns", "--noconfirm"]).args(names);
    let gone = |name: &str| !ctx.cmd("pacman").args(["-Qq", name]).ok();
    work.together("package not removed", &found.plain, all, gone);
    Ok(())
}

fn install_packages(work: &mut Work) -> Result<()> {
    let found = installs(work)?;
    let ctx = work.ctx;
    let present =
        |name: &str| missing(ctx, &BTreeSet::from([name.to_owned()])).is_ok_and(|left| left.is_empty());
    let flags = ["-S", "--needed", "--noconfirm"];
    if !found.pacman.is_empty() {
        ctx.ui.title("Installing packages");
        let all = |names: &[String]| ctx.sudo("pacman").args(flags).args(names);
        work.together("package not installed", &found.pacman, all, present);
    }
    if !found.aur.is_empty() {
        let helper = work.config.packages.aur_helper.word();
        ctx.ui.title(format!("Installing packages from the AUR with {helper}"));
        // Compiling can outlast sudo's memory of the password; this keeps it fresh.
        let all = |names: &[String]| ctx.cmd(&helper).args(flags).arg("--sudoloop").args(names).change();
        work.together("AUR package not installed", &found.aur, all, present);
    }
    Ok(())
}
