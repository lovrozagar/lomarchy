//! The lists in `state/`, compared with this machine and merged.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lm_core::{Config, Ctx, Record, Result, Side, bail, record::side, state::List};
use serde::Serialize;

use crate::{capture, files::Change};

type Set = BTreeSet<String>;

#[derive(Clone, Debug, Serialize)]
pub struct ListChange {
    pub list: List,
    pub item: String,
    pub side: Side,
    pub change: Change,
}

impl ListChange {
    /// `packages: + name`
    pub fn text(&self) -> String {
        let name = self.list.file().trim_end_matches(".txt");
        let sign = match self.change {
            Change::New => "+ ",
            Change::Deleted => "- ",
            Change::Changed => "",
        };
        format!("{name}: {sign}{}", self.item)
    }
}

/// One list after a save.
struct Merged {
    list: List,
    /// What the repo should hold. None leaves the file alone.
    write: Option<Set>,
    /// What to remember. None keeps the old memory.
    remember: Option<Set>,
}

#[derive(Default)]
pub struct Lists {
    pub changes: Vec<ListChange>,
    /// Here, but removed from the repo by another machine. Nothing uninstalls
    /// them, so they are shown and do not count as a difference.
    pub leftover: Vec<ListChange>,
    merged: Vec<Merged>,
}

impl Lists {
    pub fn compare(ctx: &Ctx, config: &Config, record: &Record) -> Result<Self> {
        let repo = ctx.repo()?;
        let mut lists = Self::default();
        for (list, here) in capture::all(ctx, config) {
            let saved = list.read(&repo)?;
            let last = record.lists.get(&list).cloned().unwrap_or_default();
            if list.is_single() {
                lists.single(list, &here, &saved, &last);
            } else {
                lists.many(ctx, config, record, list, &here, &saved, &last)?;
            }
        }
        Ok(lists)
    }

    fn single(&mut self, list: List, here: &Set, saved: &Set, last: &Set) {
        let (here_value, saved_value) = (here.first(), saved.first());
        let side = side(last.first(), here_value, saved_value);
        let item = if side == Side::Repo { saved_value } else { here_value };
        if let (Some(item), true) = (item, side != Side::Same) {
            let change = if saved.is_empty() { Change::New } else { Change::Changed };
            self.changes.push(ListChange { list, item: item.clone(), side, change });
        }
        self.merged.push(Merged {
            list,
            write: (side == Side::Here).then(|| here.clone()),
            remember: matches!(side, Side::Here | Side::Same).then(|| here.clone()),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn many(
        &mut self,
        ctx: &Ctx,
        config: &Config,
        record: &Record,
        list: List,
        here: &Set,
        saved: &Set,
        last: &Set,
    ) -> Result<()> {
        let mut target = record.merge_list(list, here, saved);
        if matches!(list, List::Packages | List::Aur) {
            target = &target - &capture::unshared(config);
        }
        let changes = |items: Set, side, change| {
            items.into_iter().map(move |item| ListChange { list, item, side, change })
        };
        self.changes.extend(changes(&target - saved, Side::Here, Change::New));
        self.changes.extend(changes(saved - &target, Side::Here, Change::Deleted));
        let missing = missing(ctx, config, list, &target - here)?;
        self.changes.extend(changes(missing, Side::Repo, Change::New));
        self.leftover.extend(changes(here - &target, Side::Repo, Change::Deleted));
        self.merged.push(Merged {
            list,
            // An item another machine removed is remembered until it is gone here
            // too. Without that it would count as added here on the next save.
            remember: Some(here & &(&target | last)),
            write: (target != *saved).then_some(target),
        });
        Ok(())
    }

    pub fn save(&self, repo: &Path, record: &mut Record) -> Result<()> {
        for merged in &self.merged {
            if let Some(items) = &merged.write {
                merged.list.write(repo, items)?;
            }
            if let Some(items) = &merged.remember {
                record.lists.insert(merged.list, items.clone());
            }
        }
        Ok(())
    }
}

/// Of the items the repo has and this machine does not list, those really
/// missing. A package can be here as a dependency or as part of Omarchy, and a
/// unit can belong to another host.
fn missing(ctx: &Ctx, config: &Config, list: List, items: Set) -> Result<Set> {
    if items.is_empty() {
        return Ok(items);
    }
    Ok(match list {
        List::Packages | List::Aur => {
            // A package that provides another one counts as that one, as in apply.
            let output = ctx.cmd("pacman").arg("-T").args(&items).env("LC_ALL", "C").capture()?;
            // 127 means that some are missing.
            if !matches!(output.code, 0 | 127) {
                bail!("pacman -T failed: {}", output.stderr.trim());
            }
            output.stdout.split_whitespace().map(str::to_owned).collect()
        }
        List::Services | List::Units => {
            let own =
                if list == List::Units { capture::tracked_units(ctx, config)? } else { items.clone() };
            let absent = |name: &String| !capture::is_enabled(ctx, name).unwrap_or(false);
            items.into_iter().filter(|name| own.contains(name) && absent(name)).collect()
        }
        _ => items,
    })
}

/// Merges a list two machines changed. Taking each side's additions and removals
/// never conflicts.
pub fn merge_three(base: &Set, one: &Set, other: &Set) -> Set {
    one.union(other)
        .filter(|item| (one.contains(*item) && other.contains(*item)) || !base.contains(*item))
        .cloned()
        .collect()
}

/// The list stored at this path in the repo, unless it holds a single value.
pub fn at_path(path: &str) -> Option<List> {
    let names: BTreeMap<_, _> =
        List::ALL.into_iter().filter(|list| !list.is_single()).map(|list| (list.file(), list)).collect();
    names.get(path.strip_prefix("state/")?).copied()
}
