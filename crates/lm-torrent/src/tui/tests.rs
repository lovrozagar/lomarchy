//! The interactive view: every key, and what the screen shows.

use std::fs;

use lm_core::{config::TorrentSort, testkit::Sandbox};
use ratatui::{
    Terminal,
    backend::TestBackend,
    crossterm::event::KeyEvent,
    style::{Color, Modifier},
};
use tokio::sync::mpsc::UnboundedReceiver;

use super::{
    app::{DlState, Download},
    *,
};
use crate::{
    download::{self, Input},
    sources::{Aggregate, SearchResult},
    tests::{copy_all, fake, result, torrent},
};

struct View {
    app: App,
    ctx: Ctx,
    messages: UnboundedReceiver<Msg>,
}

impl View {
    fn new(sandbox: &Sandbox, session: Option<Arc<Session>>) -> Self {
        let (tx, messages) = mpsc::unbounded_channel();
        let sources = vec![fake("tpb", listings()), fake("nyaa", vec![])];
        let ctx = sandbox.ctx();
        let mut app = App::new(sources, session, true, sandbox.home().join("Downloads"), tx);
        app.apply_config(&Torrent::default());
        Self { app, ctx, messages }
    }

    /// With three results, sorted by seeders as "Example 1", "2", "3".
    fn filled(sandbox: &Sandbox) -> Self {
        let mut view = Self::new(sandbox, None);
        view.app.live_counts = false;
        view.app.focus_set(Focus::Results);
        view.show(listings());
        view
    }

    fn show(&mut self, results: Vec<SearchResult>) {
        let found = Aggregate { results, errors: vec![] };
        let msg = Msg::Results(self.app.generation, self.app.category, Ok(found));
        handle(&mut self.app, &self.ctx, msg);
    }

    fn press(&mut self, code: KeyCode) {
        self.press_with(code, KeyModifiers::NONE);
    }

    fn press_with(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        handle(&mut self.app, &self.ctx, Msg::Term(Event::Key(KeyEvent::new(code, modifiers))));
    }

    fn key(&mut self, c: char) {
        self.press(KeyCode::Char(c));
    }

    fn selected(&self) -> &str {
        &self.app.selected().unwrap().name
    }

    fn screen(&mut self, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| ui::render(f, &mut self.app)).unwrap();
        terminal.backend().to_string()
    }

    /// Handles messages until `done`, which must happen soon.
    async fn wait(&mut self, done: impl Fn(&App) -> bool) {
        let limit = std::time::Duration::from_secs(20);
        tokio::time::timeout(limit, async {
            while !done(&self.app) {
                let msg = self.messages.recv().await.unwrap();
                handle(&mut self.app, &self.ctx, msg);
            }
        })
        .await
        .expect("the view never got there");
    }
}

fn listings() -> Vec<SearchResult> {
    (1..=3)
        .map(|n| SearchResult {
            seeders: 3 - n,
            size: u64::from(n) * 1000,
            ..result("tpb", &n.to_string(), &format!("Example {n}"))
        })
        .collect()
}

fn downloading(hash: &str, state: DlState) -> Download {
    Download {
        hash: hash.into(),
        name: format!("download {hash}"),
        downloaded: 1,
        total: 2,
        speed: 0.0,
        peers_live: 0,
        peers_seen: 0,
        eta_secs: None,
        state,
    }
}

#[test]
fn keys_move_through_the_results() {
    use KeyCode::*;
    let mut view = View::filled(&Sandbox::new());
    for (key, name) in [
        (Down, "Example 2"),
        (Char('j'), "Example 3"),
        (Up, "Example 2"),
        (Char('k'), "Example 1"),
        (Char('G'), "Example 3"),
        (Char('g'), "Example 1"),
        (End, "Example 3"),
        (Home, "Example 1"),
        (PageDown, "Example 3"),
        (PageUp, "Example 1"),
    ] {
        view.press(key);
        assert_eq!(view.selected(), name, "{key:?}");
    }
    view.show((10..40).map(|n| result("tpb", &n.to_string(), "Example")).collect());
    view.press(PageDown);
    assert_eq!(view.app.table_state.selected(), Some(10));
}

#[test]
fn keys_open_and_close_the_search_box_and_the_popups() {
    use KeyCode::*;
    let mut view = View::filled(&Sandbox::new());
    for key in ['/', 'i'] {
        view.key(key);
        assert_eq!(view.app.focus, Focus::Search);
        view.press(Esc);
        assert_eq!(view.app.focus, Focus::Results);
    }
    view.press(Enter);
    assert!(view.app.show_detail);
    view.press(Esc);
    assert!(!view.app.show_detail);
    view.key('?');
    assert!(view.app.show_help);
    view.key('j');
    assert!(view.app.show_help && view.selected() == "Example 1", "the popup takes the keys");
    view.press(Esc);
    assert!(!view.app.show_help);
    // Without downloads their panel is left out.
    for focus in [Focus::Search, Focus::Categories, Focus::Results] {
        view.press(Tab);
        assert_eq!(view.app.focus, focus);
    }
    view.press(BackTab);
    assert_eq!(view.app.focus, Focus::Categories);
}

#[tokio::test]
async fn typing_and_enter_searches() {
    let mut view = View::new(&Sandbox::new(), None);
    view.app.live_counts = false;
    for c in "exq?".chars() {
        view.key(c);
    }
    assert_eq!(view.app.query, "exq?", "letters are text in the search box");
    view.press(KeyCode::Enter);
    assert_eq!(view.app.focus, Focus::Results);
    assert!(view.app.loading);
    view.wait(|app| !app.loading).await;
    assert_eq!(view.app.results.len(), 3);
}

#[tokio::test]
async fn keys_change_the_view() {
    use KeyCode::*;
    let mut view = View::filled(&Sandbox::new());
    for (key, category) in [
        (Right, Category::ORDER[1]),
        (Char('l'), Category::ORDER[2]),
        (Left, Category::ORDER[1]),
        (Char('h'), Category::ORDER[0]),
    ] {
        view.press(key);
        assert_eq!(view.app.category, category, "{key:?}");
    }
    view.key('s');
    assert_eq!(view.app.source_filter, Some(0));
    view.show(listings());
    view.key('S');
    assert_eq!(view.app.sort_by, TorrentSort::Size);
    assert_eq!(view.selected(), "Example 3");
    view.key('z');
    assert_eq!(view.app.results.len(), 2, "Example 3 has no seeders");
    view.key('z');
    assert_eq!(view.app.results.len(), 3);
    let generation = view.app.generation;
    view.key('r');
    assert_eq!(view.app.generation, generation + 1);
}

#[test]
fn the_config_sets_the_first_view() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "torrent": { "category": "games", "sort": "date", "hideDead": true,
            "liveCounts": false, "player": "vlc --fullscreen" } }"#,
    );
    let mut view = View::new(&sandbox, None);
    view.app.apply_config(&crate::settings::load(&view.ctx).unwrap());
    assert_eq!(view.app.category.title(), "Games");
    assert_eq!(view.app.sort_by, TorrentSort::Date);
    assert_eq!(view.app.player, "vlc --fullscreen");
    view.show(listings());
    assert_eq!(view.app.results.len(), 2);
    assert!(!view.app.scraping, "trackers are not asked");
}

#[test]
fn quitting_needs_an_answer_only_with_downloads() {
    let sandbox = Sandbox::new();
    let mut view = View::filled(&sandbox);
    view.key('q');
    assert!(view.app.should_quit);

    let mut view = View::filled(&sandbox);
    view.app.downloads.push(downloading("a", DlState::Downloading));
    view.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(!view.app.should_quit && view.app.confirm == Some(Confirm::Quit));
    view.key('n');
    assert!(!view.app.should_quit && view.app.confirm.is_none());
    view.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    view.press_with(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert!(view.app.should_quit);
}

#[test]
fn keys_of_the_downloads_panel() {
    use KeyCode::*;
    let mut view = View::filled(&Sandbox::new());
    view.key('t');
    assert_eq!(view.app.focus, Focus::Results, "nothing to show yet");
    for hash in ["a", "b"] {
        view.app.downloads.push(downloading(hash, DlState::Paused));
    }
    view.key('t');
    assert_eq!(view.app.focus, Focus::Downloads);
    for (key, row) in [(Down, 1), (Up, 0), (Char('j'), 1), (Char('k'), 0)] {
        view.press(key);
        assert_eq!(view.app.dl_selected, row, "{key:?}");
    }
    view.press(Esc);
    assert_eq!(view.app.focus, Focus::Results);
    view.key('t');
    view.key('x');
    assert_eq!(view.app.confirm, Some(Confirm::Remove("a".into())));
    view.key('n');
    assert_eq!(view.app.downloads.len(), 2);
    view.press(Delete);
    view.key('y');
    assert_eq!(view.app.downloads.len(), 1);
    view.key('x');
    view.key('f');
    assert!(view.app.downloads.is_empty() && view.app.focus == Focus::Results);
}

#[test]
fn stream_open_and_copy_run_the_right_programs() {
    let mut sandbox = Sandbox::new();
    for name in ["lm", "setsid"] {
        // `setsid -f` would return before the program has run.
        sandbox.fake(name, if name == "setsid" { "shift; exec \"$@\"" } else { "" });
    }
    sandbox.fake("wl-copy", r#"cat >"$HOME/clipboard""#);
    sandbox.set_env("WAYLAND_DISPLAY", "wayland-1");
    let mut view = View::filled(&sandbox);
    let magnet = view.app.selected().unwrap().magnet();
    for key in ['w', 'o', 'c'] {
        view.key(key);
    }
    assert_eq!(sandbox.calls("lm"), [format!("torrent play {magnet}")]);
    assert_eq!(sandbox.calls("xdg-open"), std::slice::from_ref(&magnet));
    assert_eq!(sandbox.read("home/clipboard"), magnet);
    assert_eq!(view.app.status, "Magnet link copied to clipboard");
    fs::remove_file(sandbox.home().join("clipboard")).unwrap();
    view.key('y');
    assert_eq!(sandbox.read("home/clipboard"), magnet);
}

#[test]
fn a_dry_run_only_says_what_keys_would_do() {
    let mut sandbox = Sandbox::new();
    sandbox.opts.dry_run = true;
    sandbox.fake("lm", "");
    let mut view = View::filled(&sandbox);
    view.app.dry_run = true;
    for key in ['d', 'w', 'o', 'c'] {
        view.key(key);
        assert!(view.app.status.starts_with("Dry run: would"), "{key}: {}", view.app.status);
    }
    for program in ["lm", "xdg-open", "wl-copy"] {
        assert!(sandbox.calls(program).is_empty(), "{program}");
    }
    assert!(view.app.downloads.is_empty());
}

#[test]
fn a_missing_player_is_named() {
    let mut view = View::filled(&Sandbox::new());
    view.app.player = "no-such-player".into();
    view.key('w');
    assert!(view.app.status.starts_with("no-such-player is not installed"), "{}", view.app.status);
}

#[test]
fn the_screen_shows_results_and_neutral_words() {
    let mut view = View::filled(&Sandbox::new());
    view.app.downloads.push(downloading("a", DlState::Downloading));
    let mut seen = view.screen(120, 40);
    for text in ["LM TORRENT", "All", "Audio", "Video", "Apps", "Games", "Other", "Example 1"] {
        assert!(seen.contains(text), "{text} is missing in\n{seen}");
    }
    view.key('?');
    seen.push_str(&view.screen(120, 40));
    view.press(KeyCode::Esc);
    view.press(KeyCode::Enter);
    seen.push_str(&view.screen(120, 40));
    assert!(seen.contains("Torrent details") && seen.contains("Keybindings"));
    let seen = seen.to_lowercase();
    for word in ["pirate", "adult", "xxx", "porn"] {
        assert!(!seen.contains(word), "{word}");
    }
}

#[test]
fn popups_fit_a_small_terminal() {
    let mut view = View::filled(&Sandbox::new());
    view.app.downloads.push(downloading("a", DlState::Downloading));
    view.key('q');
    assert!(view.screen(80, 24).contains("stay"));
    view.key('n');
    view.key('t');
    view.key('x');
    assert!(view.screen(80, 24).contains("cancel"));
    view.key('n');
    view.key('?');
    assert!(view.screen(80, 30).contains("quit"));
    view.screen(10, 5);
}

#[test]
fn text_from_a_site_cannot_drive_the_terminal() {
    let mut view = View::filled(&Sandbox::new());
    let descr = Some("a\x1b[2Jb".into());
    view.show(vec![SearchResult { descr, ..result("tpb", "1", "bad\x1b[2J\x07name") }]);
    view.press(KeyCode::Enter);
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| ui::render(f, &mut view.app)).unwrap();
    let cells = &terminal.backend().buffer().content;
    assert!(!cells.iter().any(|cell| cell.symbol().contains(char::is_control)));
}

#[test]
fn without_colors_the_selection_is_reversed() {
    let mut view = View::filled(&Sandbox::new());
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|f| {
            ui::render(f, &mut view.app);
            ui::remove_colors(f);
        })
        .unwrap();
    let cells = &terminal.backend().buffer().content;
    assert!(cells.iter().all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset));
    assert!(cells.iter().any(|cell| cell.modifier.contains(Modifier::REVERSED)));
}

/// A view with a session and one download that would overwrite `small.txt`.
async fn overwriting(sandbox: &Sandbox, file: &str) -> View {
    copy_all(sandbox, "home/Downloads/example");
    sandbox.write("home/Downloads/example/small.txt", "SMALL");
    let session = download::session(&sandbox.home().join("Downloads"), None).await.unwrap();
    let input = Input::Bytes(fs::read(file).unwrap());
    let prepared = download::prepare(&session, input).await.unwrap();
    let mut view = View::new(sandbox, Some(session));
    view.app.downloads.push(downloading(&prepared.hash, DlState::Queued));
    handle(&mut view.app, &view.ctx, Msg::Exists(prepared));
    view
}

#[test]
fn a_download_asks_before_it_overwrites() {
    let sandbox = Sandbox::new();
    let file = torrent(&sandbox);
    crate::runtime().unwrap().block_on(async {
        let mut view = overwriting(&sandbox, &file).await;
        let screen = view.screen(100, 40);
        assert!(screen.contains("2 file(s)") && screen.contains("small.txt"), "{screen}");
        view.press(KeyCode::Enter);
        assert!(view.app.confirm.is_some(), "Enter alone must not overwrite");
        view.key('n');
        assert!(view.app.downloads.is_empty() && view.app.confirm.is_none());
        assert_eq!(sandbox.read("home/Downloads/example/small.txt"), "SMALL");

        let mut view = overwriting(&sandbox, &file).await;
        let session = view.app.session.clone().unwrap();
        view.key('y');
        spawn_monitor(session, view.app.tx.clone());
        // Nobody has the changed part, so it waits for it.
        view.wait(|app| app.downloads.iter().any(|d| d.state == DlState::Downloading)).await;
        view.press(KeyCode::Esc);
        view.key('t');
        view.key('p');
        assert_eq!(view.app.downloads[0].state, DlState::Paused);
        view.key('x');
        view.key('y');
        view.wait(|app| app.downloads.is_empty()).await;
        assert!(sandbox.exists("home/Downloads/example/large.bin"), "files are kept");
    });
}

#[test]
fn unfinished_downloads_are_saved_below_the_state_folder_by_one_window() {
    let sandbox = Sandbox::new();
    let state = crate::state(&sandbox.ctx());
    let folder = sandbox.home().join("Downloads");
    crate::runtime().unwrap().block_on(async {
        let first = start_session(&folder, &state).await;
        assert!(first.session.is_some() && first.lock.is_some() && first.status.is_none());
        let second = start_session(&folder, &state).await;
        assert!(second.session.is_some() && second.lock.is_none());
        assert!(second.status.unwrap().contains("another lm torrent is open"));
    });
    assert!(state.join("session").is_dir());
}
