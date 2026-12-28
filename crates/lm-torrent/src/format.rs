use chrono::{DateTime, Utc};
use lm_core::{Ctx, Size};
use owo_colors::OwoColorize;
use serde::Serialize;
use tabled::Style;
use tabled::builder::Builder;

use crate::sources::{SearchResult, SourceCategory};

/// A result as printed with `--json`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing<'a> {
    id: String,
    source: &'a str,
    name: &'a str,
    category: SourceCategory,
    size: u64,
    seeders: u32,
    leechers: u32,
    /// Whether a tracker confirmed the two counts.
    live: bool,
    added: Option<String>,
    uploader: Option<&'a str>,
    status: Option<&'a str>,
    files: Option<u32>,
    downloads: Option<u32>,
    info_hash: &'a str,
    magnet: String,
    description: Option<&'a str>,
}

impl<'a> Listing<'a> {
    pub fn new(r: &'a SearchResult, live: bool) -> Self {
        Self {
            id: r.handle(),
            source: &r.source,
            name: &r.name,
            category: r.category,
            size: r.size,
            seeders: r.seeders,
            leechers: r.leechers,
            live,
            added: r.added.and_then(time).map(|t| t.format("%Y-%m-%dT%H:%M:%SZ").to_string()),
            uploader: r.uploader.as_deref(),
            status: r.status.as_deref(),
            files: r.num_files,
            downloads: r.download_count,
            info_hash: &r.info_hash,
            magnet: r.magnet(),
            description: r.descr.as_deref(),
        }
    }
}

pub fn table(results: &[SearchResult]) -> String {
    let mut builder = Builder::default();
    builder.set_columns([
        "source", "added", "id", "leechers", "name", "seeders", "size", "status", "username",
    ]);
    for r in results {
        builder.add_record([
            r.source.clone(),
            date(r.added),
            r.handle(),
            r.leechers.to_string(),
            clean(&r.name),
            r.seeders.to_string(),
            size(r.size),
            r.status.as_deref().map(clean).unwrap_or_default(),
            r.uploader.as_deref().map(clean).unwrap_or_default(),
        ]);
    }
    format!("\n{}", builder.build().with(Style::psql()))
}

pub fn details(ctx: &Ctx, r: &SearchResult) -> String {
    let color = !ctx.ui.bold("").is_empty();
    let label = |text: &str| if color { text.yellow().to_string() } else { text.to_owned() };
    let magnet = if color { r.magnet().green().to_string() } else { r.magnet() };

    let mut builder = Builder::default();
    builder.add_record([label("info_hash:"), r.info_hash.clone()]);
    builder.add_record([label("name:"), clean(&r.name)]);
    builder.add_record([label("source:"), r.source.clone()]);
    builder.add_record([label("category:"), r.category.label().1.to_owned()]);
    builder.add_record([label("size:"), size(r.size)]);
    builder.add_record([label("seeders:"), r.seeders.to_string()]);
    builder.add_record([label("leechers:"), r.leechers.to_string()]);
    builder.add_record([label("added_at:"), date(r.added)]);

    let mut text =
        format!("\n{}\n\n {} {magnet}", builder.build().with(Style::blank()), label("magnet_link:"));
    if let Some(descr) = &r.descr {
        let lines: Vec<_> = descr.lines().map(clean).collect();
        text.push_str(&format!("\n\n{}", lines.join("\n")));
    }
    text
}

pub fn size(bytes: u64) -> String {
    Size(bytes).to_string()
}

/// Text from a site without control characters, which could drive the terminal.
pub fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

fn time(timestamp: i64) -> Option<DateTime<Utc>> {
    DateTime::from_timestamp(timestamp, 0)
}

fn date(timestamp: Option<i64>) -> String {
    timestamp.and_then(time).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_default()
}
