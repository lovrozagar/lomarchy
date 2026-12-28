//! `lm status`: what differs, and which side changed.

use lm_core::{Ctx, Exit, Result, Side, Size, tracked};
use lm_secret::Change as SecretChange;
use serde::Serialize;

use crate::{
    files::{self, FileChange, TooLarge, Unreadable},
    lists::{ListChange, Lists},
    repo,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    in_sync: bool,
    files: Vec<FileChange>,
    secrets: Vec<SecretChange>,
    lists: Vec<ListChange>,
    /// Never saved. Not a difference, because it would never go away.
    too_large: Vec<TooLarge>,
    /// Neither saved nor applied.
    unreadable: Vec<Unreadable>,
    /// Another machine took these off its lists. `lm` uninstalls nothing.
    leftover: Vec<ListChange>,
    /// Commits the server does not have.
    unpushed: usize,
}

pub fn run(ctx: &Ctx) -> Result<Exit> {
    let config = ctx.config()?;
    let record = ctx.record()?;
    let found = tracked::scan(ctx, &config, &record)?;
    let mut secrets = lm_secret::changes(ctx, &config, &record)?;
    secrets.retain(|secret| secret.side != Side::Same);
    let mut files = files::changes(&found, |_| true);
    let blocked = files::conflicts(&found);
    for file in &mut files {
        if blocked.contains(&file.path) {
            file.side = Side::Both;
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let Lists { changes: lists, leftover, .. } = Lists::compare(ctx, &config, &record)?;
    let status = Status {
        in_sync: files.is_empty() && secrets.is_empty() && lists.is_empty(),
        files,
        secrets,
        lists,
        too_large: files::too_large(&found),
        unreadable: files::unreadable(&found),
        leftover,
        unpushed: repo::unpushed(&ctx.git()?)?,
    };
    ctx.ui.json(&status)?;
    print(ctx, &status, config.save.max_file_size);
    Ok(if status.in_sync { Exit::Ok } else { Exit::Problems })
}

fn print(ctx: &Ctx, status: &Status, max: Size) {
    let groups = [
        (Side::Here, "Changed here, not saved yet; lm save saves it"),
        (Side::Repo, "Changed in the repo; lm apply brings it here"),
        (
            Side::Both,
            "Changed on both sides; see lm diff, then lm apply takes the repo version and lm track <path> the one here",
        ),
    ];
    for (side, title) in groups {
        let mut lines = vec![];
        for file in status.files.iter().filter(|file| file.side == side) {
            lines.push(format!("{:<8} {}", file.change.word(), file.path));
        }
        for secret in status.secrets.iter().filter(|secret| secret.side == side) {
            lines.push(format!("secret   ~/{}", secret.path));
        }
        lines.extend(status.lists.iter().filter(|item| item.side == side).map(ListChange::text));
        section(ctx, title, &lines);
    }
    let large: Vec<_> =
        status.too_large.iter().map(|file| format!("{}  {}", Size(file.size), file.path)).collect();
    section(ctx, &format!("Never saved, over save.maxFileSize of {max}"), &large);
    let closed: Vec<_> =
        status.unreadable.iter().map(|item| format!("{}  {}", item.path, item.reason)).collect();
    section(ctx, "Left alone, because it cannot be read", &closed);
    let leftover: Vec<_> = status.leftover.iter().map(ListChange::text).collect();
    section(ctx, "Removed on another machine, still here; remove it yourself if you want", &leftover);
    if status.in_sync {
        ctx.ui.print("This machine matches the repo.");
    }
    match status.unpushed {
        0 => {}
        1 => ctx.ui.print("1 commit is not pushed yet; lm save pushes it"),
        count => ctx.ui.print(format!("{count} commits are not pushed yet; lm save pushes them")),
    }
}

fn section(ctx: &Ctx, title: &str, lines: &[String]) {
    if lines.is_empty() {
        return;
    }
    ctx.ui.print(ctx.ui.bold(title));
    for line in lines {
        ctx.ui.print(format!("  {line}"));
    }
    ctx.ui.print("");
}
