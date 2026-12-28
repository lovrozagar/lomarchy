//! Theme and wallpaper: single values, set only when the repo's changed.

use std::{collections::BTreeSet, fs, path::Path};

use lm_core::{Ctx, Result, Side, bail, record::side, state::List};

use crate::{lists::wanted, plan::Plan, work::Work};

const CURRENT: &str = ".local/state/omarchy/current";

/// The value here, in the form `state/` holds.
fn current(ctx: &Ctx, list: List) -> Option<String> {
    let dir = ctx.paths.home.join(CURRENT);
    match list {
        List::Theme => Some(fs::read_to_string(dir.join("theme.name")).ok()?.trim().to_owned()),
        _ => Some(ctx.paths.tilde(&fs::read_link(dir.join("background")).ok()?)),
    }
}

/// The repo's value, unless it is set already or the user changed it here.
fn new_value(work: &Work, list: List) -> Result<Option<String>> {
    let repo = wanted(work, list)?.pop_first();
    let last = work.record.lists.get(&list).and_then(BTreeSet::first);
    let changed = side(last, current(work.ctx, list).as_ref(), repo.as_ref());
    Ok(repo.filter(|_| matches!(changed, Side::Repo | Side::Both)))
}

struct Pending {
    theme: Option<String>,
    background: Option<String>,
}

fn pending(work: &Work) -> Result<Pending> {
    let theme = new_value(work, List::Theme)?;
    let mut background = new_value(work, List::Background)?;
    if theme.is_some() && background.is_none() {
        // A new theme brings its own wallpaper.
        background = wanted(work, List::Background)?.pop_first();
    }
    Ok(Pending { theme, background })
}

fn missing(background: &str) -> String {
    format!("wallpaper {background} is not on this machine; is it in files.track?")
}

/// `arriving` tells whether this apply writes the file at a path.
pub fn plan(work: &Work, plan: &mut Plan, arriving: impl Fn(&Path) -> bool) {
    plan.step("theme", |plan| {
        let pending = pending(work)?;
        let new_theme = pending.theme.is_some();
        plan.add("Set theme", pending.theme.into_iter().collect());
        if let Some(background) = pending.background {
            let path = work.ctx.paths.expand(&background);
            if path.exists() || arriving(&path) || new_theme {
                plan.add("Set wallpaper", vec![background]);
            } else {
                plan.problems.push(missing(&background));
            }
        }
        Ok(())
    });
}

pub fn run(work: &mut Work) -> Result<()> {
    let pending = pending(work)?;
    if let Some(theme) = pending.theme {
        work.ctx.ui.title(format!("Setting theme {theme}"));
        let result = work.ctx.cmd("omarchy").args(["theme", "set", &theme]).change().run();
        work.done(&format!("theme {theme}"), result);
    }
    let Some(background) = pending.background else { return Ok(()) };
    if current(work.ctx, List::Background).as_ref() == Some(&background) {
        return Ok(());
    }
    let path = work.ctx.paths.expand(&background);
    if !path.exists() {
        bail!(missing(&background));
    }
    work.ctx.ui.title(format!("Setting wallpaper {background}"));
    let result = work.ctx.cmd("omarchy").args(["theme", "bg", "set"]).arg(&path).change().run();
    work.done(&format!("wallpaper {background}"), result);
    Ok(())
}
