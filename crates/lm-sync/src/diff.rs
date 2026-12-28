//! `lm diff`: the differences as text, from the repo to this machine.

use std::{fs, path::Path, time::Duration};

use lm_core::{
    Ctx, Exit, Failure, Result, Side,
    tracked::{self, Entry, shown},
};
use serde::Serialize;
use similar::TextDiff;

use crate::{
    files::{Change, FileChange},
    lists::Lists,
    place::Place,
};

#[derive(Serialize)]
struct Difference {
    path: String,
    side: Side,
    change: Change,
    /// None for binary files and secrets.
    diff: Option<String>,
    #[serde(skip)]
    note: Option<String>,
}

pub fn run(ctx: &Ctx, path: Option<&String>) -> Result<Exit> {
    let config = ctx.config()?;
    let record = ctx.record()?;
    let place = path.map(|path| Place::new(ctx, path));
    let found = tracked::scan(ctx, &config, &record)?;
    if let Some(place) = &place {
        let known = tracked::list(ctx, &config)?
            .iter()
            .any(|item| place.is_below(item.scope, &item.path) || place.covers(item.scope, &item.path));
        if !known && !place.is_secret(&config) {
            return Err(Failure::usage(format!("{} is not tracked", place.shown())));
        }
    }
    let mut all = vec![];
    for entry in found.entries.iter().filter(|entry| entry.side != Side::Same) {
        if place.as_ref().is_none_or(|place| place.covers(entry.scope, &entry.path)) {
            all.push(difference(entry)?);
        }
    }
    for stale in found.stale {
        if place.as_ref().is_none_or(|place| place.covers(stale.scope, &stale.path)) {
            all.push(Difference {
                path: shown(stale.scope, &stale.path),
                side: Side::Here,
                change: Change::Deleted,
                diff: None,
                note: Some("ignored or encrypted now, so the copy in the repo goes".into()),
            });
        }
    }
    for secret in lm_secret::changes(ctx, &config, &record)? {
        let wanted = place.as_ref().is_none_or(|place| place.covers(tracked::Scope::Home, &secret.path));
        if secret.side != Side::Same && wanted {
            all.push(Difference {
                path: format!("~/{}", secret.path),
                side: secret.side,
                change: Change::Changed,
                diff: None,
                note: Some("encrypted; the content is not shown".into()),
            });
        }
    }
    if place.is_none() {
        for item in Lists::compare(ctx, &config, &record)?.changes {
            // Seen from the repo, what only the repo has is missing here.
            let added = (item.change == Change::Deleted) == (item.side == Side::Repo);
            all.push(Difference {
                path: format!("state/{}", item.list.file()),
                side: item.side,
                change: item.change,
                diff: Some(format!("{}{}\n", if added { '+' } else { '-' }, item.item)),
                note: None,
            });
        }
    }
    ctx.ui.json(&all)?;
    for item in &all {
        print(ctx, item);
    }
    if all.is_empty() {
        ctx.ui.info("no differences");
        return Ok(Exit::Ok);
    }
    Ok(Exit::Problems)
}

enum Content {
    None,
    Text(String),
    Link(String),
    Binary,
}

fn content(path: &Path, exists: bool) -> Result<Content> {
    if !exists {
        return Ok(Content::None);
    }
    if let Ok(target) = fs::read_link(path) {
        return Ok(Content::Link(format!("link to {}\n", target.display())));
    }
    let text = String::from_utf8(fs::read(path)?).ok().filter(|text| !text.contains('\0'));
    Ok(text.map_or(Content::Binary, Content::Text))
}

fn difference(entry: &Entry) -> Result<Difference> {
    let FileChange { path, side, change } = FileChange::of(entry);
    let old = content(&entry.repo, entry.repo_print.is_some())?;
    let new = content(&entry.here, entry.here_print.is_some())?;
    let name = |content: &Content, side: &str| match content {
        Content::None => "/dev/null".to_owned(),
        _ => format!("{path} ({side})"),
    };
    let names = (name(&old, "repo"), name(&new, "here"));
    let diff = match (old, new) {
        (Content::Binary, _) | (_, Content::Binary) => None,
        (old, new) => {
            let text = |content| match content {
                Content::Text(text) | Content::Link(text) => text,
                _ => String::new(),
            };
            let (old, new) = (text(old), text(new));
            let diff = TextDiff::configure().timeout(Duration::from_secs(2)).diff_lines(&old, &new);
            Some(diff.unified_diff().header(&names.0, &names.1).to_string())
        }
    };
    let runs = |print: &Option<String>| print.as_ref().map(|print| print.starts_with("exec:"));
    let note = match (runs(&entry.repo_print), runs(&entry.here_print)) {
        _ if diff.is_none() => Some("binary".into()),
        (Some(false), Some(true)) => Some("executable here, not in the repo".into()),
        (Some(true), Some(false)) => Some("executable in the repo, not here".into()),
        _ => None,
    };
    Ok(Difference { path, side, change, diff, note })
}

fn print(ctx: &Ctx, item: &Difference) {
    let side = match item.side {
        Side::Repo => "in the repo",
        Side::Both => "on both sides",
        _ => "here",
    };
    ctx.ui.print(ctx.ui.bold(&format!("{}: {} {side}", item.path, item.change.word())));
    if let Some(note) = &item.note {
        ctx.ui.print(format!("  {note}"));
    }
    let color = ctx.ui.has_color();
    for line in item.diff.iter().flat_map(|diff| diff.lines()) {
        let code = match line.as_bytes().first() {
            _ if line.starts_with("+++") || line.starts_with("---") => "2",
            Some(b'+') => "32",
            Some(b'-') => "31",
            Some(b'@') => "36",
            _ => "0",
        };
        ctx.ui.print(if color { format!("\x1b[{code}m{line}\x1b[0m") } else { line.to_owned() });
    }
    ctx.ui.print("");
}
