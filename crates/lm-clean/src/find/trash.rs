//! What was thrown away long ago, and old conversations of coding agents.

use std::{fs, path::Path, time::SystemTime};

use chrono::{Local, NaiveDateTime};
use lm_core::{Result, config::ComesBack::Never};
use walkdir::WalkDir;

use super::Finder;
use crate::{checkout::Checkouts, glob, item::Found};

/// One item per thing in the Trash, as old as the day it was put there.
pub fn trash(f: Finder<'_>) -> Result<Vec<Found>> {
    let trash = f.home(".local/share/Trash");
    let mut found = vec![];
    for info in glob::children(&trash.join("info")) {
        let Some(name) = info.file_name().and_then(|name| name.to_str()?.strip_suffix(".trashinfo"))
        else {
            continue;
        };
        let file = trash.join("files").join(name);
        let mut item = Found::new("trash", "Old Trash", Never, f.setting).checkouts(Checkouts::Ignore);
        item.permanent = true;
        item.last_use = Some(deleted_on(&info).ok_or_else(|| "it has no deletion date".into()));
        item = item.label(format!("Trash: {name}"));
        // The file comes first; its note can outlive it.
        let file = file.symlink_metadata().is_ok().then_some(file);
        item.paths = file.into_iter().chain([info]).collect();
        found.push(item);
    }
    Ok(found)
}

fn deleted_on(info: &Path) -> Option<SystemTime> {
    let text = fs::read_to_string(info).ok()?;
    let date = text.lines().find_map(|line| line.strip_prefix("DeletionDate="))?;
    let date = NaiveDateTime::parse_from_str(date.trim(), "%Y-%m-%dT%H:%M:%S").ok()?;
    Some(date.and_local_timezone(Local).earliest()?.into())
}

pub fn agent_sessions(f: Finder<'_>) -> Result<Vec<Found>> {
    let files = [".codex/sessions", ".grok/sessions"].map(|dir| WalkDir::new(f.home(dir)));
    let files = files.into_iter().flatten().flatten().filter(|entry| !entry.file_type().is_dir());
    let item = |entry: walkdir::DirEntry| {
        Found::new("agent-sessions", "Old agent sessions", Never, f.setting).path(entry.into_path())
    };
    Ok(files.map(item).collect())
}
