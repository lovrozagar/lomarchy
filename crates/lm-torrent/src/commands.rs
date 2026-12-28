//! `search`, `browse`, `info` and `magnet`.

use std::{collections::HashSet, sync::Arc};

use anyhow::{Context, Result, bail};
use lm_core::{
    Ctx, Exit, Failure,
    config::{TorrentCategory, TorrentSort},
};
use serde_json::json;

use crate::{
    download::Input,
    format::{self, Listing},
    order, runtime, scrape, seen,
    sources::{self, Aggregate, ApiError, SearchResult, Source, SourceCategory},
    target::{self, Id, Target},
};

pub enum Query {
    /// Words, and the category to show.
    Search(String, TorrentCategory),
    Browse(TorrentCategory),
}

pub struct View {
    pub sort: TorrentSort,
    pub hide_dead: bool,
    pub live_counts: bool,
    pub limit: Option<usize>,
}

/// `None` stands for all categories.
pub fn source_category(category: TorrentCategory) -> Option<SourceCategory> {
    match category {
        TorrentCategory::All => None,
        TorrentCategory::Audio => Some(SourceCategory::Audio),
        TorrentCategory::Video => Some(SourceCategory::Video),
        TorrentCategory::Apps => Some(SourceCategory::Applications),
        TorrentCategory::Games => Some(SourceCategory::Games),
        TorrentCategory::Other => Some(SourceCategory::Other),
    }
}

pub fn list(ctx: &Ctx, sources: &[Arc<dyn Source>], query: &Query, view: &View) -> Result<Exit> {
    let (results, live) = runtime()?.block_on(find(ctx, sources, query, view))?;
    if let Err(error) = seen::save(ctx, &results) {
        ctx.ui.warn(format!("cannot remember these results for lm torrent info: {error:#}"));
    }
    if results.is_empty() {
        ctx.ui.info("No results found");
    } else {
        ctx.ui.print(format::table(&results));
    }
    let is_live = |r: &SearchResult| live.contains(&r.info_hash.to_lowercase());
    ctx.ui.json(&results.iter().map(|r| Listing::new(r, is_live(r))).collect::<Vec<_>>())?;
    Ok(Exit::Ok)
}

/// The results to show, and the info hashes whose counts are confirmed.
async fn find(
    ctx: &Ctx,
    sources: &[Arc<dyn Source>],
    query: &Query,
    view: &View,
) -> Result<(Vec<SearchResult>, HashSet<String>)> {
    let (answer, browse) = match query {
        Query::Search(words, _) if words.is_empty() => {
            return Err(Failure::usage("type at least one word to search for"));
        }
        Query::Search(words, _) => (sources::search_all(sources, words).await, false),
        Query::Browse(category) => match source_category(*category) {
            Some(category) => (sources::browse_all(sources, category).await, true),
            None => return Err(Failure::usage("name one category to browse")),
        },
    };
    let Aggregate { mut results, errors } = match answer {
        Err(ApiError::Unsupported) => {
            let names: Vec<_> = sources.iter().map(|source| source.name()).collect();
            bail!("{} has no category lists; use lm torrent search", names.join(", "));
        }
        answer => answer?,
    };
    for (source, error) in errors {
        ctx.ui.warn(format!("{source} did not answer: {error}"));
    }
    if let Query::Search(_, category) = query
        && let Some(category) = source_category(*category)
    {
        results.retain(|r| r.category == category);
    }
    let live = if view.live_counts { scrape::refresh(&mut results).await } else { HashSet::new() };
    if view.hide_dead {
        results.retain(|r| r.seeders > 0);
    }
    let limit = view.limit.unwrap_or(usize::MAX);
    if browse {
        results.sort_by_key(|r| std::cmp::Reverse(r.added));
        results.truncate(limit);
    }
    results.sort_by(|a, b| order::compare(view.sort, &live, a, b));
    results.truncate(limit);
    Ok((results, live))
}

pub fn info(ctx: &Ctx, sources: &[Arc<dyn Source>], id: &str, live_counts: bool) -> Result<Exit> {
    let id = Id::parse(id)?;
    let (result, live) = runtime()?.block_on(async {
        let mut result = [target::details(ctx, sources, &id, true).await?];
        let live = live_counts && !scrape::refresh(&mut result).await.is_empty();
        let [result] = result;
        anyhow::Ok((result, live))
    })?;
    ctx.ui.print(format::details(ctx, &result));
    ctx.ui.json(&Listing::new(&result, live))?;
    Ok(Exit::Ok)
}

pub fn magnet(ctx: &Ctx, sources: &[Arc<dyn Source>], id: &str) -> Result<Exit> {
    let id = Id::parse(id)?;
    let magnet = runtime()?.block_on(target::magnet(ctx, sources, &id))?;
    ctx.ui.print(&magnet);
    ctx.ui.json(&json!({ "magnet": magnet }))?;
    Ok(Exit::Ok)
}

/// What to give the torrent engine for an argument of `download` or `play`.
pub fn input(ctx: &Ctx, sources: &[Arc<dyn Source>], text: &str) -> Result<Input> {
    Ok(match Target::parse(ctx, text)? {
        Target::Magnet(link) => Input::Magnet(link),
        Target::File(path) => Input::Bytes(
            std::fs::read(&path).with_context(|| format!("cannot read {}", ctx.paths.tilde(&path)))?,
        ),
        Target::Id(id) => Input::Magnet(runtime()?.block_on(target::magnet(ctx, sources, &id))?),
    })
}
