//! Root-owned files, the reloads they need, and your own units.

use std::{fs, os::unix::fs::MetadataExt, path::Path};

use lm_core::{
    Ctx, Result, Side, fsx,
    state::List,
    tracked::{Entry, Scope},
};

use crate::{files, lists, patches, plan::Plan, work::Work};

/// Installs a file as root, keeping the owner and mode of the one it replaces.
pub fn install(ctx: &Ctx, from: &Path, to: &Path) -> Result<()> {
    let old = fs::symlink_metadata(to).ok().filter(fs::Metadata::is_file);
    let mode =
        files::private_mode(from, to).unwrap_or(if fsx::is_executable(from) { 0o755 } else { 0o644 });
    install_as(ctx, from, to, mode, old.map(|meta| (meta.uid(), meta.gid())))
}

pub fn install_as(
    ctx: &Ctx,
    from: &Path,
    to: &Path,
    mode: u32,
    owner: Option<(u32, u32)>,
) -> Result<()> {
    if from.is_symlink() {
        if let Some(parent) = to.parent().filter(|parent| !parent.exists()) {
            ctx.sudo("mkdir").arg("-p").arg("--").arg(parent).run()?;
        }
        return ctx.sudo("ln").args(["-sfT", "--"]).arg(fs::read_link(from)?).arg(to).run();
    }
    let mut command = ctx.sudo("install").args(["-D", "-T", "-m", &format!("{mode:o}")]);
    if let Some((uid, gid)) = owner.filter(|owner| *owner != (0, 0)) {
        command = command.args(["-o", &uid.to_string(), "-g", &gid.to_string()]);
    }
    command.arg("--").arg(from).arg(to).run()
}

pub fn delete(ctx: &Ctx, path: &Path) -> Result<()> {
    ctx.sudo("rm").args(["-f", "--"]).arg(path).run()
}

/// What must hear about a change below a folder in `/etc`.
#[derive(Clone, Copy)]
enum Reload {
    Systemd,
    Udev,
    Sysctl,
    Modules,
}

impl Reload {
    const ALL: [Self; 4] = [Self::Systemd, Self::Udev, Self::Sysctl, Self::Modules];

    fn folder(self) -> &'static str {
        match self {
            Self::Systemd => "/etc/systemd/system/",
            Self::Udev => "/etc/udev/rules.d/",
            Self::Sysctl => "/etc/sysctl.d/",
            Self::Modules => "/etc/modules-load.d/",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Systemd => "systemd units",
            Self::Udev => "device rules (udev)",
            Self::Sysctl => "kernel settings (sysctl)",
            Self::Modules => "kernel modules",
        }
    }

    fn needed(paths: &[String]) -> impl Iterator<Item = Self> {
        Self::ALL.into_iter().filter(|reload| paths.iter().any(|path| path.starts_with(reload.folder())))
    }

    fn run(self, ctx: &Ctx, paths: &[String]) -> Result<()> {
        match self {
            Self::Systemd => ctx.sudo("systemctl").arg("daemon-reload").run(),
            Self::Udev => {
                ctx.sudo("udevadm").args(["control", "--reload"]).run()?;
                ctx.sudo("udevadm").arg("trigger").run()
            }
            Self::Sysctl => ctx.sudo("sysctl").args(["--quiet", "--system"]).run(),
            Self::Modules => load_modules(ctx, paths),
        }
    }
}

fn load_modules(ctx: &Ctx, paths: &[String]) -> Result<()> {
    let mut modules = vec![];
    for path in paths.iter().filter(|path| path.starts_with(Reload::Modules.folder())) {
        // A deleted file has nothing to load.
        let text = fs::read_to_string(ctx.paths.system(path)).unwrap_or_default();
        let names =
            text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with(['#', ';']));
        modules.extend(names.map(str::to_owned));
    }
    if modules.is_empty() {
        return Ok(());
    }
    ctx.sudo("modprobe").arg("-a").args(modules).run()
}

/// Reloads what these files affect. Returns what failed.
pub fn reload(ctx: &Ctx, paths: &[String]) -> Vec<String> {
    let run = |reload: Reload| Some((reload, reload.run(ctx, paths).err()?));
    let failed = Reload::needed(paths).filter_map(run);
    failed.map(|(reload, error)| format!("reload of {}: {error:#}", reload.title())).collect()
}

/// System files that match the repo but were never settled: an earlier apply was
/// interrupted, or this is the first one. Nobody knows whether they were
/// reloaded, so they count as just installed.
pub fn unsettled(work: &Work, entries: &[Entry]) -> Vec<String> {
    let new = |entry: &&Entry| {
        entry.scope == Scope::System
            && entry.side == Side::Same
            && entry.here_print.is_some()
            && work.record.files.get(&entry.key) != entry.here_print.as_ref()
    };
    entries.iter().filter(new).map(|entry| entry.path.clone()).collect()
}

/// `installed` are the paths that are new or changed.
pub fn plan(work: &Work, plan: &mut Plan, installed: &[String]) -> Result<()> {
    plan.add_sudo("Reload", Reload::needed(installed).map(|reload| reload.title().into()).collect());
    let units = lists::disabled(work, List::Units)?;
    plan.note_kept("Units you disabled", &units.removed_here);
    plan.add_sudo("Turn on your units", units.missing);
    patches::plan(work, plan, installed);
    Ok(())
}

pub fn run(work: &mut Work, installed: &[String]) {
    if Reload::needed(installed).next().is_some() {
        work.ctx.ui.title("Reloading what the system files affect");
        let failed = reload(work.ctx, installed);
        if !failed.is_empty() {
            work.held.extend(installed.iter().cloned());
        }
        failed.into_iter().for_each(|failure| work.fail(failure));
    }
    work.step("units", |work| lists::enable(work, List::Units, "Turning on your units"));
    patches::run(work, installed);
}
