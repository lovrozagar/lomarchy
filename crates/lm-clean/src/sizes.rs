//! Sizes from earlier scans, to show what grew.

use std::{collections::BTreeMap, fs, path::PathBuf};

use lm_core::{Ctx, Result, fsx};
use serde::{Deserialize, Serialize};

use crate::{find, item::Item, settings::Settings};

const DAY: i64 = 86_400;
const MOST: usize = 60;

/// Bytes by name, for each task that was scanned.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Past {
    pub time: i64,
    pub tasks: BTreeMap<String, BTreeMap<String, u64>>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Growth {
    pub task: String,
    pub name: String,
    pub before: u64,
    pub now: u64,
    pub grew: u64,
    /// Days between the two scans.
    pub days: i64,
}

fn file(ctx: &Ctx) -> PathBuf {
    ctx.paths.state().join("clean-sizes.json")
}

/// A damaged file only costs the history.
pub fn load(ctx: &Ctx) -> Vec<Past> {
    fs::read(file(ctx)).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

pub fn save(ctx: &Ctx, settings: &Settings, items: &[Item], time: i64) -> Result<()> {
    if ctx.opts.dry_run {
        return Ok(());
    }
    let mut tasks: BTreeMap<_, _> =
        find::plan(settings).0.names().map(|name| (name.to_owned(), BTreeMap::new())).collect();
    for item in items {
        // Single large items are worth following, single thumbnails are not.
        let alone = item.found.policy.no_task.is_some();
        let task = if alone { find::REST.to_owned() } else { item.found.task.clone() };
        let name = if alone { item.name.clone() } else { item.found.title.clone() };
        *tasks.entry(task).or_default().entry(name).or_insert(0) += item.bytes.frees + item.bytes.shared;
    }
    let mut all = load(ctx);
    all.push(Past { time, tasks });
    let all = thin(all, time);
    fsx::write_atomic(&file(ctx), &serde_json::to_vec(&all)?, None)
}

/// Keeps every scan of the last day and the last scan of each day before.
fn thin(all: Vec<Past>, now: i64) -> Vec<Past> {
    let mut kept: Vec<Past> = vec![];
    for past in all {
        let same_day = |last: &Past| last.time / DAY == past.time / DAY && now - past.time > DAY;
        // Scans of other tasks do not replace each other.
        if kept.last().is_some_and(|last| same_day(last) && last.tasks.keys().eq(past.tasks.keys())) {
            kept.pop();
        }
        kept.push(past);
    }
    kept.split_off(kept.len().saturating_sub(MOST))
}

/// What grew, largest growth first. Each task's last scan is compared with the
/// newest one that is `since` days older, or with its first.
pub fn grown(all: &[Past], since: i64) -> Vec<Growth> {
    let mut last: BTreeMap<&str, usize> = BTreeMap::new();
    for (index, past) in all.iter().enumerate() {
        last.extend(past.tasks.keys().map(|task| (task.as_str(), index)));
    }
    let mut found = vec![];
    for (task, index) in last {
        let now = &all[index];
        let earlier: Vec<_> = all[..index].iter().filter(|past| past.tasks.contains_key(task)).collect();
        let old =
            earlier.iter().rev().find(|past| now.time - past.time >= since * DAY).or(earlier.first());
        let Some(old) = old else { continue };
        for (name, size) in &now.tasks[task] {
            let before = old.tasks[task].get(name).copied().unwrap_or(0);
            if *size > before {
                found.push(Growth {
                    task: task.to_owned(),
                    name: name.clone(),
                    before,
                    now: *size,
                    grew: size - before,
                    days: (now.time - old.time) / DAY,
                });
            }
        }
    }
    found.sort_by_key(|growth| std::cmp::Reverse(growth.grew));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(day: i64, sizes: &[(&str, &str, u64)]) -> Past {
        let mut tasks: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
        for (task, name, size) in sizes {
            tasks.entry(task.to_string()).or_default().insert(name.to_string(), *size);
        }
        Past { time: day * DAY, tasks }
    }

    #[test]
    fn compares_each_task_with_its_own_past() {
        let all = [
            past(1, &[("npm", "npm cache", 10), ("uv", "uv cache", 5)]),
            past(8, &[("npm", "npm cache", 20)]),
            past(9, &[("npm", "npm cache", 50), ("uv", "uv cache", 4)]),
        ];
        let grew = |since| -> Vec<_> {
            grown(&all, since).into_iter().map(|g| (g.name, g.before, g.now, g.days)).collect()
        };
        assert_eq!(grew(1), [("npm cache".into(), 20, 50, 1)]);
        assert_eq!(grew(7), [("npm cache".into(), 10, 50, 8)]);
        assert_eq!(grew(30), [("npm cache".into(), 10, 50, 8)], "the first scan is the oldest there is");
        assert_eq!(grown(&all[..1], 1), []);
        let new = [past(1, &[("large", "a", 1)]), past(2, &[("large", "a", 1), ("large", "b", 9)])];
        assert_eq!(grown(&new, 1).len(), 1, "something new grew from nothing");
    }

    #[test]
    fn keeps_one_scan_per_day() {
        let at = |time| Past { time, tasks: BTreeMap::new() };
        let now = 10 * DAY;
        let all = vec![at(DAY), at(DAY + 5), at(3 * DAY), at(now - 60), at(now)];
        let times: Vec<_> = thin(all, now).iter().map(|past| past.time).collect();
        assert_eq!(times, [DAY + 5, 3 * DAY, now - 60, now]);
        assert_eq!(thin((0..200).map(|day| at(day * DAY)).collect(), 200 * DAY).len(), MOST);
    }
}
