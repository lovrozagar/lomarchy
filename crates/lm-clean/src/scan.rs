//! Finds everything, looks at the facts of each item and sorts it into a group.

use std::{
    collections::HashMap,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use lm_core::{Ctx, Result, config::Decide};

use crate::{
    checkout,
    decide::{Check, Facts, Group, Policy, Why, decide},
    find, guard,
    in_use::InUse,
    item::{Bytes, Found, Item, Sizing},
    settings::Settings,
    walk::Walker,
};

/// Enough to keep a disk busy without slowing the machine down.
const THREADS: usize = 4;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress {
    /// What is looked at now.
    pub now: String,
    pub done: usize,
    /// Zero while items are still being found.
    pub all: usize,
    pub bytes: u64,
}

pub struct Scan {
    pub items: Vec<Item>,
    /// What the scan could not do.
    pub notes: Vec<String>,
}

/// `walker.stop` ends it early; what it found so far must not be used then.
pub fn scan(
    ctx: &Ctx,
    settings: &Settings,
    walker: &Walker,
    tell: &(dyn Fn(Progress) + Sync),
) -> Result<Scan> {
    let (plan, mut notes) = find::plan(settings);
    let catch = plan.run(ctx, settings, |task| {
        tell(Progress { now: format!("Looking for {task}"), ..Progress::default() });
        !walker.stopped()
    })?;
    notes.extend(catch.notes);

    let in_use = InUse::look(ctx);
    let (next, bytes) = (AtomicUsize::new(0), AtomicU64::new(0));
    let done = Mutex::new(vec![]);
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                while let Some((index, found)) = {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    catch.found.get(index).map(|found| (index, found))
                } {
                    if walker.stopped() {
                        break;
                    }
                    let total = bytes.load(Ordering::Relaxed);
                    tell(Progress {
                        now: found.name(ctx),
                        done: index,
                        all: catch.found.len(),
                        bytes: total,
                    });
                    if let Some(item) = gather(ctx, settings, walker, &in_use, found.clone()) {
                        bytes.fetch_add(item.bytes.frees, Ordering::Relaxed);
                        done.lock().unwrap_or_else(|lock| lock.into_inner()).push((index, item));
                    }
                }
            });
        }
    });
    let mut items = done.into_inner().unwrap_or_else(|lock| lock.into_inner());
    items.sort_by_key(|(index, _)| *index);
    let items = settle(items.into_iter().map(|(_, item)| item).collect());
    Ok(Scan { items, notes })
}

/// The facts of one item. None when it is gone or too small to matter.
pub fn gather(
    ctx: &Ctx,
    settings: &Settings,
    walker: &Walker,
    in_use: &InUse,
    found: Found,
) -> Option<Item> {
    let mut found = found;
    if !found.paths.is_empty() {
        found.paths.retain(|path| path.symlink_metadata().is_ok());
        found.paths.first()?;
    }
    let walked = walker.walk(&found.paths);
    if walked.frees < found.at_least {
        return None;
    }

    let mut used = vec![found.in_use.clone()];
    let mut unclear = walked.error.clone();
    let mut last_use = found.last_use.clone().unwrap_or_else(|| walked.last_use(settings.now));
    for path in found.paths.iter().chain(&found.used_with) {
        match guard::real(path) {
            Ok(real) => {
                used.push(in_use.check(&real));
                if real != expected(ctx, path) {
                    unclear.get_or_insert_with(|| "it is reached through a link".into());
                }
            }
            Err(_) => unclear = Some(format!("cannot read {}", ctx.paths.tilde(path))),
        }
    }
    if let Some(project) = &found.used_with {
        let around = walker.walk(std::slice::from_ref(project)).last_use(settings.now);
        last_use = last_use.and_then(|own| Ok(own.max(around?)));
    }
    if let Some(place) = &walked.mount {
        used.push(Check::Yes(format!("Another drive is mounted at {}", ctx.paths.tilde(place))));
    }

    let mut facts = Facts {
        kept: found.kept.clone().or_else(|| kept(settings, &found)),
        in_use: worst(used),
        work: Check::No,
        last_use,
        unclear,
    };
    // Git is slow, so it is only asked about what could still go.
    if decide(&facts, &found.policy, settings.now).group() != Group::Stays {
        facts.work = checkout::check(ctx, found.checkouts, &walked.repos, &found.paths);
    }

    let exact = walked.error.is_none();
    let bytes = match found.sizing {
        Sizing::Files => Bytes { frees: walked.frees, shared: walked.shared, exact },
        Sizing::AtMost => Bytes { frees: walked.frees, shared: 0, exact: false },
        Sizing::Known(size) => Bytes { frees: size, shared: 0, exact: true },
        Sizing::Unknown => Bytes::default(),
    };
    let first = found.paths.first().and_then(|path| path.symlink_metadata().ok());
    let told = Policy { decide: Decide::Go, ..found.policy.clone() };
    Some(Item {
        name: found.name(ctx),
        bytes,
        ids: found.paths.iter().filter_map(|path| id(path)).collect(),
        why: decide(&facts, &found.policy, settings.now),
        would_go: decide(&facts, &told, settings.now).group() == Group::Goes,
        is_dir: first.map(|meta| meta.is_dir()),
        worktree_of: walked.repos.iter().filter_map(|repo| checkout::main_repo(ctx, repo)).collect(),
        facts,
        found,
    })
}

fn id(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    Some((meta.dev(), meta.ino()))
}

/// The path with only the home folder's own links followed.
fn expected(ctx: &Ctx, path: &Path) -> PathBuf {
    let home = fs::canonicalize(&ctx.paths.home).unwrap_or_else(|_| ctx.paths.home.clone());
    path.strip_prefix(&ctx.paths.home).map_or_else(|_| path.to_owned(), |rest| home.join(rest))
}

fn kept(settings: &Settings, found: &Found) -> Option<String> {
    found.paths.iter().find_map(|path| {
        if let Some(reason) = settings.protected.refuses(path) {
            return Some(reason);
        }
        let real = guard::real(path).unwrap_or_else(|_| path.clone());
        let meets = |keep: &PathBuf| {
            let followed = fs::canonicalize(keep).unwrap_or_else(|_| keep.clone());
            let touches = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
            touches(path, keep) || touches(&real, &followed)
        };
        settings.keep.iter().any(meets).then(|| "Named in clean.keep".into())
    })
}

fn worst(checks: Vec<Check>) -> Check {
    let unclear = checks.iter().find(|check| matches!(check, Check::Unclear(_))).cloned();
    checks.into_iter().find(|check| matches!(check, Check::Yes(_))).or(unclear).unwrap_or_default()
}

/// Indexes of the items that contain each item.
fn around(items: &[Item]) -> Vec<Vec<usize>> {
    let mut places: HashMap<&Path, Vec<usize>> = HashMap::new();
    for (index, item) in items.iter().enumerate() {
        for path in &item.found.paths {
            places.entry(path).or_default().push(index);
        }
    }
    let outer = |(index, item): (usize, &Item)| {
        let Some(first) = item.found.paths.first() else { return vec![] };
        let above = first.ancestors().filter_map(|path| places.get(path)).flatten().copied();
        // Of two that cover the same, the first one counts as around the other.
        let mut found: Vec<_> = above
            .filter(|other| *other != index && items[*other].contains(item))
            .filter(|other| *other < index || !item.contains(&items[*other]))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    };
    items.iter().enumerate().map(outer).collect()
}

/// Settles items inside other items. What holds something that stays, stays; and
/// nothing is listed twice.
fn settle(mut items: Vec<Item>) -> Vec<Item> {
    let around = around(&items);
    for (inner, outers) in around.iter().enumerate() {
        for outer in outers {
            let (group, name) = (items[inner].group(), items[inner].name.clone());
            if group > items[*outer].group() {
                items[*outer].why = match group {
                    Group::Stays => Why::Kept(format!("Holds {name}, which stays")),
                    _ => Why::Unclear(format!("it holds {name}, which is your call")),
                };
                items[*outer].would_go = false;
            }
        }
    }
    let twice = |index: usize| {
        let group = items[index].group();
        around[index].iter().any(|outer| match items[*outer].group() {
            // An exact copy is one item, whatever its group.
            Group::Stays => items[index].contains(&items[*outer]),
            outer => outer == group,
        })
    };
    let keep: Vec<_> = (0..items.len()).map(|index| !twice(index)).collect();
    let mut keep = keep.into_iter();
    items.retain(|_| keep.next().unwrap_or(true));
    items
}

/// `chosen` without what is inside another chosen item.
pub fn outermost(items: &[Item], chosen: &[usize]) -> Vec<usize> {
    let picked: Vec<Item> = chosen.iter().map(|index| items[*index].clone()).collect();
    let around = around(&picked);
    chosen.iter().zip(around).filter(|(_, outer)| outer.is_empty()).map(|(index, _)| *index).collect()
}

#[cfg(test)]
mod tests;
