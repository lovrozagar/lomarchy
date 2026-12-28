//! Order and filter of results, shared by the commands and the TUI.

use std::{cmp::Ordering, collections::HashSet};

use lm_core::config::TorrentSort;

use crate::sources::SearchResult;

/// Best first. Counts confirmed by a tracker come before ones a site claims.
pub fn compare(
    sort: TorrentSort,
    verified: &HashSet<String>,
    a: &SearchResult,
    b: &SearchResult,
) -> Ordering {
    let live = |r: &SearchResult| verified.contains(&r.info_hash.to_lowercase());
    match sort {
        TorrentSort::Seeders => live(b)
            .cmp(&live(a))
            .then_with(|| b.seeders.cmp(&a.seeders))
            .then_with(|| b.leechers.cmp(&a.leechers)),
        TorrentSort::Leechers => live(b)
            .cmp(&live(a))
            .then_with(|| b.leechers.cmp(&a.leechers))
            .then_with(|| b.seeders.cmp(&a.seeders)),
        TorrentSort::Size => b.size.cmp(&a.size).then_with(|| b.seeders.cmp(&a.seeders)),
        TorrentSort::Date => b.added.cmp(&a.added).then_with(|| b.seeders.cmp(&a.seeders)),
    }
}

/// Short name for the narrow results title.
pub fn label(sort: TorrentSort) -> &'static str {
    match sort {
        TorrentSort::Seeders => "SE",
        TorrentSort::Leechers => "LE",
        TorrentSort::Size => "Size",
        TorrentSort::Date => "Date",
    }
}

/// The order the `S` key switches to.
pub fn next(sort: TorrentSort) -> TorrentSort {
    match sort {
        TorrentSort::Seeders => TorrentSort::Size,
        TorrentSort::Size => TorrentSort::Date,
        TorrentSort::Date => TorrentSort::Leechers,
        TorrentSort::Leechers => TorrentSort::Seeders,
    }
}
