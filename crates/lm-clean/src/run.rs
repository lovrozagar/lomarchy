//! `lm clean run`: what is safe goes, the rest is listed.

use lm_core::{Ctx, Exit, Result, Size};
use serde::Serialize;

use crate::{
    decide::{Group, count},
    delete::{self, Deleter, Done, Outcome},
    item::Item,
    plan, report,
    scan::{Scan, outermost},
    settings::Settings,
    walk::Walker,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    freed: u64,
    deleted: Vec<Line>,
    left_alone: Vec<Line>,
    failed: Vec<Line>,
    /// With `--dry-run`: what would be deleted.
    would_delete: Vec<report::Row<'a>>,
    your_call: Vec<report::Row<'a>>,
    notes: &'a [String],
}

#[derive(Serialize)]
struct Line {
    name: String,
    freed: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

pub fn run(ctx: &Ctx, settings: &Settings) -> Result<Exit> {
    let mut walker = Walker::new(ctx);
    let Scan { items, notes } = report::look(ctx, settings, &walker)?;
    let chosen = plan::goes(&items, settings.options.free.map(|size| size.0), false);
    let chosen = outermost(&items, &chosen);
    let asks = report::in_group(&items, Group::YourCall);
    let rows = |which: &[usize]| which.iter().map(|index| report::row(&items[*index], false)).collect();
    let frees = plan::freed(&items, &chosen, false);

    if chosen.is_empty() {
        ctx.ui.print("There is nothing that is safe to delete without asking.");
    } else {
        let size = plan::size(&items, &chosen).text();
        ctx.ui.title(format!("To delete: {}, {size}", count(chosen.len() as u64, "item")));
        report::table(ctx, &items, &chosen);
    }
    let mut results = vec![];
    if !chosen.is_empty() && !ctx.opts.dry_run {
        if ctx.ui.confirm(&format!("Delete these and free {}?", Size(frees)))? {
            let picked = chosen.iter().map(|index| items[*index].clone()).collect();
            results = delete_all(ctx, settings, &mut walker, picked);
        } else {
            ctx.ui.print("Nothing was deleted.");
        }
    }
    let lines = |pick: fn(&Outcome) -> Option<Option<&String>>| {
        let line = |done: &Done| {
            Some(Line {
                name: done.name.clone(),
                freed: done.freed,
                reason: pick(&done.outcome)?.cloned(),
            })
        };
        results.iter().filter_map(line).collect::<Vec<_>>()
    };
    let report = Report {
        freed: results.iter().map(|done| done.freed).sum(),
        deleted: lines(|outcome| matches!(outcome, Outcome::Deleted | Outcome::Trashed).then_some(None)),
        left_alone: lines(|outcome| match outcome {
            Outcome::LeftAlone(reason) => Some(Some(reason)),
            _ => None,
        }),
        failed: lines(|outcome| match outcome {
            Outcome::Failed(reason) => Some(Some(reason)),
            _ => None,
        }),
        would_delete: if ctx.opts.dry_run { rows(&chosen) } else { vec![] },
        your_call: rows(&asks),
        notes: &notes,
    };
    ctx.ui.json(&report)?;
    let exit = if results.is_empty() { Exit::Ok } else { report::results(ctx, &results) };
    if !asks.is_empty() && !ctx.ui.is_json() {
        ctx.ui.print(format!("\nYour call, not touched: {}", count(asks.len() as u64, "item")));
        report::table(ctx, &items, &asks);
        ctx.ui.info("Go through them with `lm clean`.");
    }
    if !ctx.ui.is_json() {
        notes.iter().for_each(|note| ctx.ui.warn(note));
    }
    Ok(exit)
}

fn delete_all(ctx: &Ctx, settings: &Settings, walker: &mut Walker, mut items: Vec<Item>) -> Vec<Done> {
    delete::order(&mut items);
    let mut deleter = Deleter::new(ctx, settings, walker);
    if items.first().is_some_and(|item| item.found.needs_root()) {
        deleter.root_works = delete::password(ctx);
    }
    let results = items.iter().map(|item| deleter.delete(item)).collect();
    deleter.finish();
    results
}
