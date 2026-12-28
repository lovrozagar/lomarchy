use async_trait::async_trait;
use chrono::DateTime;
use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use urlencoding::encode;

use super::{ApiError, SearchResult, Source, SourceCategory, check_status, is_adult_label};

const BASE_URL: &str = "https://bitsearch.eu";

/// Results requested per call (the API allows up to 100).
const LIMIT: u32 = 50;

/// Bitsearch, via its JSON API. Anonymous use is limited to 200 requests a day
/// per IP; the key of a free account allows 1,000.
pub struct BitsearchSource {
    client: Client,
    api_key: Option<String>,
}

impl BitsearchSource {
    pub fn new(client: Client, api_key: Option<&str>) -> Self {
        let api_key = api_key.map(str::trim).filter(|key| !key.is_empty()).map(str::to_owned);
        Self { client, api_key }
    }

    fn request(&self, params: &str) -> reqwest::RequestBuilder {
        let req = self.client.get(format!("{BASE_URL}/api/v1/search?limit={LIMIT}&{params}"));
        match &self.api_key {
            Some(key) => req.header("x-api-key", key),
            None => req,
        }
    }

    async fn fetch(&self, params: &str) -> Result<Vec<SearchResult>, ApiError> {
        parse_response(&check_status(self.request(params).send().await?)?.text().await?)
    }
}

#[async_trait]
impl Source for BitsearchSource {
    fn id(&self) -> &'static str {
        "bitsearch"
    }

    fn name(&self) -> &'static str {
        "Bitsearch"
    }

    async fn search(&self, query: &str) -> Result<Vec<SearchResult>, ApiError> {
        self.fetch(&format!("q={}&sort=seeders", encode(query))).await
    }

    async fn browse(&self, category: SourceCategory) -> Result<Vec<SearchResult>, ApiError> {
        // `q` is mandatory; `*` matches everything.
        self.fetch(&format!("q=*&category={}&sort=date", category_id(category))).await
    }
}

/// The category to browse. `Other` is id 1, which leaves out adult listings (10).
fn category_id(category: SourceCategory) -> u32 {
    match category {
        SourceCategory::Other => 1,
        SourceCategory::Video => 2,
        SourceCategory::Applications => 5,
        SourceCategory::Games => 6,
        SourceCategory::Audio => 7,
    }
}

#[derive(Deserialize)]
struct Response {
    success: bool,
    #[serde(default)]
    results: Vec<Torrent>,
    message: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Torrent {
    id: String,
    infohash: String,
    title: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    seeders: u32,
    #[serde(default)]
    leechers: u32,
    #[serde(default)]
    downloads: Option<u32>,
    /// A numeric id in practice, but documented as a name.
    #[serde(default)]
    category: Value,
    #[serde(default)]
    verified: bool,
    created_at: Option<String>,
}

fn parse_response(body: &str) -> Result<Vec<SearchResult>, ApiError> {
    let res: Response = serde_json::from_str(body).map_err(|e| ApiError::Parse(e.to_string()))?;
    if !res.success {
        return Err(ApiError::Parse(res.message.unwrap_or_else(|| "request failed".into())));
    }
    Ok(res.results.into_iter().map(to_result).collect())
}

fn to_result(t: Torrent) -> SearchResult {
    let (category, adult) = category_from(&t.category);
    SearchResult {
        source: "bitsearch".into(),
        id: t.id,
        name: t.title,
        info_hash: t.infohash,
        size: t.size,
        seeders: t.seeders,
        leechers: t.leechers,
        added: t.created_at.and_then(|d| DateTime::parse_from_rfc3339(&d).ok()).map(|d| d.timestamp()),
        category,
        adult,
        uploader: None,
        num_files: None,
        download_count: t.downloads,
        status: t.verified.then(|| "verified".to_string()),
        descr: None,
        magnet: None,
    }
}

/// Category ids: 1 Other, 2 Movies, 3 TV, 4 Anime, 5 Software, 6 Games,
/// 7 Music, 8 AudioBook, 9 Ebook/Course, 10 adult.
fn category_from(v: &Value) -> (SourceCategory, bool) {
    let id = match v {
        Value::Number(n) => n.as_u64().unwrap_or(1),
        Value::String(s) => match s.as_str() {
            "Movies" | "TV" | "Anime" => 2,
            "Software" | "Softwares" => 5,
            "Games" => 6,
            "Music" => 7,
            label if is_adult_label(label) => 10,
            _ => 1,
        },
        _ => 1,
    };
    let category = match id {
        2..=4 => SourceCategory::Video,
        5 => SourceCategory::Applications,
        6 => SourceCategory::Games,
        7 => SourceCategory::Audio,
        _ => SourceCategory::Other,
    };
    (category, id == 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_search_response() {
        let results = parse_response(include_str!("fixtures/bitsearch.json")).unwrap();
        assert_eq!(results.len(), 2);
        let r = &results[0];
        assert_eq!(r.source, "bitsearch");
        assert_eq!(r.id, "68131baea48761f7a5a37bd9");
        assert_eq!(r.name, "ubuntu-24.04.2-desktop-amd64.iso");
        assert_eq!(r.info_hash, "611F70899D4E1D6A9C39CFC925F103DFEF630328");
        assert_eq!(r.size, 6343219200);
        assert_eq!(r.seeders, 165);
        assert_eq!(r.leechers, 311);
        assert_eq!(r.category, SourceCategory::Applications);
        assert_eq!(r.status, None);
    }

    #[test]
    fn reads_created_at_and_verified() {
        let body = r#"{"success":true,"results":[{"id":"x","infohash":"H","title":"T",
            "category":"Games","verified":true,"createdAt":"2024-01-15T10:30:00Z"}]}"#;
        let r = &parse_response(body).unwrap()[0];
        assert_eq!(r.added, Some(1705314600));
        assert_eq!(r.category, SourceCategory::Games);
        assert_eq!(r.status.as_deref(), Some("verified"));
    }

    #[test]
    fn surfaces_api_errors() {
        let body = r#"{"success":false,"error":"Missing query parameter","message":"q is required"}"#;
        let err = parse_response(body).unwrap_err();
        assert!(matches!(err, ApiError::Parse(m) if m == "q is required"));
    }

    #[test]
    fn maps_categories() {
        assert_eq!(category_from(&Value::from(3)), (SourceCategory::Video, false));
        assert_eq!(category_from(&Value::from(10)), (SourceCategory::Other, true));
        assert_eq!(category_from(&Value::from(9)), (SourceCategory::Other, false));
        assert_eq!(category_from(&Value::from("Music")), (SourceCategory::Audio, false));
        assert_eq!(category_from(&Value::Null), (SourceCategory::Other, false));
    }

    #[test]
    fn adult_listings_are_other() {
        let results = parse_response(include_str!("fixtures/bitsearch_adult.json")).unwrap();
        assert_eq!(results.len(), 2, "one with an id, one with a name");
        for r in results {
            assert_eq!((r.category, r.adult), (SourceCategory::Other, true));
        }
    }

    #[test]
    fn browsing_other_asks_for_the_general_category() {
        assert_eq!(category_id(SourceCategory::Other), 1);
    }

    #[test]
    fn the_key_is_sent_only_when_there_is_one() {
        let header = |key| {
            let source = BitsearchSource::new(Client::new(), key);
            let req = source.request("q=x").build().unwrap();
            req.headers().get("x-api-key").map(|v| v.to_str().unwrap().to_owned())
        };
        assert_eq!(header(Some("example-key ")), Some("example-key".into()));
        assert_eq!(header(Some(" ")), None);
        assert_eq!(header(None), None);
    }
}
