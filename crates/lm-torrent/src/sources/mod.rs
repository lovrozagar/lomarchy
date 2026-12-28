//! Pluggable torrent search backends.
//!
//! Every site implements [`Source`] and normalizes its listings into
//! [`SearchResult`], so the CLI and TUI can render and download results without
//! knowing which site they came from.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::future::join_all;
use lm_core::config::TorrentSource;
use serde::{Deserialize, Serialize};

use reqwest::{Client, Response, StatusCode};

use crate::magnet::magnet_for;

pub mod bitsearch;
pub mod limetorrents;
pub mod nyaa;
mod rss;
pub mod torrentdownload;
pub mod tpb;

pub use bitsearch::BitsearchSource;
pub use limetorrents::LimeTorrentsSource;
pub use nyaa::NyaaSource;
pub use torrentdownload::TorrentDownloadSource;
pub use tpb::TpbSource;

#[derive(Debug)]
pub enum ApiError {
    Reqwest(reqwest::Error),
    RateLimited,
    /// The source answered but its payload could not be parsed.
    Parse(String),
    /// The source has no equivalent for the requested operation (e.g. a
    /// category it does not carry).
    Unsupported,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::Reqwest(e) => write!(f, "{e}"),
            ApiError::RateLimited => {
                f.write_str("Rate limited (429): too many requests, try again later")
            }
            ApiError::Parse(e) => write!(f, "Unexpected response: {e}"),
            ApiError::Unsupported => f.write_str("Not supported by this source"),
        }
    }
}

impl std::error::Error for ApiError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ApiError::Reqwest(e) => Some(e),
            ApiError::RateLimited | ApiError::Parse(_) | ApiError::Unsupported => None,
        }
    }
}

impl From<reqwest::Error> for ApiError {
    fn from(e: reqwest::Error) -> Self {
        ApiError::Reqwest(e)
    }
}

/// Browse scopes shared by every source. Each source maps these onto its own
/// category scheme.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceCategory {
    Audio,
    Video,
    #[serde(rename = "apps")]
    Applications,
    Games,
    Other,
}

impl SourceCategory {
    /// Short icon + label for display.
    pub fn label(&self) -> (&'static str, &'static str) {
        match self {
            SourceCategory::Audio => ("♪", "Audio"),
            SourceCategory::Video => ("▶", "Video"),
            SourceCategory::Applications => ("⚙", "Apps"),
            SourceCategory::Games => ("🎮", "Games"),
            SourceCategory::Other => ("◈", "Other"),
        }
    }
}

/// A torrent listing normalized across sources.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct SearchResult {
    /// Id of the [`Source`] that produced this result (e.g. `"tpb"`).
    pub source: String,
    /// Source-specific id; only unique within `source`.
    pub id: String,
    pub name: String,
    pub info_hash: String,
    /// Total size in bytes.
    pub size: u64,
    pub seeders: u32,
    pub leechers: u32,
    /// Upload time as a unix timestamp, when the source exposes it.
    pub added: Option<i64>,
    pub category: SourceCategory,
    /// The source labels this as adult, so it stays under `Other` when merged
    /// with a listing that has another category.
    #[serde(default, skip_serializing)]
    pub adult: bool,
    pub uploader: Option<String>,
    pub num_files: Option<u32>,
    pub download_count: Option<u32>,
    /// Uploader trust level or similar badge (e.g. TPB's `vip`).
    pub status: Option<String>,
    pub descr: Option<String>,
    /// Magnet link provided by the source, if any. Prefer [`SearchResult::magnet`].
    pub magnet: Option<String>,
}

impl SearchResult {
    /// The source's own magnet link, or one built from the info hash with the
    /// default tracker list.
    pub fn magnet(&self) -> String {
        self.magnet.clone().unwrap_or_else(|| magnet_for(&self.info_hash, &self.name))
    }

    /// The id `lm torrent info` and the other commands accept: a plain number
    /// for `tpb`, the info hash for `torrentdownload`, else `source:id`.
    pub fn handle(&self) -> String {
        match self.source.as_str() {
            "tpb" | "torrentdownload" => self.id.clone(),
            source => format!("{source}:{}", self.id),
        }
    }
}

#[allow(clippy::double_must_use)]
#[async_trait]
pub trait Source: Send + Sync {
    /// Stable machine id, used in output and on the command line.
    fn id(&self) -> &'static str;
    /// Human-readable name.
    fn name(&self) -> &'static str;
    /// Free-text search. `query` is raw, sources handle their own encoding.
    async fn search(&self, query: &str) -> Result<Vec<SearchResult>, ApiError>;
    /// List the latest / top torrents in a category.
    async fn browse(&self, category: SourceCategory) -> Result<Vec<SearchResult>, ApiError>;
    /// Look up one torrent by the source's own id, or `None` if it is unknown.
    async fn lookup(&self, _id: &str) -> Result<Option<SearchResult>, ApiError> {
        Err(ApiError::Unsupported)
    }
}

/// The chosen sources in the given order, without repeats.
pub fn pick(
    ids: &[TorrentSource],
    bitsearch_key: Option<&str>,
) -> Result<Vec<Arc<dyn Source>>, ApiError> {
    let client = http_client()?;
    let mut seen = Vec::new();
    let mut picked: Vec<Arc<dyn Source>> = Vec::new();
    for id in ids {
        if seen.contains(id) {
            continue;
        }
        seen.push(*id);
        let client = client.clone();
        picked.push(match id {
            TorrentSource::Tpb => Arc::new(TpbSource::new(client)),
            TorrentSource::Nyaa => Arc::new(NyaaSource::new(client)),
            TorrentSource::Bitsearch => Arc::new(BitsearchSource::new(client, bitsearch_key)),
            TorrentSource::Limetorrents => Arc::new(LimeTorrentsSource::new(client)),
            TorrentSource::Torrentdownload => Arc::new(TorrentDownloadSource::new(client)),
        });
    }
    Ok(picked)
}

// --- helpers shared by source implementations -------------------------------

/// HTTP client used by the sources and the tracker scraper.
pub(crate) fn http_client() -> reqwest::Result<Client> {
    Client::builder().user_agent("lm-torrent").timeout(Duration::from_secs(10)).build()
}

/// Fetch `url` as text.
pub(crate) async fn get_text(client: &Client, url: &str) -> Result<String, ApiError> {
    Ok(check_status(client.get(url).send().await?)?.text().await?)
}

/// Whether a source's own label marks a listing as adult. Such listings are
/// shown under [`SourceCategory::Other`].
pub(crate) fn is_adult_label(label: &str) -> bool {
    let label = label.to_lowercase();
    ["xxx", "porn", "adult", "hentai", "erotic"].iter().any(|word| label.contains(word))
}

/// Map rate limiting to [`ApiError::RateLimited`] and other HTTP errors to
/// [`ApiError::Reqwest`].
pub(crate) fn check_status(res: Response) -> Result<Response, ApiError> {
    if res.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err(ApiError::RateLimited);
    }
    Ok(res.error_for_status()?)
}

/// Parse human sizes such as `1.4 GiB`, `697.57 MB` or `512 Bytes` into bytes.
/// Torrent sites use `MB`/`GB` for binary multiples, so both spellings are
/// treated as powers of 1024.
pub(crate) fn parse_size(s: &str) -> Option<u64> {
    let (num, unit) = s.trim().split_once(' ')?;
    let num: f64 = num.replace(',', "").parse().ok()?;
    let exp = match unit.trim() {
        "B" | "Bytes" | "bytes" => 0,
        "KB" | "KiB" | "kB" => 1,
        "MB" | "MiB" => 2,
        "GB" | "GiB" => 3,
        "TB" | "TiB" => 4,
        _ => return None,
    };
    Some((num * 1024f64.powi(exp)) as u64)
}

/// Results merged from several sources, plus the sources that failed.
#[derive(Debug)]
pub struct Aggregate {
    pub results: Vec<SearchResult>,
    pub errors: Vec<(&'static str, ApiError)>,
}

/// Search every source concurrently; results are merged by [`merge`] and
/// ranked by seeders.
pub async fn search_all(sources: &[Arc<dyn Source>], query: &str) -> Result<Aggregate, ApiError> {
    let batches = join_all(sources.iter().map(|s| async move { (s.id(), s.search(query).await) }));
    merge(batches.await, |a, b| b.seeders.cmp(&a.seeders))
}

/// Browse a category on every source concurrently; newest first.
pub async fn browse_all(
    sources: &[Arc<dyn Source>],
    category: SourceCategory,
) -> Result<Aggregate, ApiError> {
    let batches = join_all(sources.iter().map(|s| async move { (s.id(), s.browse(category).await) }));
    merge(batches.await, |a, b| b.added.cmp(&a.added))
}

/// Combine per-source batches: torrents seen on several sources (same info
/// hash) are kept once, with the highest peer counts. A single batch keeps the
/// source's own ordering; several are sorted with `order`.
///
/// Sources that don't support the request are skipped; failures are reported
/// in [`Aggregate::errors`] unless every source failed, in which case the
/// first error is returned.
fn merge(
    batches: Vec<(&'static str, Result<Vec<SearchResult>, ApiError>)>,
    order: impl Fn(&SearchResult, &SearchResult) -> std::cmp::Ordering,
) -> Result<Aggregate, ApiError> {
    let mut results: Vec<SearchResult> = Vec::new();
    let mut by_hash: HashMap<String, usize> = HashMap::new();
    let mut errors = Vec::new();
    let mut answered = 0;
    for (id, batch) in batches {
        let batch = match batch {
            Ok(batch) => batch,
            Err(ApiError::Unsupported) => continue,
            Err(e) => {
                errors.push((id, e));
                continue;
            }
        };
        answered += 1;
        for r in batch {
            let key = r.info_hash.to_lowercase();
            match by_hash.get(&key) {
                Some(&i) => merge_into(&mut results[i], r),
                None => {
                    by_hash.insert(key, results.len());
                    results.push(r);
                }
            }
        }
    }
    if answered == 0 {
        return Err(if errors.is_empty() { ApiError::Unsupported } else { errors.remove(0).1 });
    }
    if answered > 1 {
        results.sort_by(order);
    }
    Ok(Aggregate { results, errors })
}

/// Merge duplicate listings for the same info hash, keeping whichever source
/// provides richer metadata (uploader, trust badge, real category, etc.) and
/// backfilling any missing fields from the other listing.
fn merge_into(dst: &mut SearchResult, incoming: SearchResult) {
    let max_seeders = dst.seeders.max(incoming.seeders);
    let max_leechers = dst.leechers.max(incoming.leechers);

    let (mut primary, secondary) = if metadata_score(&incoming) > metadata_score(dst) {
        (incoming, std::mem::replace(dst, dst.clone()))
    } else {
        (std::mem::replace(dst, dst.clone()), incoming)
    };

    if primary.size == 0 {
        primary.size = secondary.size;
    }
    if primary.adult || secondary.adult {
        primary.adult = true;
        primary.category = SourceCategory::Other;
    } else if primary.category == SourceCategory::Other {
        primary.category = secondary.category;
    }
    if primary.added.is_none() {
        primary.added = secondary.added;
    }
    if primary.uploader.is_none() {
        primary.uploader = secondary.uploader;
    }
    if primary.num_files.is_none() {
        primary.num_files = secondary.num_files;
    }
    if primary.download_count.is_none() {
        primary.download_count = secondary.download_count;
    }
    if primary.status.is_none() {
        primary.status = secondary.status;
    }
    if primary.descr.is_none() {
        primary.descr = secondary.descr;
    }
    if primary.magnet.is_none() {
        primary.magnet = secondary.magnet;
    }
    primary.seeders = max_seeders;
    primary.leechers = max_leechers;
    *dst = primary;
}

fn metadata_score(r: &SearchResult) -> u32 {
    let mut score = match r.source.as_str() {
        "tpb" | "nyaa" => 4,
        "bitsearch" => 2,
        "limetorrents" => 1,
        _ => 0,
    };
    if r.category != SourceCategory::Other {
        score += 2;
    }
    if r.uploader.is_some() {
        score += 2;
    }
    if r.status.is_some() {
        score += 2;
    }
    if r.added.is_some() {
        score += 1;
    }
    if r.num_files.is_some() {
        score += 1;
    }
    if r.descr.is_some() {
        score += 1;
    }
    if r.magnet.is_some() {
        score += 1;
    }
    score
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(source: &str, hash: &str, seeders: u32) -> SearchResult {
        SearchResult {
            source: source.into(),
            id: hash.into(),
            name: hash.into(),
            info_hash: hash.into(),
            size: 0,
            seeders,
            leechers: 0,
            added: None,
            category: SourceCategory::Other,
            adult: false,
            uploader: None,
            num_files: None,
            download_count: None,
            status: None,
            descr: None,
            magnet: None,
        }
    }

    fn by_seeders(a: &SearchResult, b: &SearchResult) -> std::cmp::Ordering {
        b.seeders.cmp(&a.seeders)
    }

    #[test]
    fn merge_dedups_by_info_hash_and_ranks() {
        let agg = merge(
            vec![
                ("tpb", Ok(vec![result("tpb", "AAA", 5), result("tpb", "bbb", 1)])),
                ("nyaa", Ok(vec![result("nyaa", "aaa", 9), result("nyaa", "ccc", 3)])),
            ],
            by_seeders,
        )
        .unwrap();
        let got: Vec<_> = agg.results.iter().map(|r| (r.source.as_str(), r.seeders)).collect();
        // Same metadata richness: keeps first source's metadata with max seeders.
        assert_eq!(got, vec![("tpb", 9), ("nyaa", 3), ("tpb", 1)]);
        assert!(agg.errors.is_empty());
    }

    #[test]
    fn merge_prefers_richer_metadata_over_inflated_seeders() {
        let mut tpb = result("tpb", "aaa", 50);
        tpb.uploader = Some("vip_user".into());
        tpb.status = Some("vip".into());
        tpb.category = SourceCategory::Video;
        tpb.added = Some(1700000000);

        let mut tdl = result("torrentdownload", "AAA", 1480);
        tdl.size = 123456;

        let agg =
            merge(vec![("torrentdownload", Ok(vec![tdl])), ("tpb", Ok(vec![tpb]))], by_seeders).unwrap();
        assert_eq!(agg.results.len(), 1);
        let r = &agg.results[0];
        assert_eq!(r.source, "tpb");
        assert_eq!(r.uploader.as_deref(), Some("vip_user"));
        assert_eq!(r.status.as_deref(), Some("vip"));
        assert_eq!(r.category, SourceCategory::Video);
        // Backfills missing size from secondary source and keeps max pre-scrape seeders.
        assert_eq!(r.size, 123456);
        assert_eq!(r.seeders, 1480);
    }

    #[test]
    fn merge_keeps_single_source_order() {
        let agg =
            merge(vec![("tpb", Ok(vec![result("tpb", "a", 1), result("tpb", "b", 9)]))], by_seeders)
                .unwrap();
        assert_eq!(agg.results[0].info_hash, "a");
    }

    #[test]
    fn merge_reports_partial_failures() {
        let agg = merge(
            vec![("tpb", Err(ApiError::RateLimited)), ("nyaa", Ok(vec![result("nyaa", "a", 1)]))],
            by_seeders,
        )
        .unwrap();
        assert_eq!(agg.results.len(), 1);
        assert_eq!(agg.errors.len(), 1);
        assert_eq!(agg.errors[0].0, "tpb");
    }

    #[test]
    fn merge_fails_when_every_source_fails() {
        let err = merge(
            vec![("tpb", Err(ApiError::RateLimited)), ("nyaa", Err(ApiError::Unsupported))],
            by_seeders,
        )
        .unwrap_err();
        assert!(matches!(err, ApiError::RateLimited));
    }

    #[test]
    fn merge_skips_unsupported_sources() {
        let agg = merge(
            vec![("tpb", Ok(vec![result("tpb", "a", 1)])), ("nyaa", Err(ApiError::Unsupported))],
            by_seeders,
        )
        .unwrap();
        assert_eq!(agg.results.len(), 1);
        assert!(agg.errors.is_empty());
    }

    #[test]
    fn parses_sizes() {
        assert_eq!(parse_size("512 Bytes"), Some(512));
        assert_eq!(parse_size("1.5 KiB"), Some(1536));
        assert_eq!(parse_size("2 GiB"), Some(2 << 30));
        assert_eq!(parse_size("1 MB"), Some(1 << 20));
        assert_eq!(parse_size("1,024 KB"), Some(1 << 20));
        assert_eq!(parse_size("garbage"), None);
        assert_eq!(parse_size("3 parsecs"), None);
    }

    #[test]
    fn merge_keeps_adult_listings_under_other() {
        for flip in [false, true] {
            let labelled = SearchResult { adult: true, ..result("tpb", "aaa", 5) };
            let plain =
                SearchResult { category: SourceCategory::Video, ..result("limetorrents", "AAA", 5) };
            let batch = if flip { [plain, labelled] } else { [labelled, plain] };
            let agg =
                merge(batch.into_iter().map(|r| ("x", Ok(vec![r]))).collect(), by_seeders).unwrap();
            assert_eq!(agg.results.len(), 1);
            assert_eq!(agg.results[0].category, SourceCategory::Other);
        }
    }

    #[test]
    fn adult_labels_are_recognized() {
        for label in ["XXX", "xxx videos", "Other - Adult", "Anime - Hentai", "Porn"] {
            assert!(is_adult_label(label), "{label}");
        }
        for label in ["", "Movies", "Other - Audio Books", "Games - PC"] {
            assert!(!is_adult_label(label), "{label}");
        }
    }

    #[test]
    fn picks_the_configured_sources_once_each() {
        let ids = |list: &[TorrentSource]| {
            pick(list, None).unwrap().iter().map(|s| s.id()).collect::<Vec<_>>()
        };
        assert_eq!(
            ids(TorrentSource::ALL),
            vec!["tpb", "nyaa", "bitsearch", "limetorrents", "torrentdownload"]
        );
        let (tpb, nyaa) = (TorrentSource::Tpb, TorrentSource::Nyaa);
        assert_eq!(ids(&[nyaa, tpb, nyaa]), vec!["nyaa", "tpb"]);
    }

    #[test]
    fn source_ids_match_the_config_words() {
        for (word, source) in TorrentSource::ALL.iter().zip(pick(TorrentSource::ALL, None).unwrap()) {
            assert_eq!(word.word(), source.id());
        }
    }

    #[test]
    fn handles_name_the_source_unless_the_id_is_enough() {
        assert_eq!(result("tpb", "7", 0).handle(), "7");
        assert_eq!(result("nyaa", "7", 0).handle(), "nyaa:7");
        assert_eq!(result("torrentdownload", "AB", 0).handle(), "AB");
    }

    #[test]
    fn category_words_have_no_adult_one() {
        use SourceCategory::*;
        let words: Vec<_> = [Audio, Video, Applications, Games, Other]
            .iter()
            .map(|c| serde_json::to_value(c).unwrap())
            .collect();
        assert_eq!(words, ["audio", "video", "apps", "games", "other"]);
    }
}
