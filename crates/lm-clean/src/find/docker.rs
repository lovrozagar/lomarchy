//! Stopped containers, untagged images and build cache. Volumes hold data and
//! are never looked at.

use std::time::SystemTime;

use chrono::DateTime;
use lm_core::{
    Result,
    config::ComesBack::{Never, Rebuild},
};
use serde_json::Value;

use super::{Finder, printed_size};
use crate::{
    decide::{Check, count, days_since},
    item::{Found, Line, Sizing},
};

fn text<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry[key].as_str().unwrap_or_default()
}

/// Docker writes `2026-10-21 02:37:20 +0200 CEST` in one place and RFC 3339 in another.
fn date(text: &str) -> Result<SystemTime, String> {
    let words: Vec<_> = text.split(' ').take(3).collect();
    let time = DateTime::parse_from_rfc3339(text)
        .or_else(|_| DateTime::parse_from_str(&words.join(" "), "%Y-%m-%d %H:%M:%S%.f %z"));
    match time {
        Ok(time) if time.timestamp() > 0 => Ok(time.into()),
        _ => Err("Docker gives no date for it".into()),
    }
}

fn size(entry: &Value, key: &str) -> Sizing {
    printed_size(text(entry, key), 1000.0).map_or(Sizing::Unknown, Sizing::Known)
}

pub fn find(f: Finder<'_>) -> Result<Vec<Found>> {
    if !f.ctx.have("docker") {
        return Ok(vec![]);
    }
    let usage = f.ctx.cmd("docker").args(["system", "df", "-v", "--format", "json"]).text()?;
    if usage.is_empty() {
        return Ok(vec![]);
    }
    let usage: Value = serde_json::from_str(&usage)?;
    let list = |key: &str| usage[key].as_array().cloned().unwrap_or_default();
    let mut found = vec![];

    for container in list("Containers") {
        let id = text(&container, "ID");
        let label = format!("container {}", text(&container, "Names"));
        let mut item = Found::new("docker", "Stopped containers", Never, f.setting)
            .label(label.clone())
            .sizing(size(&container, "Size"))
            .run([Line::new(&["docker", "container", "rm", id])]);
        match text(&container, "State") {
            "exited" | "dead" | "created" => {
                let format = "{{.State.FinishedAt}}";
                let ended = f.ctx.cmd("docker").args(["inspect", "--format", format, id]).text();
                let ended = ended.ok().and_then(|text| date(&text).ok());
                item.last_use = Some(ended.map_or_else(|| date(text(&container, "CreatedAt")), Ok));
            }
            "" => {
                item.last_use = Some(date(text(&container, "CreatedAt")));
                item.in_use = Check::Unclear(format!("Docker does not say whether {label} runs"));
            }
            state => item.in_use = Check::Yes(format!("The {label} is {state}")),
        }
        found.push(item);
    }

    for image in list("Images") {
        let untagged = text(&image, "Repository") == "<none>" && text(&image, "Tag") == "<none>";
        if !untagged {
            continue;
        }
        let id = text(&image, "ID");
        let short = id.trim_start_matches("sha256:").chars().take(12).collect::<String>();
        let mut item = Found::new("docker", "Untagged images", Rebuild, f.setting)
            .label(format!("image {short}"))
            .sizing(size(&image, "UniqueSize"))
            .run([Line::new(&["docker", "image", "rm", id])]);
        item.last_use = Some(date(text(&image, "CreatedAt")));
        item.in_use = match text(&image, "Containers").parse::<i64>() {
            Ok(0) => Check::No,
            Ok(used) if used > 0 => Check::Yes(format!("Used by {}", count(used as u64, "container"))),
            _ => Check::Unclear("Docker does not say whether a container uses it".into()),
        };
        found.push(item);
    }

    // The builder picks entries by age itself, so they are one item per side.
    let (mut old, mut recent) = ((0, None), (0, None));
    for entry in list("BuildCache").iter().filter(|entry| text(entry, "InUse") != "true") {
        let last = date(text(entry, "LastUsedAt")).or_else(|_| date(text(entry, "CreatedAt")));
        let Ok(last) = last else { continue };
        let stale = days_since(last, f.settings.now) >= u64::from(f.setting.days);
        let (bytes, newest) = if stale { &mut old } else { &mut recent };
        if text(entry, "Shared") != "true" {
            *bytes += printed_size(text(entry, "Size"), 1000.0).unwrap_or(0);
        }
        *newest = (*newest).max(Some(last));
    }
    let until = format!("until={}h", u64::from(f.setting.days) * 24);
    for (label, (bytes, newest)) in [("old build cache", old), ("recent build cache", recent)] {
        let Some(newest) = newest else { continue };
        let mut item = Found::new("docker", "Docker build cache", Rebuild, f.setting)
            .label(label)
            .sizing(Sizing::Known(bytes))
            .run([Line::new(&["docker", "builder", "prune", "--all", "--force", "--filter", &until])]);
        item.last_use = Some(Ok(newest));
        found.push(item);
    }
    found.iter_mut().for_each(|item| {
        item.from_tool = true;
        item.permanent = true;
    });
    Ok(found)
}
