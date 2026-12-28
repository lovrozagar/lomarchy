//! Which of the items in Goes are taken, and in what order.

use std::cmp::Reverse;

use lm_core::config::ComesBack;

use crate::{
    decide::{Group, count},
    item::{Bytes, Item},
    scan::outermost,
};

/// Cheapest to lose first.
pub fn cost(item: &Item) -> u8 {
    match item.found.policy.cost {
        ComesBack::Itself => 0,
        ComesBack::Rebuild => 1,
        ComesBack::Never => 2,
    }
}

/// Items that can share a line or a question: same task, same kind, same reason.
/// Largest first.
pub fn alike(items: &[Item], which: &[usize]) -> Vec<Vec<usize>> {
    let mut found: Vec<Vec<usize>> = vec![];
    for index in which {
        let item = &items[*index];
        let same = |other: &Item| {
            let (a, b) = (&item.found, &other.found);
            a.task == b.task && a.title == b.title && item.why.like(&other.why)
        };
        match found.iter_mut().find(|group| same(&items[group[0]])) {
            Some(group) => group.push(*index),
            None => found.push(vec![*index]),
        }
    }
    found.iter_mut().for_each(|group| group.sort_by_key(|index| Reverse(items[*index].bytes.frees)));
    found.sort_by_key(|group| Reverse(size(items, group).frees));
    found
}

/// The size of several items together.
pub fn size(items: &[Item], which: &[usize]) -> Bytes {
    let start = Bytes { exact: true, ..Bytes::default() };
    outermost(items, which).into_iter().map(|index| items[index].bytes).fold(start, |sum, item| Bytes {
        frees: sum.frees + item.frees,
        shared: sum.shared + item.shared,
        exact: sum.exact && item.exact,
    })
}

/// "Old downloads, 6 files", or just the name of a single item.
pub fn heading(items: &[Item], which: &[usize]) -> String {
    let title = &items[which[0]].found.title;
    if which.len() == 1 {
        return title.clone();
    }
    let all = |dir: bool| which.iter().all(|index| items[*index].is_dir == Some(dir));
    let thing = if all(true) {
        "folder"
    } else if all(false) {
        "file"
    } else {
        "item"
    };
    format!("{title}, {}", count(which.len() as u64, thing))
}

/// "~/Downloads/example.iso and 5 more"
pub fn names(items: &[Item], which: &[usize]) -> String {
    let first = &items[which[0]].name;
    if which.len() == 1 { first.clone() } else { format!("{first} and {} more", which.len() - 1) }
}

/// Bytes that deleting these really frees.
pub fn freed(items: &[Item], chosen: &[usize], permanent: bool) -> u64 {
    outermost(items, chosen).into_iter().map(|index| items[index].freed(permanent)).sum()
}

/// Items that go without a question. With a target only as many as it takes,
/// the cheapest to lose first and of those the largest.
pub fn goes(items: &[Item], target: Option<u64>, permanent: bool) -> Vec<usize> {
    let mut chosen: Vec<_> =
        (0..items.len()).filter(|index| items[*index].group() == Group::Goes).collect();
    let Some(target) = target else { return chosen };
    chosen.sort_by_key(|index| (cost(&items[*index]), Reverse(items[*index].freed(permanent))));
    let mut sum = 0;
    chosen.retain(|index| {
        let wanted = sum < target;
        sum += if wanted { items[*index].freed(permanent) } else { 0 };
        wanted
    });
    chosen
}
