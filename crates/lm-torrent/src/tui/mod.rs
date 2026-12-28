mod app;
mod clipboard;
mod download;
#[cfg(test)]
mod tests;
mod ui;

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use librqbit::Session;
use lm_core::config::Torrent;
use lm_core::{Ctx, Exit, Failure};
use ratatui::Frame;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::mpsc::{self, UnboundedSender};

use app::{App, Category, Confirm, Focus, Msg};
use download::spawn_monitor;

/// Launch the interactive TUI.
pub fn run(ctx: &Ctx, config: &Torrent) -> Result<Exit> {
    if !ctx.ui.has_terminal() || !std::io::stdout().is_terminal() {
        return Err(Failure::needs_terminal(
            "the interactive view needs a terminal; use lm torrent search instead",
        ));
    }
    crate::runtime()?.block_on(run_app(ctx, config))?;
    Ok(Exit::Ok)
}

async fn run_app(ctx: &Ctx, config: &Torrent) -> Result<()> {
    let sources = crate::sources(ctx, &config.sources)?;
    let output_dir = ctx.paths.expand(&config.download_dir);
    let start = if ctx.opts.dry_run {
        Start { status: Some("Dry run: nothing is changed".into()), ..Start::default() }
    } else {
        start_session(&output_dir, &crate::state(ctx)).await
    };

    let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
    spawn_input_thread(tx.clone());
    if let Some(session) = &start.session {
        spawn_monitor(session.clone(), tx.clone());
    }

    let mut app = App::new(sources, start.session.clone(), start.lock.is_some(), output_dir, tx);
    app.dry_run = ctx.opts.dry_run;
    app.apply_config(config);
    if app.category != Category::All {
        app.fetch();
    }
    if let Some(status) = start.status {
        app.status = status;
    }
    let restored = app.session.as_ref().is_some_and(|s| s.with_torrents(|t| t.count()) > 0);
    if restored || app.category != Category::All {
        // Start in navigation mode so the list and `t` work right away.
        app.focus_set(Focus::Results);
    }

    let plain = ctx.opts.no_color || ctx.env("NO_COLOR").is_some_and(|value| !value.is_empty());
    let draw = |f: &mut Frame, app: &mut App| {
        ui::render(f, app);
        if plain {
            ui::remove_colors(f);
        }
    };
    let mut terminal = ratatui::init();
    let result = async {
        terminal.draw(|f| draw(f, &mut app))?;
        while let Some(msg) = rx.recv().await {
            handle(&mut app, ctx, msg);
            if app.should_quit {
                break;
            }
            terminal.draw(|f| draw(f, &mut app))?;
        }
        Ok(())
    }
    .await;

    ratatui::restore();
    if let Some(session) = start.session {
        // Pause torrents cleanly so their progress is saved for next time.
        session.stop().await;
    }
    result
}

fn handle(app: &mut App, ctx: &Ctx, msg: Msg) {
    match msg {
        Msg::Term(ev) => handle_term(app, ctx, ev),
        Msg::Results(generation, cat, res) => {
            app.apply_results(generation, cat, res);
            app.spawn_scrape();
        }
        Msg::Scraped(generation, stats) => app.apply_scraped(generation, stats),
        Msg::Downloads(snapshot) => app.on_downloads(snapshot),
        Msg::DlError { hash, err } => app.on_download_error(hash, err),
        Msg::Exists(prepared) => app.on_exists(prepared),
        Msg::Status(status) => app.status = status,
    }
    app.ask_pending();
}

/// The torrent session shared by every download started from the UI.
#[derive(Default)]
struct Start {
    session: Option<Arc<Session>>,
    /// Held while this session is the one that is saved.
    lock: Option<std::fs::File>,
    /// A message for the status line.
    status: Option<String>,
}

/// Unfinished downloads are kept (with fastresume) below `state` and resume —
/// paused ones stay paused — the next time the TUI starts. If that fails, or
/// another window already uses them, fall back to an in-memory session.
async fn start_session(output_dir: &Path, state: &Path) -> Start {
    let saved = async {
        let lock = lock(state)?;
        let session = crate::download::session(output_dir, Some(state.join("session"))).await?;
        anyhow::Ok((session, lock))
    };
    let err = match saved.await {
        Ok((session, lock)) => {
            let restored = session.with_torrents(|torrents| torrents.count());
            let status = (restored > 0).then(|| {
                format!(
                    "Restored {restored} download(s) from the previous session — press t to manage them"
                )
            });
            return Start { session: Some(session), lock: Some(lock), status };
        }
        Err(err) => err,
    };
    match crate::download::session(output_dir, None).await {
        Ok(session) => Start {
            session: Some(session),
            lock: None,
            status: Some(format!("Downloads won't be resumed after quitting: {err:#}")),
        },
        Err(err) => Start { status: Some(format!("{err:#}")), ..Start::default() },
    }
}

fn lock(state: &Path) -> Result<std::fs::File> {
    let path: PathBuf = state.join("session.lock");
    std::fs::create_dir_all(state)
        .and_then(|()| std::fs::File::create(&path))
        .with_context(|| format!("cannot write {}", path.display()))
        .and_then(|file| {
            file.try_lock().context("another lm torrent is open")?;
            Ok(file)
        })
}

/// Blocking-read terminal events on a dedicated thread and forward them into
/// the async event loop's channel.
fn spawn_input_thread(tx: UnboundedSender<Msg>) {
    std::thread::spawn(move || {
        while let Ok(ev) = event::read() {
            if tx.send(Msg::Term(ev)).is_err() {
                break;
            }
        }
    });
}

fn handle_term(app: &mut App, ctx: &Ctx, ev: Event) {
    let Event::Key(key) = ev else { return };
    if key.kind != KeyEventKind::Press {
        return;
    }

    // Ctrl+C always quits; with downloads running it asks first, and a second
    // Ctrl+C confirms.
    if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
        app.request_quit();
        return;
    }

    // Popups intercept keys first.
    if let Some(confirm) = app.confirm.clone() {
        match (confirm, key.code) {
            (Confirm::Quit, KeyCode::Char('y') | KeyCode::Enter) => app.should_quit = true,
            (Confirm::Remove(hash), KeyCode::Char('y') | KeyCode::Enter) => {
                app.remove_download(&hash, false)
            }
            (Confirm::Remove(hash), KeyCode::Char('f')) => app.remove_download(&hash, true),
            (Confirm::Overwrite(hash), KeyCode::Char('y')) => app.answer_overwrite(&hash, true),
            (Confirm::Overwrite(hash), KeyCode::Char('n' | 'q') | KeyCode::Esc) => {
                app.answer_overwrite(&hash, false)
            }
            (_, KeyCode::Char('n') | KeyCode::Char('q') | KeyCode::Esc) => {}
            _ => return, // keep the popup open on any other key
        }
        app.confirm = None;
        return;
    }
    if app.show_help {
        match key.code {
            KeyCode::Char('?') | KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => {
                app.show_help = false
            }
            _ => {}
        }
        return;
    }
    if app.show_detail {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Enter => app.show_detail = false,
            KeyCode::Char('d') => app.download_selected(),
            KeyCode::Char('o') => app.open_magnet_external(ctx),
            KeyCode::Char('w') => app.stream_selected(ctx),
            KeyCode::Char('c') | KeyCode::Char('y') => app.copy_magnet(ctx),
            _ => {}
        }
        return;
    }

    // Tab / Shift+Tab cycle focus across Search -> Categories -> Results -> Downloads.
    match key.code {
        KeyCode::Tab => {
            app.focus_cycle(1);
            return;
        }
        KeyCode::BackTab => {
            app.focus_cycle(-1);
            return;
        }
        _ => {}
    }

    match app.focus {
        Focus::Search => match key.code {
            KeyCode::Char('a') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                app.input_select_all()
            }
            KeyCode::Esc => app.focus_set(Focus::Results),
            KeyCode::Enter => {
                app.focus_set(Focus::Results);
                if app.category == Category::All {
                    app.fetch();
                }
            }
            KeyCode::Backspace => app.input_backspace(),
            KeyCode::Delete => app.input_delete(),
            KeyCode::Left => app.input_left(),
            KeyCode::Right => app.input_right(),
            KeyCode::Home => app.input_home(),
            KeyCode::End => app.input_end(),
            KeyCode::Char(c) => app.input_insert(c),
            _ => {}
        },
        Focus::Categories => match key.code {
            KeyCode::Char('q') => app.request_quit(),
            KeyCode::Char('t') => app.toggle_focus(),
            KeyCode::Char('/') | KeyCode::Char('i') => app.focus_set(Focus::Search),
            KeyCode::Left | KeyCode::Char('h') => app.next_category(-1),
            KeyCode::Right | KeyCode::Char('l') => app.next_category(1),
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Enter | KeyCode::Esc => {
                app.focus_set(Focus::Results);
            }
            KeyCode::Char('s') => app.cycle_source(),
            KeyCode::Char('S') => app.cycle_sort(),
            KeyCode::Char('z') => app.toggle_hide_dead(),
            KeyCode::Char('r') => app.fetch(),
            KeyCode::Char('?') => app.show_help = true,
            _ => {}
        },
        Focus::Downloads => match key.code {
            KeyCode::Char('q') => app.request_quit(),
            KeyCode::Down | KeyCode::Char('j') => app.dl_select_next(),
            KeyCode::Up | KeyCode::Char('k') => app.dl_select_prev(),
            KeyCode::Char('p') | KeyCode::Char(' ') => app.toggle_pause_selected(),
            KeyCode::Char('x') | KeyCode::Delete => app.request_remove_selected(),
            KeyCode::Char('t') | KeyCode::Esc => app.toggle_focus(),
            KeyCode::Char('/') | KeyCode::Char('i') => app.focus_set(Focus::Search),
            KeyCode::Char('?') => app.show_help = true,
            _ => {}
        },
        Focus::Results => match key.code {
            KeyCode::Char('q') => app.request_quit(),
            KeyCode::Char('t') => app.toggle_focus(),
            KeyCode::Char('/') | KeyCode::Char('i') => app.focus_set(Focus::Search),
            KeyCode::Down | KeyCode::Char('j') => app.select_next(),
            KeyCode::Up | KeyCode::Char('k') => app.select_prev(),
            KeyCode::PageDown => app.select_page(10),
            KeyCode::PageUp => app.select_page(-10),
            KeyCode::Char('g') | KeyCode::Home => app.select_page(-(i32::MAX as isize)),
            KeyCode::Char('G') | KeyCode::End => app.select_page(i32::MAX as isize),
            KeyCode::Right | KeyCode::Char('l') => app.next_category(1),
            KeyCode::Left | KeyCode::Char('h') => app.next_category(-1),
            KeyCode::Char('d') => app.download_selected(),
            KeyCode::Char('o') => app.open_magnet_external(ctx),
            KeyCode::Char('w') => app.stream_selected(ctx),
            KeyCode::Char('c') | KeyCode::Char('y') => app.copy_magnet(ctx),
            KeyCode::Char('r') => app.fetch(),
            KeyCode::Char('s') => app.cycle_source(),
            KeyCode::Char('S') => app.cycle_sort(),
            KeyCode::Char('z') => app.toggle_hide_dead(),
            KeyCode::Enter => {
                if app.selected().is_some() {
                    app.show_detail = true;
                }
            }
            KeyCode::Char('?') => app.show_help = true,
            KeyCode::Esc => {}
            _ => {}
        },
    }
}
