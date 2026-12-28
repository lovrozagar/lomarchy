//! Package cache, snapshots and logs. These need root.

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use lm_core::{
    Ctx, Result, Size, bail,
    config::ComesBack::{Itself, Never},
};
use serde_json::Value;

use super::{Finder, printed_size};
use crate::{
    decide::{Age, Check, count},
    glob,
    item::{Found, Line, Sizing},
};

/// Beyond `pacmanKeep` versions, and every version of packages that are gone.
pub fn pacman(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("paccache") {
        return Ok(vec![]);
    }
    let keep = format!("-rk{}", f.settings.clean.pacman_keep);
    let mut files = BTreeSet::new();
    for which in [keep.replace("-r", "-dv"), "-dvuk0".into()] {
        let output = f.ctx.cmd("paccache").arg("--nocolor").arg(&which).env("LC_ALL", "C").capture()?;
        // It ends with 1 when there is nothing to delete.
        if !output.ok() && !output.stdout.contains("no candidate") {
            bail!("paccache failed: {}", output.stderr.trim());
        }
        let paths = output.stdout.lines().map(|line| PathBuf::from(line.trim()));
        files.extend(paths.filter(|path| path.is_absolute()));
    }
    let limit = format!("pacmanKeep, {}", count(f.settings.clean.pacman_keep.into(), "version"));
    let size: u64 = files.iter().filter_map(|path| fs::metadata(path).ok()).map(|meta| meta.len()).sum();
    let mut item = Found::new("pacman", "Old pacman packages", Itself, f.setting)
        .label(format!("{} in the pacman cache", count(files.len() as u64, "package file")))
        .age(match files.is_empty() {
            true => Age::Within(format!("Nothing is over your limit ({limit})")),
            false => Age::Over(format!("Over your limit ({limit}) or no longer installed")),
        })
        .sizing(Sizing::Known(size))
        .run([Line::root(&["paccache", &keep]), Line::root(&["paccache", "-ruk0"])]);
    item.from_tool = true;
    if f.ctx.paths.system("/var/lib/pacman/db.lck").exists() {
        item.in_use = Check::Yes("In use by pacman".into());
    }
    Ok(vec![item])
}

/// Applies the number limit set in snapper itself.
pub fn snapshots(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("snapper") {
        return Ok(vec![]);
    }
    let folder = f.ctx.paths.system("/etc/snapper/configs");
    let mut names: Vec<_> = glob::children(&folder)
        .iter()
        .filter_map(|path| Some(path.file_name()?.to_str()?.to_owned()))
        .collect();
    if names.is_empty() {
        names.push("root".into());
    }
    let mut found = vec![];
    for name in names {
        let mut item = Found::new("snapshots", "Old snapshots", Never, f.setting)
            .sizing(Sizing::Unknown)
            .label(format!("snapshots of {name}"))
            .run([Line::root(&["snapper", "-c", &name, "cleanup", "number"])]);
        item.permanent = true;
        item.from_tool = true;
        item.policy.age = match over_limit(f.ctx, &folder.join(&name), &name) {
            Ok((0, all)) => {
                Age::Within(format!("{} are within the limit set in snapper", count(all, "snapshot")))
            }
            Ok(_) => Age::Any,
            Err(_) => {
                item.last_use = Some(Err("snapper does not list them without root".into()));
                Age::Days(f.setting.days)
            }
        };
        found.push(item);
    }
    Ok(found)
}

/// How many snapshots its number limits would delete, and how many there are.
fn over_limit(ctx: &Ctx, config: &Path, name: &str) -> Result<(u64, u64)> {
    let words = ["--jsonout", "-c", name, "list"];
    let text = match ctx.cmd("snapper").args(words).text() {
        Ok(text) => text,
        // This only reads, and fails instead of asking for a password.
        Err(_) => ctx.cmd("sudo").args(["-n", "snapper"]).args(words).text()?,
    };
    let list: Value = serde_json::from_str(&text)?;
    let Some(list) = list[name].as_array() else { bail!("unexpected list") };
    let config = fs::read_to_string(config)?;
    let limit = |key: &str| -> Option<u64> {
        let value = config.lines().find_map(|line| line.trim().strip_prefix(key)?.strip_prefix('='))?;
        value.trim_matches('"').rsplit('-').next()?.parse().ok()
    };
    let Some((plain, important)) = limit("NUMBER_LIMIT").zip(limit("NUMBER_LIMIT_IMPORTANT")) else {
        bail!("no number limit");
    };
    let (mut counts, mut all) = ([0u64; 2], 0);
    for snapshot in list.iter().filter(|snapshot| snapshot["number"].as_u64() != Some(0)) {
        all += 1;
        if snapshot["cleanup"] == "number" {
            counts[usize::from(snapshot["userdata"]["important"] == "yes")] += 1;
        }
    }
    Ok((counts[0].saturating_sub(plain) + counts[1].saturating_sub(important), all))
}

pub fn journal(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("journalctl") {
        return Ok(vec![]);
    }
    let text = f.ctx.cmd("journalctl").arg("--disk-usage").env("LC_ALL", "C").text()?;
    let mut words = text.split_whitespace().filter_map(|word| printed_size(word, 1024.0));
    let Some(used) = words.next() else { bail!("journalctl gave no size") };
    let max = f.settings.clean.journal_max;
    let limit = format!("your limit (journalMax, {max})");
    let vacuum = format!("--vacuum-size={}", max.0);
    let mut item = Found::new("journal", "Old system logs", Never, f.setting)
        .label("system logs")
        .age(match used > max.0 {
            true => Age::Over(format!("{} is over {limit}", Size(used))),
            false => Age::Within(format!("{} is within {limit}", Size(used))),
        })
        .sizing(Sizing::Known(used.saturating_sub(max.0)))
        .run([Line::root(&["journalctl", &vacuum])]);
    item.permanent = true;
    item.from_tool = true;
    Ok(vec![item])
}
