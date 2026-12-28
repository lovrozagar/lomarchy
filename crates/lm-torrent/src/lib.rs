//! `lm torrent`: search, download and play torrents, as commands and as a TUI.
//! Based on a program by another author; see `LICENSE-piratebay`.

mod commands;
mod download;
mod format;
mod magnet;
mod order;
mod play;
mod scrape;
mod seen;
mod settings;
mod sources;
mod target;
mod tui;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Arg, ArgMatches, Command, builder::PossibleValuesParser, value_parser};
use lm_core::{
    Ctx, Def, Exit, Failure, Section,
    config::{TorrentCategory, TorrentSort, TorrentSource},
};

use commands::{Query, View};

pub fn commands() -> Vec<Def> {
    vec![Def { section: Section::Tools, build, run }]
}

/// Where this command keeps its own files.
fn state(ctx: &Ctx) -> PathBuf {
    ctx.paths.state().join("torrent")
}

fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("cannot start the async runtime")
}

fn words<T: Copy>(all: &[T], word: fn(T) -> String) -> PossibleValuesParser {
    PossibleValuesParser::new(all.iter().map(|value| word(*value)).collect::<Vec<_>>())
}

fn build() -> Command {
    let source = || {
        Arg::new("source")
            .long("source")
            .value_name("source")
            .value_parser(words(TorrentSource::ALL, TorrentSource::word))
            .help("Ask only this source")
    };
    let sort = || {
        Arg::new("sort")
            .long("sort")
            .value_name("order")
            .value_parser(words(TorrentSort::ALL, TorrentSort::word))
            .help("Order of the results, best first")
    };
    let limit = |help: &'static str| {
        Arg::new("limit")
            .long("limit")
            .value_name("number")
            .value_parser(value_parser!(u32).range(1..))
            .help(help)
    };
    let id = || {
        Arg::new("id").required(true).value_name("id").help("An id from a result list, or an info hash")
    };
    let target = || {
        Arg::new("target")
            .required(true)
            .value_name("id|magnet|file")
            .help("An id from a result list, a magnet link or a .torrent file")
    };
    let categories: Vec<_> =
        TorrentCategory::ALL.iter().copied().filter(|c| *c != TorrentCategory::All).collect();
    Command::new("torrent")
        .about("Search, download and play torrents")
        .after_help(
            "Without a command it opens the interactive view; press ? there for its keys.\n\n\
             Examples:\n  lm torrent\n  lm torrent search \"linux iso\" --category apps\n  \
             lm torrent download 1234567 --output ~/Downloads",
        )
        .subcommand(
            Command::new("search")
                .about("Search by name")
                .arg(Arg::new("query").required(true).num_args(1..).help("Words to search for"))
                .arg(
                    Arg::new("category")
                        .long("category")
                        .value_name("category")
                        .value_parser(words(TorrentCategory::ALL, TorrentCategory::word))
                        .help("Show only this category"),
                )
                .arg(source())
                .arg(sort())
                .arg(limit("Show at most this many results"))
                .after_help("Example:\n  lm torrent search linux iso --sort size --limit 10"),
        )
        .subcommand(
            Command::new("browse")
                .about("List the newest torrents in a category")
                .arg(
                    Arg::new("category")
                        .required(true)
                        .value_parser(words(&categories, TorrentCategory::word))
                        .help("The category"),
                )
                .arg(source())
                .arg(sort())
                .arg(limit("Show only this many of the newest"))
                .after_help("Example:\n  lm torrent browse apps --source nyaa --limit 10"),
        )
        .subcommand(
            Command::new("info")
                .about("Show details and the magnet link")
                .arg(id())
                .after_help("Example:\n  lm torrent info 1234567"),
        )
        .subcommand(
            Command::new("magnet")
                .about("Print only the magnet link")
                .arg(id())
                .after_help("Example:\n  lm torrent magnet 1234567"),
        )
        .subcommand(
            Command::new("download")
                .about("Download and show the progress")
                .arg(target())
                .arg(
                    Arg::new("output")
                        .long("output")
                        .short('o')
                        .value_name("folder")
                        .help("Where to put the files instead of torrent.downloadDir"),
                )
                .after_help("Example:\n  lm torrent download example.torrent --output ~/Downloads"),
        )
        .subcommand(
            Command::new("play")
                .about("Play the largest file while it downloads")
                .arg(target())
                .after_help(
                    "The player is torrent.player, which must read the file from standard input.\n\n\
                     Example:\n  lm torrent play 1234567",
                ),
        )
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let config = settings::load(ctx)?;
    let Some((name, args)) = matches.subcommand() else {
        if ctx.ui.is_json() {
            return Err(Failure::usage("--json needs a command, such as lm torrent search"));
        }
        return tui::run(ctx, &config);
    };
    let text = |key: &str| args.get_one::<String>(key).map_or("", String::as_str);
    match name {
        "search" | "browse" => {
            let view = View {
                sort: chosen(args, "sort")?.unwrap_or(config.sort),
                hide_dead: config.hide_dead,
                live_counts: config.live_counts,
                limit: args.get_one::<u32>("limit").map(|limit| *limit as usize),
            };
            let only = chosen::<TorrentSource>(args, "source")?.map(|source| vec![source]);
            let sources = sources(ctx, &only.unwrap_or(config.sources))?;
            let category = chosen(args, "category")?.unwrap_or(TorrentCategory::All);
            let query = if name == "search" {
                let words: Vec<_> = args.get_many::<String>("query").into_iter().flatten().collect();
                let words = words.iter().map(|w| w.trim()).collect::<Vec<_>>().join(" ");
                Query::Search(words, category)
            } else {
                Query::Browse(category)
            };
            commands::list(ctx, &sources, &query, &view)
        }
        "info" => {
            commands::info(ctx, &sources(ctx, &[TorrentSource::Tpb])?, text("id"), config.live_counts)
        }
        "magnet" => commands::magnet(ctx, &sources(ctx, &[TorrentSource::Tpb])?, text("id")),
        "download" => {
            let output = args.get_one::<String>("output");
            let folder = output
                .map_or_else(|| ctx.paths.expand(&config.download_dir), |path| target::local(ctx, path));
            let input = commands::input(ctx, &sources(ctx, &[TorrentSource::Tpb])?, text("target"))?;
            download::run(ctx, input, &folder)
        }
        _ => {
            let input = commands::input(ctx, &sources(ctx, &[TorrentSource::Tpb])?, text("target"))?;
            play::run(ctx, input, &config.player)
        }
    }
}

fn sources(ctx: &Ctx, ids: &[TorrentSource]) -> Result<Vec<std::sync::Arc<dyn sources::Source>>> {
    Ok(sources::pick(ids, ctx.env("LM_BITSEARCH_API_KEY"))?)
}

/// An option whose words clap already checked.
fn chosen<T: std::str::FromStr<Err: std::fmt::Display>>(
    args: &ArgMatches,
    key: &str,
) -> Result<Option<T>> {
    let word = args.get_one::<String>(key);
    word.map(|word| word.parse().map_err(|error: T::Err| Failure::usage(error.to_string()))).transpose()
}

#[cfg(test)]
mod tests;
