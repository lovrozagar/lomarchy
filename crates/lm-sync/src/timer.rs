//! The systemd user timer behind `save.schedule`.

use std::{fs, os::unix::fs::symlink, path::Path};

use lm_core::{Config, Context, Ctx, Result, config::Schedule, fsx};

/// Set in the environment of a scheduled save.
pub const SCHEDULED: &str = "LM_SCHEDULED";

const TIMER: &str = "lm-save.timer";
const SERVICE: &str = "lm-save.service";
const LINK: &str = "timers.target.wants/lm-save.timer";

const SERVICE_TEXT: &str = "\
# Written by lm from save.schedule in lomarchy.jsonc.
[Unit]
Description=Save this setup to its config repo

[Service]
Type=oneshot
Environment=LM_SCHEDULED=1
ExecStart=%h/.local/bin/lm save --quiet
TimeoutStartSec=15min
";

fn timer_text(schedule: Schedule) -> String {
    format!(
        "# Written by lm from save.schedule in lomarchy.jsonc.
[Unit]
Description=Save this setup {schedule}

[Timer]
OnCalendar={schedule}
Persistent=true

[Install]
WantedBy=timers.target
"
    )
}

pub fn sync(ctx: &Ctx, config: &Config) -> Result<()> {
    let dir = ctx.paths.home.join(".config/systemd/user");
    let schedule = config.save.schedule;
    if schedule == Schedule::Off {
        return remove(ctx, &dir);
    }
    let timer = timer_text(schedule);
    let is = |name: &str, text: &str| fs::read_to_string(dir.join(name)).is_ok_and(|now| now == text);
    // `systemctl enable` makes this link. Making it here works without a session.
    let link = dir.join(LINK);
    let linked = fs::canonicalize(&link).ok().zip(fs::canonicalize(dir.join(TIMER)).ok());
    if is(TIMER, &timer) && is(SERVICE, SERVICE_TEXT) && linked.is_some_and(|(a, b)| a == b) {
        return Ok(());
    }
    ctx.ui.info(format!("{} an automatic save, {schedule}", verb(ctx, "set up", "setting up")));
    if ctx.opts.dry_run {
        return Ok(());
    }
    fsx::write_atomic(&dir.join(SERVICE), SERVICE_TEXT.as_bytes(), None)?;
    fsx::write_atomic(&dir.join(TIMER), timer.as_bytes(), None)?;
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent)?;
    }
    delete(&link)?;
    symlink(format!("../{TIMER}"), &link).context("cannot enable the save timer")?;
    if !systemctl(ctx, &["daemon-reload"]) || !systemctl(ctx, &["restart", TIMER]) {
        ctx.ui.warn("the automatic save starts at your next login");
    }
    Ok(())
}

fn remove(ctx: &Ctx, dir: &Path) -> Result<()> {
    let paths = [LINK, TIMER, SERVICE].map(|name| dir.join(name));
    if paths.iter().all(|path| path.symlink_metadata().is_err()) {
        return Ok(());
    }
    ctx.ui.info(format!("{} the automatic save", verb(ctx, "remove", "removing")));
    if ctx.opts.dry_run {
        return Ok(());
    }
    systemctl(ctx, &["stop", TIMER]);
    for path in &paths {
        delete(path)?;
    }
    systemctl(ctx, &["daemon-reload"]);
    Ok(())
}

fn verb(ctx: &Ctx, plain: &str, active: &str) -> String {
    if ctx.opts.dry_run { format!("would {plain}") } else { active.to_owned() }
}

fn delete(path: &Path) -> Result<()> {
    if path.symlink_metadata().is_ok() {
        fs::remove_file(path).with_context(|| format!("cannot delete {}", path.display()))?;
    }
    Ok(())
}

fn systemctl(ctx: &Ctx, args: &[&str]) -> bool {
    ctx.cmd("systemctl").arg("--user").args(args).change().ok()
}
