use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use urlencoding::encode;

use super::{ApiError, SearchResult, Source, SourceCategory, get_text};

const BASE_URL: &str = "https://apibay.org";

/// TPB, via the apibay.org JSON API.
pub struct TpbSource {
    client: Client,
}

impl TpbSource {
    pub fn new(client: Client) -> Self {
        Self { client }
    }

    async fn list(&self, query: &str) -> Result<Vec<SearchResult>, ApiError> {
        parse_list(&get_text(&self.client, &format!("{BASE_URL}/q.php?q={}", encode(query))).await?)
    }
}

#[async_trait]
impl Source for TpbSource {
    fn id(&self) -> &'static str {
        "tpb"
    }

    fn name(&self) -> &'static str {
        "TPB"
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchResult>, ApiError> {
        self.list(query).await
    }

    async fn browse(&self, category: SourceCategory) -> Result<Vec<SearchResult>, ApiError> {
        self.list(&format!("category:{}", category_code(category))).await
    }

    async fn lookup(&self, id: &str) -> Result<Option<SearchResult>, ApiError> {
        parse_info(&get_text(&self.client, &format!("{BASE_URL}/t.php?id={}", encode(id))).await?)
    }
}

/// A row of a list or a details answer. Numbers are strings in lists and real
/// numbers in details, so all are read as text.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Torrent {
    #[serde(deserialize_with = "text")]
    added: String,
    #[serde(deserialize_with = "text")]
    category: String,
    descr: Option<String>,
    #[serde(deserialize_with = "optional_text")]
    download_count: Option<String>,
    #[serde(deserialize_with = "text")]
    id: String,
    #[serde(rename = "info_hash")]
    info_hash: String,
    #[serde(deserialize_with = "text")]
    leechers: String,
    name: String,
    #[serde(rename = "num_files", deserialize_with = "optional_text")]
    num_files: Option<String>,
    #[serde(deserialize_with = "text")]
    seeders: String,
    #[serde(deserialize_with = "text")]
    size: String,
    #[serde(deserialize_with = "text")]
    status: String,
    #[serde(deserialize_with = "text")]
    username: String,
}

fn optional_text<'de, D: Deserializer<'de>>(value: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(value)? {
        Value::String(text) => Some(text),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    })
}

fn text<'de, D: Deserializer<'de>>(value: D) -> Result<String, D::Error> {
    Ok(optional_text(value)?.unwrap_or_default())
}

fn parse_list(body: &str) -> Result<Vec<SearchResult>, ApiError> {
    Ok(into_results(serde_json::from_str(body).map_err(|e| ApiError::Parse(e.to_string()))?))
}

/// An unknown id is answered with id 0.
fn parse_info(body: &str) -> Result<Option<SearchResult>, ApiError> {
    let row: Torrent = serde_json::from_str(body).map_err(|e| ApiError::Parse(e.to_string()))?;
    Ok(into_results(vec![row]).pop())
}

/// Convert apibay rows, dropping the single id=0 sentinel row it returns when
/// there are no matches.
fn into_results(torrents: Vec<Torrent>) -> Vec<SearchResult> {
    if torrents.len() == 1 && torrents[0].id == "0" {
        return Vec::new();
    }
    torrents.into_iter().map(to_result).collect()
}

fn to_result(t: Torrent) -> SearchResult {
    let (category, adult) = category_from_code(&t.category);
    SearchResult {
        source: "tpb".into(),
        category,
        adult,
        size: t.size.parse().unwrap_or(0),
        seeders: t.seeders.parse().unwrap_or(0),
        leechers: t.leechers.parse().unwrap_or(0),
        added: t.added.parse().ok(),
        num_files: t.num_files.and_then(|n| n.parse().ok()),
        download_count: t.download_count.and_then(|n| n.parse().ok()),
        uploader: Some(t.username).filter(|u| !u.is_empty()),
        status: Some(t.status).filter(|s| !s.is_empty()),
        descr: t.descr.filter(|d| !d.trim().is_empty()),
        id: t.id,
        name: t.name,
        info_hash: t.info_hash,
        magnet: None,
    }
}

/// apibay category codes group by their leading digit (1xx audio, 2xx video…).
/// The whole 5xx range is adult.
fn category_from_code(code: &str) -> (SourceCategory, bool) {
    let category = match code.chars().next() {
        Some('1') => SourceCategory::Audio,
        Some('2') => SourceCategory::Video,
        Some('3') => SourceCategory::Applications,
        Some('4') => SourceCategory::Games,
        Some('5') => return (SourceCategory::Other, true),
        _ => SourceCategory::Other,
    };
    (category, false)
}

/// The code range to browse. `Other` is 6xx, which has no adult listings.
fn category_code(category: SourceCategory) -> u32 {
    match category {
        SourceCategory::Audio => 100,
        SourceCategory::Video => 200,
        SourceCategory::Applications => 300,
        SourceCategory::Games => 400,
        SourceCategory::Other => 600,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn torrent(id: &str, category: &str) -> Torrent {
        Torrent {
            added: "1613347200".into(),
            category: category.into(),
            descr: None,
            download_count: Some("42".into()),
            id: id.into(),
            info_hash: "0123456789ABCDEF0123456789ABCDEF01234567".into(),
            leechers: "1".into(),
            name: "Ubuntu".into(),
            num_files: Some("3".into()),
            seeders: "10".into(),
            size: "1024".into(),
            status: "vip".into(),
            username: "tester".into(),
        }
    }

    #[test]
    fn category_codes_map_by_leading_digit() {
        assert_eq!(category_from_code("101"), (SourceCategory::Audio, false));
        assert_eq!(category_from_code("207"), (SourceCategory::Video, false));
        assert_eq!(category_from_code("399"), (SourceCategory::Applications, false));
        assert_eq!(category_from_code("400"), (SourceCategory::Games, false));
        for code in 500..600 {
            assert_eq!(category_from_code(&code.to_string()), (SourceCategory::Other, true));
        }
        assert_eq!(category_from_code("605"), (SourceCategory::Other, false));
        assert_eq!(category_from_code(""), (SourceCategory::Other, false));
    }

    #[test]
    fn converts_apibay_rows() {
        let r = into_results(vec![torrent("7", "207")]).remove(0);
        assert_eq!(r.source, "tpb");
        assert_eq!(r.id, "7");
        assert_eq!(r.size, 1024);
        assert_eq!(r.seeders, 10);
        assert_eq!(r.leechers, 1);
        assert_eq!(r.added, Some(1613347200));
        assert_eq!(r.category, SourceCategory::Video);
        assert_eq!(r.num_files, Some(3));
        assert_eq!(r.download_count, Some(42));
        assert_eq!(r.uploader.as_deref(), Some("tester"));
        assert!(r.magnet().starts_with("magnet:?xt=urn:btih:0123456789ABCDEF"));
    }

    #[test]
    fn drops_no_results_sentinel() {
        assert!(into_results(vec![torrent("0", "0")]).is_empty());
    }

    #[test]
    fn reads_a_search_response() {
        let results = parse_list(include_str!("fixtures/tpb.json")).unwrap();
        let seen: Vec<_> = results.iter().map(|r| (r.id.as_str(), r.category, r.adult)).collect();
        assert_eq!(
            seen,
            [
                ("1001", SourceCategory::Applications, false),
                ("1002", SourceCategory::Other, true),
                ("1003", SourceCategory::Other, true),
                ("1004", SourceCategory::Other, false),
            ]
        );
    }

    #[test]
    fn reads_a_details_response() {
        // Unlike the list, this one has real numbers.
        let r = parse_info(include_str!("fixtures/tpb_info.json")).unwrap().unwrap();
        assert_eq!((r.id.as_str(), r.size, r.seeders), ("1001", 5_000_000_000, 12));
        assert_eq!(r.category, SourceCategory::Applications);
        assert_eq!(r.num_files, Some(1));
        assert_eq!(r.descr.as_deref(), Some("An example Linux image."));
    }

    #[test]
    fn an_unknown_id_has_no_details() {
        let zero = "0".repeat(40);
        let body = format!(r#"{{"id":0,"name":"Torrent does not exist.","info_hash":"{zero}"}}"#);
        assert_eq!(parse_info(&body).unwrap(), None);
        assert!(matches!(parse_info("<html>"), Err(ApiError::Parse(_))));
    }

    #[test]
    fn browsing_other_asks_for_the_general_code_range() {
        assert_eq!(category_code(SourceCategory::Other), 600);
        let codes: Vec<_> = [
            SourceCategory::Audio,
            SourceCategory::Video,
            SourceCategory::Applications,
            SourceCategory::Games,
        ]
        .map(category_code)
        .into();
        assert_eq!(codes, [100, 200, 300, 400]);
    }
}
