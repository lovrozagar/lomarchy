//! What a scan found, as text and as JSON.

use std::{
    io::{IsTerminal, Write},
    time::Instant,
};

use chrono::{DateTime, Local, SecondsFormat};
use lm_core::{Ctx, Exit, Result, Size, config::ComesBack};
use serde::Serialize;

use crate::{
    decide::{Group, count},
    delete::{Done, Outcome},
    item::Item,
    plan,
    scan::{self, Progress, Scan},
    settings::Settings,
    sizes,
    walk::Walker,
};

/// Rows of the table before the rest is only counted.
const ROWS: usize = 15;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Row<'a> {
    task: &'a str,
    name: &'a str,
    paths: Vec<String>,
    group: Group,
    reason: String,
    /// Bytes that deleting frees.
    size: u64,
    /// Bytes that stay, because other folders use the same files.
    shared: u64,
    /// False when `size` is the most it can be, or not known.
    exact: bool,
    last_used: Option<String>,
    comes_back: ComesBack,
    goes_to_trash: bool,
}

#[derive(Serialize)]
struct Sum {
    group: Group,
    items: usize,
    size: u64,
}

#[derive(Serialize)]
struct Report<'a> {
    groups: Vec<Sum>,
    items: Vec<Row<'a>>,
    notes: &'a [String],
}

pub fn row<'a>(item: &'a Item, permanent: bool) -> Row<'a> {
    let date = |time| DateTime::<Local>::from(time).to_rfc3339_opts(SecondsFormat::Secs, false);
    Row {
        task: &item.found.task,
        name: &item.name,
        paths: item.found.paths.iter().map(|path| path.display().to_string()).collect(),
        group: item.group(),
        reason: item.why.text(),
        size: item.bytes.frees,
        shared: item.bytes.shared,
        exact: item.bytes.exact,
        last_used: item.facts.last_use.as_ref().ok().map(|time| date(*time)),
        comes_back: item.found.policy.cost,
        goes_to_trash: item.goes_to_trash(permanent),
    }
}

pub fn in_group(items: &[Item], group: Group) -> Vec<usize> {
    (0..items.len()).filter(|index| items[*index].group() == group).collect()
}

/// Scans with a line of progress on the terminal, and remembers the sizes.
pub fn look(ctx: &Ctx, settings: &Settings, walker: &Walker) -> Result<Scan> {
    let show = std::io::stderr().is_terminal() && !ctx.opts.quiet;
    let last = std::sync::Mutex::new(None::<Instant>);
    let tell = |progress: Progress| {
        let mut last = last.lock().unwrap_or_else(|lock| lock.into_inner());
        if show && last.is_none_or(|time| time.elapsed().as_millis() > 80) {
            *last = Some(Instant::now());
            let text = match progress.all {
                0 => progress.now,
                all => format!("Looking at {} of {all}, {} so far", progress.done, Size(progress.bytes)),
            };
            // Not worth an error when the terminal is gone.
            let _ = write!(std::io::stderr(), "\r\x1b[K{text}");
        }
    };
    let scan = scan::scan(ctx, settings, walker, &tell);
    if show {
        let _ = write!(std::io::stderr(), "\r\x1b[K");
    }
    let mut scan = scan?;
    scan.notes.extend(remember(ctx, settings, &scan.items));
    Ok(scan)
}

/// Saves the sizes for `lm clean grown`, and says so when it cannot.
pub fn remember(ctx: &Ctx, settings: &Settings, items: &[Item]) -> Option<String> {
    let time = DateTime::<Local>::from(settings.now).timestamp();
    let error = sizes::save(ctx, settings, items, time).err()?;
    Some(format!("The sizes were not saved for `lm clean grown`: {error:#}"))
}

fn headline(done: &[Done]) -> String {
    let deleted = done.iter().filter(|done| matches!(done.outcome, Outcome::Deleted)).count();
    let trashed = done.iter().filter(|done| matches!(done.outcome, Outcome::Trashed)).count();
    let freed = Size(done.iter().map(|done| done.freed).sum());
    let trash = match trashed {
        0 => String::new(),
        some => format!(", moved {} to the Trash", count(some as u64, "item")),
    };
    format!("Deleted {}{trash}, freed {freed}.", count(deleted as u64, "item"))
}

/// Says what was deleted and what was not, and why.
pub fn results(ctx: &Ctx, done: &[Done]) -> Exit {
    ctx.ui.print(headline(done));
    let mut exit = Exit::Ok;
    for Done { name, outcome, .. } in done {
        match outcome {
            Outcome::LeftAlone(reason) => ctx.ui.warn(format!("Left alone: {name}: {reason}")),
            Outcome::Failed(reason) => {
                ctx.ui.warn(format!("Failed: {name}: {reason}"));
                exit = Exit::Code(1);
            }
            _ => {}
        }
    }
    exit
}

pub fn table(ctx: &Ctx, items: &[Item], which: &[usize]) {
    let groups = plan::alike(items, which);
    let mut rows: Vec<_> = groups
        .iter()
        .take(ROWS)
        .map(|group| {
            let name = match group.len() {
                1 => plan::names(items, group),
                _ => plan::heading(items, group),
            };
            vec![format!("  {}", plan::size(items, group).text()), name, items[group[0]].why.text()]
        })
        .collect();
    if groups.len() > ROWS {
        rows.push(vec![String::new(), format!("and {} more", groups.len() - ROWS)]);
    }
    ctx.ui.table(&rows);
}

pub fn scan(ctx: &Ctx, settings: &Settings) -> Result<Exit> {
    let Scan { items, notes } = look(ctx, settings, &Walker::new(ctx))?;
    let permanent = settings.options.permanent;
    let sum = |group| {
        let which = in_group(&items, group);
        Sum { group, items: which.len(), size: plan::size(&items, &which).frees }
    };
    ctx.ui.json(&Report {
        groups: Group::ALL.map(sum).into(),
        items: items.iter().map(|item| row(item, permanent)).collect(),
        notes: &notes,
    })?;
    if ctx.ui.is_json() {
        return Ok(Exit::Ok);
    }
    for group in Group::ALL {
        let which = in_group(&items, group);
        let what = match group {
            Group::Goes => "safe to delete",
            Group::YourCall => "asked about one by one",
            Group::Stays => "never deleted",
        };
        let size = plan::size(&items, &which).text();
        let items_in_it = count(which.len() as u64, "item");
        ctx.ui.print(ctx.ui.bold(&format!("{}: {items_in_it}, {size}, {what}", group.title())));
        table(ctx, &items, &which);
        ctx.ui.print("");
    }
    if let Some(target) = settings.options.free {
        let freed = plan::freed(&items, &plan::goes(&items, Some(target.0), permanent), permanent);
        ctx.ui.print(match freed >= target.0 {
            true => format!("Goes is enough to free {target}."),
            false => format!("Goes frees {} of {target}. The rest is your call.", Size(freed)),
        });
    }
    notes.iter().for_each(|note| ctx.ui.warn(note));
    ctx.ui.info("Delete with `lm clean`, or only what is safe with `lm clean run`.");
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headline_tells_the_trash_apart() {
        let done = |outcome, freed| Done { name: "x".into(), outcome, freed };
        let mut all = vec![
            done(Outcome::Deleted, 2048),
            done(Outcome::LeftAlone("in use".into()), 0),
            done(Outcome::Failed("no".into()), 0),
        ];
        assert_eq!(headline(&all), "Deleted 1 item, freed 2 KB.");
        all.push(done(Outcome::Trashed, 0));
        assert_eq!(headline(&all), "Deleted 1 item, moved 1 item to the Trash, freed 2 KB.");
    }
}
