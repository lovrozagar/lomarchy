use async_trait::async_trait;
use chrono::DateTime;
use reqwest::Client;
use urlencoding::encode;

use crate::magnet::magnet_for;

use super::rss::{self, RssItem};
use super::{ApiError, SearchResult, Source, SourceCategory, get_text, is_adult_label, parse_size};

const BASE_URL: &str = "https://nyaa.si";
const TRACKER: &str = "http://nyaa.tracker.wf:7777/announce";

/// Nyaa (anime, music, software…), via its RSS feed — which carries the info
/// hash, size and peer counts, so no HTML scraping is needed.
pub struct NyaaSource {
    client: Client,
}

impl NyaaSource {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    async fn fetch(&self, params: &str) -> Result<Vec<SearchResult>, ApiError> {
        parse_feed(&get_text(&self.client, &format!("{BASE_URL}/?page=rss&f=0&{params}")).await?)
    }
}

#[async_trait]
impl Source for NyaaSource {
    fn id(&self) -> &'static str {
        "nyaa"
    }

    fn name(&self) -> &'static str {
        "Nyaa"
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchResult>, ApiError> {
        self.fetch(&format!("c=0_0&q={}", encode(query))).await
    }

    async fn browse(&self, category: SourceCategory) -> Result<Vec<SearchResult>, ApiError> {
        self.fetch(&format!("c={}", category_id(category))).await
    }
}

/// The category to browse. `Other` is literature; this site has nothing adult.
fn category_id(category: SourceCategory) -> &'static str {
    match category {
        SourceCategory::Audio => "2_0",
        SourceCategory::Video => "1_0",
        SourceCategory::Applications => "6_1",
        SourceCategory::Games => "6_2",
        SourceCategory::Other => "3_0",
    }
}

fn parse_feed(xml: &str) -> Result<Vec<SearchResult>, ApiError> {
    Ok(rss::parse_items(xml)?.iter().filter_map(to_result).collect())
}

/// Items without an info hash can't be downloaded, so they are dropped.
fn to_result(item: &RssItem) -> Option<SearchResult> {
    let info_hash = item.get("nyaa:infoHash");
    if info_hash.is_empty() {
        return None;
    }
    let name = item.get("title");
    let adult = is_adult_label(item.get("nyaa:category"));
    let category =
        if adult { SourceCategory::Other } else { category_from_id(item.get("nyaa:categoryId")) };
    let status = if item.get("nyaa:trusted") == "Yes" {
        Some("trusted".to_string())
    } else if item.get("nyaa:remake") == "Yes" {
        Some("remake".to_string())
    } else {
        None
    };
    let magnet = format!("{}&tr={}", magnet_for(info_hash, name), encode(TRACKER));
    Some(SearchResult {
        source: "nyaa".into(),
        // guid is the view URL, e.g. https://nyaa.si/view/2179440
        id: item.get("guid").rsplit('/').next().unwrap_or_default().to_string(),
        name: name.to_string(),
        info_hash: info_hash.to_string(),
        size: parse_size(item.get("nyaa:size")).unwrap_or(0),
        seeders: item.get("nyaa:seeders").parse().unwrap_or(0),
        leechers: item.get("nyaa:leechers").parse().unwrap_or(0),
        added: DateTime::parse_from_rfc2822(item.get("pubDate")).ok().map(|d| d.timestamp()),
        category,
        adult,
        uploader: None,
        num_files: None,
        download_count: item.get("nyaa:downloads").parse().ok(),
        status,
        descr: None,
        magnet: Some(magnet),
    })
}

/// Nyaa category ids are `<main>_<sub>`: 1 anime, 2 audio, 3 literature,
/// 4 live action, 5 pictures, 6 software (6_1 apps, 6_2 games).
fn category_from_id(id: &str) -> SourceCategory {
    match id {
        "6_2" => SourceCategory::Games,
        _ if id.starts_with("6_") => SourceCategory::Applications,
        _ if id.starts_with("1_") || id.starts_with("4_") => SourceCategory::Video,
        _ if id.starts_with("2_") => SourceCategory::Audio,
        _ => SourceCategory::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("fixtures/nyaa.xml");

    #[test]
    fn parses_rss_items() {
        let results = parse_feed(FIXTURE).unwrap();
        assert_eq!(results.len(), 2);
        let r = &results[0];
        assert_eq!(r.source, "nyaa");
        assert_eq!(r.id, "2179440");
        assert!(r.name.starts_with("[ToonsHub] One Piece EP1157"));
        assert_eq!(r.info_hash, "65d17a4e4bdd09fd79cc0fcd0db69c5a1427339c");
        assert_eq!(r.seeders, 300);
        assert_eq!(r.leechers, 24);
        assert_eq!(r.download_count, Some(791));
        assert_eq!(r.category, SourceCategory::Video);
        assert_eq!(r.size, parse_size("1.4 GiB").unwrap());
        assert_eq!(r.added, Some(1793119189));
        assert!(r.magnet().contains("nyaa.tracker.wf"));
    }

    #[test]
    fn empty_feed_has_no_results() {
        let xml = r#"<rss version="2.0"><channel><title>Nyaa</title></channel></rss>"#;
        assert!(parse_feed(xml).unwrap().is_empty());
    }

    #[test]
    fn maps_category_ids() {
        assert_eq!(category_from_id("1_2"), SourceCategory::Video);
        assert_eq!(category_from_id("4_1"), SourceCategory::Video);
        assert_eq!(category_from_id("2_1"), SourceCategory::Audio);
        assert_eq!(category_from_id("6_1"), SourceCategory::Applications);
        assert_eq!(category_from_id("6_2"), SourceCategory::Games);
        assert_eq!(category_from_id("3_1"), SourceCategory::Other);
    }

    #[test]
    fn an_adult_label_wins_over_the_category_id() {
        let results = parse_feed(include_str!("fixtures/nyaa_adult.xml")).unwrap();
        assert_eq!((results[0].category, results[0].adult), (SourceCategory::Other, true));
    }

    #[test]
    fn browsing_other_asks_for_literature() {
        assert_eq!(category_id(SourceCategory::Other), "3_0");
        assert_eq!(category_from_id(category_id(SourceCategory::Games)), SourceCategory::Games);
    }
}
