//! What a command acts on: an id from a list, a magnet link or a file.

use std::{path::PathBuf, sync::Arc};

use anyhow::{Context, Result, bail};
use lm_core::{Ctx, Failure, config::TorrentSource};

use crate::{
    magnet::magnet_for,
    scrape::decode_info_hash,
    seen,
    sources::{ApiError, SearchResult, Source},
};

#[derive(Debug, PartialEq)]
pub enum Target {
    Magnet(String),
    File(PathBuf),
    Id(Id),
}

#[derive(Debug, PartialEq)]
pub enum Id {
    /// A number: the only source that can look one up is `tpb`.
    Tpb(String),
    /// An info hash, 40 hexadecimal digits.
    Hash(String),
    /// `source:id`, for the other sources.
    Other(String),
}

impl Id {
    pub fn parse(text: &str) -> Result<Self> {
        let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if decode_info_hash(text).is_some() {
            return Ok(Self::Hash(text.to_owned()));
        }
        if number(text) {
            return Ok(Self::Tpb(text.to_owned()));
        }
        if let Some((source, id)) = text.split_once(':') {
            match source.parse::<TorrentSource>() {
                Ok(TorrentSource::Tpb) if number(id) => return Ok(Self::Tpb(id.to_owned())),
                Ok(TorrentSource::Torrentdownload) if decode_info_hash(id).is_some() => {
                    return Ok(Self::Hash(id.to_owned()));
                }
                Ok(TorrentSource::Tpb | TorrentSource::Torrentdownload) | Err(_) => {}
                Ok(_) if !id.is_empty() => return Ok(Self::Other(text.to_owned())),
                Ok(_) => {}
            }
        }
        Err(Failure::usage(format!("`{text}` is not an id; use the id column of lm torrent search")))
    }

    fn text(&self) -> &str {
        match self {
            Self::Tpb(text) | Self::Hash(text) | Self::Other(text) => text,
        }
    }
}

impl Target {
    pub fn parse(ctx: &Ctx, text: &str) -> Result<Self> {
        if text.starts_with("magnet:") {
            if !text.contains("xt=urn:btih:") {
                return Err(Failure::usage("this magnet link has no BitTorrent info hash"));
            }
            return Ok(Self::Magnet(text.to_owned()));
        }
        if let Ok(id) = Id::parse(text) {
            return Ok(Self::Id(id));
        }
        let path = local(ctx, text);
        if path.is_file() {
            return Ok(Self::File(path));
        }
        if text.ends_with(".torrent") && !text.contains("://") {
            bail!("{} does not exist", ctx.paths.tilde(&path));
        }
        Err(Failure::usage(format!("`{text}` is not an id, a magnet link or a torrent file")))
    }
}

/// A path typed on the command line: `~` is the home folder, and relative paths
/// start at the current folder.
pub fn local(ctx: &Ctx, text: &str) -> PathBuf {
    if text == "~" || text.starts_with("~/") { ctx.paths.expand(text) } else { PathBuf::from(text) }
}

/// Details of a torrent. `fresh` asks the source again even if the result is
/// remembered, and uses the remembered one when the source does not answer.
pub async fn details(
    ctx: &Ctx,
    sources: &[Arc<dyn Source>],
    id: &Id,
    fresh: bool,
) -> Result<SearchResult> {
    let known = seen::find(ctx, id.text());
    if !fresh && let Some(known) = known {
        return Ok(known);
    }
    if let Id::Tpb(number) = id
        && let Some(source) = sources.iter().find(|source| source.id() == "tpb")
    {
        return match (source.lookup(number).await, known) {
            (Ok(Some(result)), _) => Ok(result),
            (Ok(None), _) => bail!("there is no torrent with id {number}"),
            (Err(error), Some(known)) => {
                ctx.ui.warn(format!("showing the last known details: {error}"));
                Ok(known)
            }
            (Err(error), None) => {
                Err::<_, ApiError>(error).with_context(|| format!("cannot look up {number}"))
            }
        };
    }
    known.with_context(|| format!("{} is not in a recent search; search for it first", id.text()))
}

/// The magnet link of a torrent. An info hash is enough to build one.
pub async fn magnet(ctx: &Ctx, sources: &[Arc<dyn Source>], id: &Id) -> Result<String> {
    if let Id::Hash(hash) = id
        && seen::find(ctx, hash).is_none()
    {
        return Ok(magnet_for(&hash.to_lowercase(), hash));
    }
    Ok(details(ctx, sources, id, false).await?.magnet())
}

#[cfg(test)]
mod tests {
    use lm_core::{failure, testkit::Sandbox};

    use super::*;

    const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn tells_ids_links_and_files_apart() {
        let sandbox = Sandbox::new();
        let ctx = sandbox.ctx();
        let file = sandbox.write("home/example.torrent", "x");
        let parse = |text: &str| Target::parse(&ctx, text).unwrap();
        assert_eq!(parse("42"), Target::Id(Id::Tpb("42".into())));
        assert_eq!(parse("tpb:42"), Target::Id(Id::Tpb("42".into())));
        assert_eq!(parse("nyaa:42"), Target::Id(Id::Other("nyaa:42".into())));
        assert_eq!(parse(HASH), Target::Id(Id::Hash(HASH.into())));
        assert_eq!(parse(&format!("torrentdownload:{HASH}")), Target::Id(Id::Hash(HASH.into())));
        let link = format!("magnet:?xt=urn:btih:{HASH}");
        assert_eq!(parse(&link), Target::Magnet(link.clone()));
        assert_eq!(parse("~/example.torrent"), Target::File(file.clone()));
        assert_eq!(parse(&file.display().to_string()), Target::File(file));
    }

    #[test]
    fn refuses_anything_else() {
        let sandbox = Sandbox::new();
        let ctx = sandbox.ctx();
        for text in [
            "",
            "ubuntu",
            "magnet:?dn=x",
            "https://example.com/a.torrent",
            "other:4",
            "tpb:4&x=1",
            "nyaa:",
            "~",
        ] {
            let error = Target::parse(&ctx, text).unwrap_err();
            assert_eq!(failure::code(&error), failure::USAGE, "{text}: {error}");
        }
        let error = Target::parse(&ctx, "~/missing.torrent").unwrap_err();
        assert_eq!(error.to_string(), "~/missing.torrent does not exist");
        assert_eq!(failure::code(&error), 1);
    }
}
