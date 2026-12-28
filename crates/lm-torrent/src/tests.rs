//! The commands as a user runs them, without the network: sources are faked,
//! and torrents are made from local files.

use std::{fs, sync::Arc};

use async_trait::async_trait;
use lm_core::{
    cli,
    config::{TorrentCategory, TorrentSort},
    failure,
    testkit::Sandbox,
};

use crate::{
    commands::{self, Query, View},
    seen,
    sources::{ApiError, SearchResult, Source, SourceCategory},
};

pub const HASH: &str = "0123456789abcdef0123456789abcdef01234567";

pub fn result(source: &str, id: &str, name: &str) -> SearchResult {
    SearchResult {
        source: source.into(),
        id: id.into(),
        name: name.into(),
        info_hash: format!("{id:0>40}"),
        size: 1000,
        seeders: 1,
        leechers: 2,
        added: Some(1613347200),
        category: SourceCategory::Video,
        adult: false,
        uploader: None,
        num_files: None,
        download_count: None,
        status: None,
        descr: None,
        magnet: None,
    }
}

/// Answers with fixed results; `None` stands for a source that is down.
struct Fake(&'static str, Option<Vec<SearchResult>>);

#[async_trait]
impl Source for Fake {
    fn id(&self) -> &'static str {
        self.0
    }
    fn name(&self) -> &'static str {
        self.0
    }
    async fn search(&self, _query: &str) -> Result<Vec<SearchResult>, ApiError> {
        self.1.clone().ok_or(ApiError::RateLimited)
    }
    async fn browse(&self, category: SourceCategory) -> Result<Vec<SearchResult>, ApiError> {
        if self.0 == "torrentdownload" {
            return Err(ApiError::Unsupported);
        }
        let mut results = self.search("").await?;
        results.retain(|r| r.category == category);
        Ok(results)
    }
    async fn lookup(&self, id: &str) -> Result<Option<SearchResult>, ApiError> {
        Ok(self.search("").await?.into_iter().find(|r| r.id == id))
    }
}

pub fn fake(source: &'static str, results: Vec<SearchResult>) -> Arc<dyn Source> {
    Arc::new(Fake(source, Some(results)))
}

fn down(source: &'static str) -> Arc<dyn Source> {
    Arc::new(Fake(source, None))
}

fn view(sort: TorrentSort) -> View {
    View { sort, hide_dead: false, live_counts: false, limit: None }
}

fn samples() -> Vec<SearchResult> {
    let make = |id: &str, seeders, size, added, category| SearchResult {
        seeders,
        size,
        added: Some(added),
        category,
        ..result("tpb", id, &format!("Example {id}"))
    };
    vec![
        make("1", 5, 300, 10, SourceCategory::Video),
        make("2", 0, 900, 40, SourceCategory::Video),
        make("3", 9, 100, 20, SourceCategory::Applications),
        make("4", 7, 200, 30, SourceCategory::Video),
    ]
}

/// The ids a list command showed, which are also the ones it remembered.
fn shown(sandbox: &Sandbox, query: Query, view: View) -> Vec<String> {
    let ctx = sandbox.ctx();
    let _ = fs::remove_file(ctx.paths.state().join("torrent/results.json"));
    commands::list(&ctx, &[fake("tpb", samples())], &query, &view).unwrap();
    seen::load(&ctx).iter().map(|r| r.handle()).collect()
}

fn search(category: TorrentCategory) -> Query {
    Query::Search("example".into(), category)
}

/// The exit code of a command, also if clap refuses it.
fn lm(sandbox: &Sandbox, args: &[&str]) -> u8 {
    let defs = crate::commands();
    let words = std::iter::once("lm").chain(args.iter().copied());
    match cli::app(&defs).try_get_matches_from(words) {
        Ok(_) => sandbox.lm(&defs, args),
        Err(error) => error.exit_code() as u8,
    }
}

/// A torrent of a local folder with two files, and the folder it came from.
pub fn torrent(sandbox: &Sandbox) -> String {
    sandbox.write("made/example/large.bin", &"large ".repeat(20_000));
    let source = sandbox.write("made/example/small.txt", "small");
    let options =
        librqbit::CreateTorrentOptions { name: Some("example"), piece_length: Some(16 * 1024) };
    let made = crate::runtime()
        .unwrap()
        .block_on(librqbit::create_torrent(source.parent().unwrap(), options))
        .unwrap();
    let path = sandbox.dir().join("example.torrent");
    fs::write(&path, made.as_bytes().unwrap()).unwrap();
    path.display().to_string()
}

pub fn copy_all(sandbox: &Sandbox, to: &str) {
    for name in ["large.bin", "small.txt"] {
        sandbox.write(&format!("{to}/{name}"), &sandbox.read(&format!("made/example/{name}")));
    }
}

#[test]
fn the_definition_is_valid_and_explains_everything() {
    let defs = crate::commands();
    assert_eq!(defs.len(), 1);
    cli::app(&defs).debug_assert();
    let torrent = (defs[0].build)();
    assert_eq!(torrent.get_name(), "torrent");
    let names: Vec<_> = torrent.get_subcommands().map(|c| c.get_name()).collect();
    assert_eq!(names, ["search", "browse", "info", "magnet", "download", "play"]);
    for command in torrent.get_subcommands() {
        assert!(command.get_about().is_some() && command.get_after_help().is_some());
        for arg in command.get_arguments() {
            assert!(arg.get_help().is_some(), "{} {}", command.get_name(), arg.get_id());
        }
    }
}

#[test]
fn nothing_mentions_an_adult_category_or_another_program() {
    let mut torrent = (crate::commands()[0].build)();
    let mut text = torrent.render_long_help().to_string();
    for command in torrent.get_subcommands_mut() {
        text.push_str(&command.render_long_help().to_string());
    }
    let text = text.to_lowercase();
    for word in ["pirate", "piracy", "xxx", "porn", "adult"] {
        assert!(!text.contains(word), "{word}");
    }
}

#[test]
fn unknown_words_are_usage_errors() {
    let sandbox = Sandbox::new();
    for args in [
        &["torrent", "search"][..],
        &["torrent", "search", "x", "--category", "porn"],
        &["torrent", "search", "x", "--category", "xxx"],
        &["torrent", "search", "x", "--source", "pirate"],
        &["torrent", "search", "x", "--sort", "name"],
        &["torrent", "search", "x", "--limit", "0"],
        &["torrent", "search", "  "],
        &["torrent", "browse"],
        &["torrent", "browse", "all"],
        &["torrent", "browse", "adult"],
        &["torrent", "info", "not-an-id"],
        &["torrent", "magnet", "magnet:?xt=urn:btih:x"],
        &["torrent", "download", "https://example.com/x.torrent"],
        &["torrent", "stream", "1"],
        &["--json", "torrent"],
    ] {
        assert_eq!(lm(&sandbox, args), failure::USAGE, "{args:?}");
    }
}

#[test]
fn the_interactive_view_needs_a_terminal() {
    assert_eq!(lm(&Sandbox::new(), &["torrent"]), failure::NEEDS_TERMINAL);
}

#[test]
fn an_invalid_config_stops_every_command() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "torrent": { "category": "xxx" } }"#);
    assert_eq!(lm(&sandbox, &["torrent", "magnet", HASH]), failure::USAGE);
}

#[test]
fn works_without_a_config_repo() {
    let sandbox = Sandbox::new();
    fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
    assert_eq!(lm(&sandbox, &["torrent", "magnet", HASH]), 0);
}

#[test]
fn search_sorts_filters_and_limits() {
    use TorrentCategory::{All, Apps, Video};
    let sandbox = Sandbox::new();
    let run = |query, view| shown(&sandbox, query, view);
    assert_eq!(run(search(All), view(TorrentSort::Seeders)), ["3", "4", "1", "2"]);
    assert_eq!(run(search(All), view(TorrentSort::Size)), ["2", "1", "4", "3"]);
    assert_eq!(run(search(All), view(TorrentSort::Date)), ["2", "4", "3", "1"]);
    assert_eq!(run(search(Video), view(TorrentSort::Seeders)), ["4", "1", "2"]);
    assert_eq!(run(search(Apps), view(TorrentSort::Seeders)), ["3"]);
    let limited = View { limit: Some(2), ..view(TorrentSort::Seeders) };
    assert_eq!(run(search(All), limited), ["3", "4"]);
    let alive = View { hide_dead: true, ..view(TorrentSort::Size) };
    assert_eq!(run(search(All), alive), ["1", "4", "3"]);
}

#[test]
fn browse_limits_to_the_newest_and_then_sorts() {
    let sandbox = Sandbox::new();
    let limited = View { limit: Some(2), ..view(TorrentSort::Seeders) };
    assert_eq!(shown(&sandbox, Query::Browse(TorrentCategory::Video), limited), ["4", "2"]);
}

#[test]
fn a_source_that_is_down_is_an_error_only_if_no_other_answers() {
    let sandbox = Sandbox::new();
    let ctx = sandbox.ctx();
    let run = |sources: &[Arc<dyn Source>]| {
        commands::list(&ctx, sources, &search(TorrentCategory::All), &view(TorrentSort::Date))
    };
    run(&[down("nyaa"), fake("tpb", samples())]).unwrap();
    assert!(run(&[down("nyaa")]).unwrap_err().to_string().contains("Rate limited"));
}

#[test]
fn browsing_a_source_without_categories_says_so() {
    let ctx = Sandbox::new().ctx();
    let query = Query::Browse(TorrentCategory::Other);
    let sources = [fake("torrentdownload", vec![])];
    let error = commands::list(&ctx, &sources, &query, &view(TorrentSort::Date)).unwrap_err();
    assert_eq!(error.to_string(), "torrentdownload has no category lists; use lm torrent search");
}

#[test]
fn a_dry_run_remembers_nothing() {
    let mut sandbox = Sandbox::new();
    sandbox.opts.dry_run = true;
    let ctx = sandbox.ctx();
    let query = search(TorrentCategory::All);
    commands::list(&ctx, &[fake("tpb", samples())], &query, &view(TorrentSort::Date)).unwrap();
    assert!(!ctx.paths.state().join("torrent").exists());
}

#[test]
fn json_has_the_fields_scripts_need() {
    let r = SearchResult {
        category: SourceCategory::Applications,
        uploader: Some("tester".into()),
        ..result("nyaa", "5", "Example \"quoted\"")
    };
    let value = serde_json::to_value(crate::format::Listing::new(&r, true)).unwrap();
    assert_eq!(value["id"], "nyaa:5");
    assert_eq!(value["name"], "Example \"quoted\"");
    assert_eq!(value["category"], "apps");
    assert_eq!(value["added"], "2021-02-15T00:00:00Z");
    assert_eq!(value["live"], true);
    assert_eq!(value["infoHash"], format!("{:0>40}", 5));
    assert!(value["magnet"].as_str().unwrap().starts_with("magnet:?xt=urn:btih:"));
    assert!(value.get("adult").is_none());
}

#[test]
fn text_from_a_site_cannot_drive_the_terminal() {
    let r = SearchResult {
        descr: Some("one\x1b[2J\ntwo".into()),
        ..result("tpb", "5", "bad\x1b]0;x\x07\nname")
    };
    let sandbox = Sandbox::new();
    let text = crate::format::table(std::slice::from_ref(&r));
    assert!(!text.contains('\x1b') && text.contains("bad]0;xname"), "{text}");
    let text = crate::format::details(&sandbox.ctx(), &r);
    assert!(!text.contains('\x1b') && text.contains("one[2J\ntwo"), "{text}");
}

#[test]
fn ids_from_a_search_work_for_every_source() {
    let sandbox = Sandbox::new();
    let ctx = sandbox.ctx();
    let link = format!("magnet:?xt=urn:btih:{HASH}&tr=example");
    let found = SearchResult { magnet: Some(link.clone()), ..result("nyaa", "77", "Example") };
    assert_eq!(lm(&sandbox, &["torrent", "magnet", "nyaa:77"]), 1, "not searched yet");
    let sources = [fake("nyaa", vec![found])];
    commands::list(&ctx, &sources, &search(TorrentCategory::All), &view(TorrentSort::Date)).unwrap();
    assert_eq!(lm(&sandbox, &["torrent", "magnet", "nyaa:77"]), 0);
    assert_eq!(lm(&sandbox, &["--json", "torrent", "magnet", "nyaa:77"]), 0);

    let id = crate::target::Id::parse("nyaa:77").unwrap();
    let magnet = crate::runtime().unwrap().block_on(crate::target::magnet(&ctx, &[], &id));
    assert_eq!(magnet.unwrap(), link);
}

#[test]
fn info_asks_again_and_falls_back_to_the_last_answer() {
    let sandbox = Sandbox::new();
    let ctx = sandbox.ctx();
    let details = |sources: &[Arc<dyn Source>], id: &str| {
        let id = crate::target::Id::parse(id).unwrap();
        crate::runtime().unwrap().block_on(crate::target::details(&ctx, sources, &id, true))
    };
    seen::save(&ctx, &[result("tpb", "1", "Old name")]).unwrap();
    assert_eq!(details(&[fake("tpb", samples())], "1").unwrap().name, "Example 1");
    assert_eq!(details(&[down("tpb")], "1").unwrap().name, "Old name");
    let missing = details(&[fake("tpb", samples())], "99").unwrap_err();
    assert_eq!(missing.to_string(), "there is no torrent with id 99");
    assert!(format!("{:#}", details(&[down("tpb")], "99").unwrap_err()).contains("Rate limited"));
    commands::info(&ctx, &[fake("tpb", samples())], "1", false).unwrap();
}

#[test]
fn remembered_results_are_private_newest_first_and_survive_damage() {
    use std::os::unix::fs::PermissionsExt;
    let sandbox = Sandbox::new();
    let ctx = sandbox.ctx();
    seen::save(&ctx, &[result("tpb", "1", "a"), result("tpb", "2", "b")]).unwrap();
    seen::save(&ctx, &[result("tpb", "2", "new")]).unwrap();
    let names: Vec<_> = seen::load(&ctx).into_iter().map(|r| r.name).collect();
    assert_eq!(names, ["new", "a"]);
    let path = ctx.paths.state().join("torrent/results.json");
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    fs::write(&path, "{ broken").unwrap();
    assert!(seen::load(&ctx).is_empty());
    seen::save(&ctx, &[result("tpb", "3", "c")]).unwrap();
    assert_eq!(seen::load(&ctx).len(), 1);
}

#[test]
fn a_download_asks_before_it_overwrites() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    copy_all(&sandbox, "home/Downloads/example");
    let damaged = sandbox.write("home/Downloads/example/small.txt", "SMALL");
    assert_eq!(lm(&sandbox, &["torrent", "download", &file]), failure::NEEDS_TERMINAL);
    assert_eq!(fs::read_to_string(damaged).unwrap(), "SMALL", "unchanged without an answer");
}

#[test]
fn a_complete_download_ends_at_once() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    copy_all(&sandbox, "home/Downloads/example");
    assert_eq!(lm(&sandbox, &["--yes", "torrent", "download", &file]), 0);
    copy_all(&sandbox, "other/example");
    let other = sandbox.dir().join("other").display().to_string();
    let args = ["--yes", "--json", "torrent", "download", &file, "--output", &other];
    assert_eq!(lm(&sandbox, &args), 0);
    assert_eq!(sandbox.read("other/example/small.txt"), "small");
}

#[test]
fn the_download_folder_comes_from_the_config_unless_given() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    sandbox.config(r#"{ "version": 1, "torrent": { "downloadDir": "~/Files" } }"#);
    copy_all(&sandbox, "home/Files/example");
    // It only stops to ask if it looks into the configured folder.
    assert_eq!(lm(&sandbox, &["torrent", "download", &file]), failure::NEEDS_TERMINAL);
    assert!(!sandbox.exists("home/Downloads"));
    copy_all(&sandbox, "home/given/example");
    fs::remove_dir_all(sandbox.home().join("Files")).unwrap();
    let args = ["torrent", "download", &file, "--output", "~/given"];
    assert_eq!(lm(&sandbox, &args), failure::NEEDS_TERMINAL);
}

#[test]
fn a_dry_run_downloads_and_plays_nothing() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    let link = format!("magnet:?xt=urn:btih:{HASH}");
    for target in [&file, &link] {
        assert_eq!(lm(&sandbox, &["--dry-run", "torrent", "download", target]), 0);
        assert_eq!(lm(&sandbox, &["--dry-run", "torrent", "play", target]), 0);
    }
    assert!(!sandbox.exists("home/Downloads"));
    assert!(!sandbox.ctx().paths.state().join("torrent").exists());
    assert!(sandbox.calls("mpv").is_empty());
}

#[test]
fn a_damaged_or_missing_torrent_file_fails() {
    let sandbox = Sandbox::new();
    let file = sandbox.write("bad.torrent", "nothing useful").display().to_string();
    assert_eq!(lm(&sandbox, &["torrent", "download", &file]), 1);
    assert_eq!(lm(&sandbox, &["torrent", "play", &file]), 1);
    assert_eq!(lm(&sandbox, &["torrent", "download", "~/none.torrent"]), 1);
    assert!(!sandbox.exists("home/Downloads"));
}

/// A peer on this computer that has all of a torrent, and a tracker that names
/// it. The peer lives as long as the returned session.
fn seed(
    sandbox: &Sandbox,
    runtime: &tokio::runtime::Runtime,
    file: &str,
) -> (Arc<librqbit::Session>, String) {
    use std::io::{Read, Write};
    copy_all(sandbox, "seed/example");
    let options = librqbit::SessionOptions {
        listen_port_range: Some(20_000..60_000),
        ..crate::download::session_options(None)
    };
    let add = librqbit::AddTorrentOptions { overwrite: true, ..Default::default() };
    let bytes = librqbit::AddTorrent::from_bytes(fs::read(file).unwrap());
    let (session, port, hash) = runtime.block_on(async {
        let folder = sandbox.dir().join("seed");
        let session = librqbit::Session::new_with_opts(folder, options).await.unwrap();
        let added = session.add_torrent(bytes, Some(add)).await.unwrap();
        let handle = added.into_handle().unwrap();
        handle.wait_until_completed().await.unwrap();
        let port = session.tcp_listen_port().unwrap();
        (session, port, handle.info_hash().as_string())
    });
    let tracker = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = tracker.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in tracker.incoming() {
            let mut stream = stream.unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let mut body = b"d8:completei1e10:incompletei1e8:intervali60e5:peers6:\x7f\0\0\x01".to_vec();
            body.extend(port.to_be_bytes());
            body.push(b'e');
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
        }
    });
    let tracker = urlencoding::encode(&format!("http://{address}/announce")).into_owned();
    (session, format!("magnet:?xt=urn:btih:{hash}&tr={tracker}"))
}

#[test]
fn a_magnet_link_is_downloaded_and_played_from_a_peer() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    let runtime = crate::runtime().unwrap();
    let (_peer, magnet) = seed(&sandbox, &runtime, &file);

    assert_eq!(lm(&sandbox, &["torrent", "download", &magnet]), 0);
    for name in ["large.bin", "small.txt"] {
        let got = sandbox.read(&format!("home/Downloads/example/{name}"));
        assert!(got == sandbox.read(&format!("made/example/{name}")), "{name}");
    }

    sandbox.config(r#"{ "version": 1, "torrent": { "player": "my-player --fs" } }"#);
    sandbox.fake("my-player", r#"cat >"$HOME/played""#);
    assert_eq!(lm(&sandbox, &["torrent", "play", &magnet]), 0);
    assert!(sandbox.read("home/played") == sandbox.read("made/example/large.bin"));
    assert_eq!(sandbox.calls("my-player"), ["--fs -"]);
    let stream = crate::state(&sandbox.ctx()).join("stream");
    assert_eq!(fs::read_dir(stream).unwrap().count(), 0, "the played file is removed");
}
