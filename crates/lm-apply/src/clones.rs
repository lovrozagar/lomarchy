//! Git repos cloned into `~`, each with a setup command that runs once.

use std::fs;

use lm_core::{Context, Ctx, Result, bail, config::Clone_};

use crate::{plan::Plan, work::Work};

/// In a clone whose setup has not finished, so the next apply runs it again.
const PENDING: &str = "lm-setup-pending";

enum Need {
    Clone,
    Setup,
    Nothing,
    Blocked,
}

fn need(ctx: &Ctx, clone: &Clone_) -> Need {
    let dir = ctx.paths.home.join(&clone.path);
    let empty = || fs::read_dir(&dir).is_ok_and(|mut children| children.next().is_none());
    if dir.join(".git").exists() {
        let pending = clone.setup.is_some() && dir.join(".git").join(PENDING).exists();
        return if pending { Need::Setup } else { Need::Nothing };
    }
    if dir.symlink_metadata().is_err() || empty() { Need::Clone } else { Need::Blocked }
}

fn blocked(clone: &Clone_) -> String {
    format!("clone ~/{}: something else is there; move it and apply again", clone.path)
}

pub fn plan(work: &Work, plan: &mut Plan) {
    for clone in &work.config.clones {
        let setup =
            clone.setup.as_ref().map(|setup| format!("setup of ~/{} (runs: {setup})", clone.path));
        match need(work.ctx, clone) {
            Need::Clone => {
                let item = format!("~/{} from {}", clone.path, clone.url);
                plan.add("Clone repos", std::iter::once(item).chain(setup).collect());
            }
            Need::Setup => plan.add("Clone repos", setup.into_iter().collect()),
            Need::Nothing => {}
            Need::Blocked => plan.problems.push(blocked(clone)),
        }
    }
}

pub fn run(work: &mut Work) {
    for clone in work.config.clones.clone() {
        let ready = match need(work.ctx, &clone) {
            Need::Clone => {
                work.ctx.ui.title(format!("Cloning {} to ~/{}", clone.url, clone.path));
                let result = fetch(work.ctx, &clone);
                work.done(&format!("clone ~/{}", clone.path), result)
            }
            Need::Setup => true,
            Need::Nothing => false,
            Need::Blocked => {
                work.fail(blocked(&clone));
                false
            }
        };
        if let Some(setup) = clone.setup.as_ref().filter(|_| ready) {
            let result = set_up(work.ctx, &clone, setup);
            work.done(&format!("setup of ~/{}", clone.path), result);
        }
    }
}

/// Clones next to the destination and renames it, so an interrupted clone never
/// looks like a finished one.
fn fetch(ctx: &Ctx, clone: &Clone_) -> Result<()> {
    let dir = ctx.paths.home.join(&clone.path);
    let parent = dir.parent().context("no parent folder")?;
    let name = dir.file_name().context("no folder name")?.to_string_lossy();
    let part = parent.join(format!(".{name}.lm-clone"));
    fs::create_dir_all(parent)?;
    if part.exists() {
        fs::remove_dir_all(&part)?;
    }
    ctx.cmd("git").args(["clone", "-q", "--", &clone.url]).arg(&part).change().run()?;
    if clone.setup.is_some() {
        fs::write(part.join(".git").join(PENDING), "")?;
    }
    Ok(fs::rename(&part, &dir)?)
}

fn set_up(ctx: &Ctx, clone: &Clone_, setup: &str) -> Result<()> {
    let dir = ctx.paths.home.join(&clone.path);
    ctx.ui.info(format!("Setting up ~/{}", clone.path));
    let code = ctx.shell(setup).cwd(&dir).change().status()?;
    if code != 0 {
        bail!("exit code {code}; the next apply tries again");
    }
    Ok(fs::remove_file(dir.join(".git").join(PENDING))?)
}
