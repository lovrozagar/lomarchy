//! The lists in `state/` apart from packages, and mise tools.

use std::collections::BTreeSet;

use lm_core::{Ctx, Result, bail, state::List};

use crate::{plan::Plan, work::Work};

const FLATHUB: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

/// What a list still needs here.
#[derive(Default)]
pub struct Needed {
    pub missing: Vec<String>,
    /// Here at the last sync and gone now: the user's own change, so it stays.
    pub removed_here: Vec<String>,
}

/// The items of a list in the repo. None when `capture` turns it off.
pub fn wanted(work: &Work, list: List) -> Result<BTreeSet<String>> {
    if list.enabled(&work.config.capture) { list.read(&work.repo) } else { Ok(BTreeSet::new()) }
}

/// Splits what is missing by who took it away.
pub fn split(work: &Work, list: List, missing: impl IntoIterator<Item = String>) -> Needed {
    let last = work.record.lists.get(&list);
    let (removed_here, missing) =
        missing.into_iter().partition(|item| last.is_some_and(|last| last.contains(item)));
    Needed { missing, removed_here }
}

fn is_enabled(ctx: &Ctx, unit: &str) -> bool {
    let output = ctx.cmd("systemctl").args(["is-enabled", "--", unit]).capture();
    // Static and alias units cannot be enabled, so they need nothing.
    output.is_ok_and(|output| matches!(output.stdout.trim(), "enabled" | "static" | "alias"))
}

pub fn disabled(work: &Work, list: List) -> Result<Needed> {
    let units = wanted(work, list)?;
    Ok(split(work, list, units.into_iter().filter(|unit| !is_enabled(work.ctx, unit))))
}

pub fn enable(work: &mut Work, list: List, title: &str) -> Result<()> {
    let units = disabled(work, list)?.missing;
    if units.is_empty() {
        return Ok(());
    }
    let ctx = work.ctx;
    ctx.ui.title(title);
    let all = |units: &[String]| ctx.sudo("systemctl").args(["enable", "--now", "--"]).args(units);
    work.together("not turned on", &units, all, |unit| is_enabled(ctx, unit));
    Ok(())
}

fn user(ctx: &Ctx) -> Result<String> {
    match ctx.env("USER").filter(|user| !user.is_empty()) {
        Some(user) => Ok(user.to_owned()),
        None => ctx.cmd("id").arg("-un").text(),
    }
}

/// Groups to join, and those this machine does not have.
fn groups(work: &Work) -> Result<(Needed, Vec<String>)> {
    let wanted = wanted(work, List::Groups)?;
    if wanted.is_empty() {
        return Ok(Default::default());
    }
    let text = work.ctx.cmd("id").args(["-nG", "--"]).arg(user(work.ctx)?).text()?;
    let mine: BTreeSet<_> = text.split_whitespace().collect();
    let missing = wanted.into_iter().filter(|group| !mine.contains(group.as_str()));
    let mut needed = split(work, List::Groups, missing);
    let exists = |group: &String| work.ctx.cmd("getent").args(["group", group]).ok();
    let (missing, unknown) = needed.missing.into_iter().partition(exists);
    needed.missing = missing;
    Ok((needed, unknown))
}

fn join_groups(work: &mut Work) -> Result<()> {
    let (needed, unknown) = groups(work)?;
    for group in unknown {
        work.fail(format!("group {group} does not exist here"));
    }
    if needed.missing.is_empty() {
        return Ok(());
    }
    let names = needed.missing.join(",");
    work.ctx.ui.title("Adding you to groups, from the next login on");
    work.ctx.ui.info(&names);
    let user = user(work.ctx)?;
    work.ctx.sudo("usermod").args(["-aG", &names, "--", &user]).run()?;
    work.report.changed += needed.missing.len();
    Ok(())
}

/// Extension names differ only in case between the two sides at times.
fn extensions(work: &Work) -> Result<Needed> {
    let wanted = wanted(work, List::VscodeExtensions)?;
    if wanted.is_empty() || !work.ctx.have("code") {
        return Ok(Needed::default());
    }
    let here = work.ctx.cmd("code").arg("--list-extensions").lines()?;
    let here: BTreeSet<_> = here.iter().map(|name| name.trim().to_lowercase()).collect();
    let missing = wanted.into_iter().filter(|name| !here.contains(&name.to_lowercase()));
    Ok(split(work, List::VscodeExtensions, missing))
}

fn install_extensions(work: &mut Work) -> Result<()> {
    let names = extensions(work)?.missing;
    if !names.is_empty() {
        work.ctx.ui.title("Installing VS Code extensions");
    }
    for name in names {
        work.ctx.ui.info(&name);
        let result = work.ctx.cmd("code").args(["--install-extension", &name]).change().text();
        work.done(&format!("VS Code extension {name}"), result.map(drop));
    }
    Ok(())
}

fn flatpaks(work: &Work) -> Result<Needed> {
    let wanted = wanted(work, List::Flatpaks)?;
    if wanted.is_empty() || !work.ctx.have("flatpak") {
        return Ok(Needed::default());
    }
    let list = ["list", "--user", "--app", "--columns=application"];
    let here: BTreeSet<_> = work.ctx.cmd("flatpak").args(list).lines()?.into_iter().collect();
    Ok(split(work, List::Flatpaks, wanted.into_iter().filter(|name| !here.contains(name))))
}

fn install_flatpaks(work: &mut Work) -> Result<()> {
    let names = flatpaks(work)?.missing;
    if names.is_empty() {
        return Ok(());
    }
    let ctx = work.ctx;
    ctx.ui.title("Installing flatpaks");
    let add = ["remote-add", "--user", "--if-not-exists", "flathub", FLATHUB];
    ctx.cmd("flatpak").args(add).change().run()?;
    let all = |names: &[String]| {
        let install = ["install", "--user", "-y", "--noninteractive", "flathub"];
        ctx.cmd("flatpak").args(install).args(names).change()
    };
    work.together("flatpak not installed", &names, all, |_| false);
    Ok(())
}

/// Tools the mise config names that are not installed.
fn mise_tools(ctx: &Ctx) -> Result<Vec<String>> {
    if !ctx.have("mise") || !ctx.paths.home.join(".config/mise/config.toml").exists() {
        return Ok(vec![]);
    }
    // Only the table tells which tools are lazy. Those install at first use, and
    // `mise install` leaves them out.
    let lines = ctx.cmd("mise").args(["ls", "--missing", "--no-header"]).cwd(&ctx.paths.home).lines()?;
    let names: BTreeSet<_> = lines
        .iter()
        .filter(|line| !line.contains("(lazy)"))
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    Ok(names.into_iter().map(str::to_owned).collect())
}

fn install_mise(work: &mut Work) -> Result<()> {
    let tools = mise_tools(work.ctx)?;
    if tools.is_empty() {
        return Ok(());
    }
    work.ctx.ui.title("Installing mise tools");
    work.ctx.ui.info(tools.join(" "));
    let home = &work.ctx.paths.home;
    let code = work.ctx.cmd("mise").args(["install", "--yes"]).cwd(home).change().status()?;
    let left = mise_tools(work.ctx)?;
    work.report.changed += tools.len().saturating_sub(left.len());
    if code != 0 {
        bail!("not installed: {} (exit code {code})", left.join(" "));
    }
    Ok(())
}

/// `packages_coming` and `mise_config_coming` tell what this apply brings first,
/// so a group or tool that is unknown now may exist by the time it is used.
pub fn plan(work: &Work, plan: &mut Plan, packages_coming: bool, mise_config_coming: bool) {
    plan.step("services", |plan| {
        let services = disabled(work, List::Services)?;
        plan.note_kept("Services you disabled", &services.removed_here);
        plan.add_sudo("Turn on services", services.missing);
        Ok(())
    });
    plan.step("groups", |plan| {
        let (groups, unknown) = groups(work)?;
        plan.note_kept("Groups you left", &groups.removed_here);
        plan.add_sudo("Add you to groups", groups.missing);
        if packages_coming {
            plan.add_sudo("Add you to groups", unknown);
        } else {
            let missing = unknown.iter().map(|group| format!("group {group} does not exist here"));
            plan.problems.extend(missing);
        }
        Ok(())
    });
    plan.step("VS Code extensions", |plan| {
        let extensions = extensions(work)?;
        plan.note_kept("VS Code extensions you removed", &extensions.removed_here);
        plan.add("Install VS Code extensions", extensions.missing);
        Ok(())
    });
    plan.step("flatpaks", |plan| {
        let flatpaks = flatpaks(work)?;
        plan.note_kept("Flatpaks you removed", &flatpaks.removed_here);
        plan.add("Install flatpaks", flatpaks.missing);
        Ok(())
    });
    plan.step("mise tools", |plan| {
        let mut tools = mise_tools(work.ctx)?;
        if mise_config_coming && tools.is_empty() && work.ctx.have("mise") {
            tools.push("those its new config names".into());
        }
        plan.add("Install mise tools", tools);
        Ok(())
    });
}

pub fn run(work: &mut Work) {
    work.step("services", |work| enable(work, List::Services, "Turning on services"));
    work.step("groups", join_groups);
    work.step("VS Code extensions", install_extensions);
    work.step("flatpaks", install_flatpaks);
    work.step("mise tools", install_mise);
}
