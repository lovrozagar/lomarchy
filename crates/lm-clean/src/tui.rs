//! The full-screen program: draws, reads keys and runs the slow parts in the
//! background. What to show is decided in `review`.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use lm_core::{Ctx, Exit, Result, Size};
use ratatui::{DefaultTerminal, text::Line};

use crate::{
    answers,
    decide::count,
    delete::{self, Deleter, Done},
    draw::{self, Page, Theme},
    glob,
    item::{How, Item},
    report,
    review::{Action, Key, Review, Setup},
    scan,
    settings::Settings,
    walk::Walker,
};

const TICK: Duration = Duration::from_millis(80);
const IDLE: Duration = Duration::from_secs(3600);

/// The terminal while it is ours. It is given back when this is dropped, and
/// ratatui gives it back on a panic.
pub struct Screen {
    terminal: Option<DefaultTerminal>,
    theme: Theme,
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.close();
    }
}

impl Screen {
    pub fn open(ctx: &Ctx) -> Result<Self> {
        let plain = ctx.opts.no_color || ctx.env("NO_COLOR").is_some_and(|value| !value.is_empty());
        Ok(Self { terminal: Some(ratatui::try_init()?), theme: Theme { color: !plain } })
    }

    fn close(&mut self) {
        if self.terminal.take().is_some() {
            ratatui::restore();
        }
    }

    /// Lends the terminal to another program, such as sudo asking for a password.
    fn lend<T>(&mut self, job: impl FnOnce() -> T) -> Result<T> {
        self.close();
        let result = job();
        self.terminal = Some(ratatui::try_init()?);
        Ok(result)
    }

    pub fn show(&mut self, make: impl FnOnce(Theme, u16) -> Page) -> Result<()> {
        let theme = self.theme;
        if let Some(terminal) = &mut self.terminal {
            terminal.draw(|frame| {
                let width = frame.area().width;
                draw::page(frame, theme, make(theme, width));
            })?;
        }
        Ok(())
    }

    /// Runs `job` in the background and shows how far it is. `q` sets `stop`,
    /// and the job ends as soon as it can.
    pub fn work<P: Clone + Default + Send, T: Send>(
        &mut self,
        stop: &AtomicBool,
        make: impl Fn(&P, u16) -> Page,
        job: impl FnOnce(&(dyn Fn(P) + Sync)) -> T + Send,
    ) -> Result<T> {
        let progress = Mutex::new(P::default());
        std::thread::scope(|scope| {
            let handle = scope.spawn(|| job(&|now| *lock(&progress) = now));
            while !handle.is_finished() {
                let shown = lock(&progress).clone();
                let step = self.show(|_, width| make(&shown, width)).and_then(|()| next_key(TICK));
                match step {
                    Ok(Some(Key::Char('q'))) => stop.store(true, Ordering::Relaxed),
                    Ok(_) => {}
                    Err(error) => {
                        // Leaving waits for the job, so it has to end.
                        stop.store(true, Ordering::Relaxed);
                        return Err(error);
                    }
                }
            }
            Ok(handle.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
        })
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|lock| lock.into_inner())
}

/// The next key, if one is pressed in time. Resizing also returns, to draw again.
pub fn next_key(wait: Duration) -> Result<Option<Key>> {
    if !event::poll(wait)? {
        return Ok(None);
    }
    let Event::Key(key) = event::read()? else { return Ok(None) };
    if key.kind == KeyEventKind::Release {
        return Ok(None);
    }
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    Ok(match key.code {
        KeyCode::Char('c' | 'd') if control => Some(Key::Char('q')),
        KeyCode::Char(_) if control => None,
        KeyCode::Char(char) => Some(Key::Char(char)),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Esc => Some(Key::Esc),
        KeyCode::Up => Some(Key::Up),
        KeyCode::Down => Some(Key::Down),
        KeyCode::Left | KeyCode::Backspace => Some(Key::Left),
        KeyCode::Right => Some(Key::Right),
        KeyCode::PageUp => Some(Key::PageUp),
        KeyCode::PageDown => Some(Key::PageDown),
        _ => None,
    })
}

/// `lm clean`
pub fn clean(ctx: &Ctx, mut settings: Settings) -> Result<Exit> {
    let mut walker = Walker::new(ctx);
    let mut screen = Screen::open(ctx)?;
    let found =
        screen.work(&walker.stop, draw::scanning, |tell| scan::scan(ctx, &settings, &walker, tell))?;
    if walker.stopped() {
        drop(screen);
        ctx.ui.print("Stopped. Nothing was deleted.");
        return Ok(Exit::Ok);
    }
    let scan::Scan { items, mut notes } = found?;
    notes.extend(report::remember(ctx, &settings, &items));
    let mut review = Review::new(items, notes, setup(&settings));
    if !ask(&mut screen, &walker, &mut review)? {
        drop(screen);
        ctx.ui.print("Nothing was deleted.");
        return Ok(Exit::Ok);
    }
    let done = carry_out(ctx, &mut settings, &mut walker, &mut screen, &review)?;
    drop(screen);
    Ok(finish(ctx, &review, &done))
}

pub fn setup(settings: &Settings) -> Setup {
    Setup {
        permanent: settings.options.permanent,
        target: settings.options.free.map(|size| size.0),
        connected: settings.connected,
        now: settings.now,
    }
}

/// Shows the review until it is accepted (true) or left.
pub fn ask(screen: &mut Screen, walker: &Walker, review: &mut Review) -> Result<bool> {
    loop {
        screen.show(|theme, width| draw::review(review, theme, width))?;
        let Some(key) = next_key(IDLE)? else { continue };
        match review.press(key) {
            Action::None => {}
            Action::Quit | Action::Back => return Ok(false),
            Action::Delete => return Ok(true),
            Action::LookInside(index) => {
                let item = &review.items[index];
                let page = |now: &String, _: u16| Page {
                    head: Line::raw("Looking inside"),
                    top: vec![Line::raw(format!("  {now}"))],
                    keys: &[("q", "stop")],
                    ..Page::default()
                };
                let rows = screen.work(&walker.stop, page, |tell| inside(walker, item, tell))?;
                // Only this look was stopped.
                walker.stop.store(false, Ordering::Relaxed);
                review.show_inside(rows);
            }
        }
    }
}

/// What is in an item, largest first.
fn inside(walker: &Walker, item: &Item, tell: &dyn Fn(String)) -> Vec<String> {
    let mut rows = vec![];
    for path in &item.found.paths {
        if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            rows.push((item.bytes.frees, path.display().to_string()));
            continue;
        }
        for child in glob::children(path) {
            if walker.stopped() {
                break;
            }
            let name = child.file_name().unwrap_or_default().to_string_lossy().into_owned();
            tell(name.clone());
            let slash = if child.symlink_metadata().is_ok_and(|meta| meta.is_dir()) { "/" } else { "" };
            let walked = walker.walk(std::slice::from_ref(&child));
            rows.push((walked.frees + walked.shared, format!("{name}{slash}")));
        }
    }
    rows.sort_by(|a, b| b.cmp(a));
    let mut rows: Vec<_> =
        rows.into_iter().map(|(size, name)| format!("{:>10}  {name}", Size(size).to_string())).collect();
    if rows.is_empty() {
        rows.push(match (&item.found.how, item.found.paths.is_empty()) {
            (How::Run(_), true) => format!("{}: only its program can show more", item.name),
            _ => "It is empty".into(),
        });
    }
    rows
}

/// Saves the answers, deletes what was chosen and shows the result.
pub fn carry_out(
    ctx: &Ctx,
    settings: &mut Settings,
    walker: &mut Walker,
    screen: &mut Screen,
    review: &Review,
) -> Result<Vec<Done>> {
    if ctx.opts.dry_run {
        return Ok(vec![]);
    }
    let answers = review.answers();
    answers::save(ctx, &answers)?;
    settings.keep.extend(answers.keep);
    let mut items: Vec<Item> =
        review.chosen().iter().map(|index| review.items[*index].clone()).collect();
    if items.is_empty() {
        return Ok(vec![]);
    }
    delete::order(&mut items);
    let mut root_works = true;
    if items[0].found.needs_root() {
        root_works = screen.lend(|| {
            ctx.ui.print("Some of these need root:");
            for item in items.iter().filter(|item| item.found.needs_root()) {
                if let How::Run(lines) = &item.found.how {
                    lines.iter().for_each(|line| ctx.ui.print(format!("  {}", line.shown())));
                }
            }
            delete::password(ctx)
        })?;
    }
    let stop = AtomicBool::new(false);
    let page =
        |(done, now): &(Vec<Done>, String), width: u16| draw::deleting(done, items.len(), now, width);
    let settings = &*settings;
    let done = screen.work(&stop, page, |tell| {
        let mut deleter = Deleter::new(ctx, settings, walker);
        deleter.root_works = root_works;
        let mut done = vec![];
        for item in &items {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            tell((done.clone(), item.name.clone()));
            done.push(deleter.delete(item));
        }
        deleter.finish();
        done
    })?;
    let mut at = 0;
    loop {
        screen.show(|_, width| draw::result(&done, at, width))?;
        match next_key(IDLE)? {
            Some(Key::Down) => at = (at + 1).min(done.len()),
            Some(Key::Up) => at = at.saturating_sub(1),
            Some(Key::Enter | Key::Esc | Key::Char(_)) => return Ok(done),
            _ => {}
        }
    }
}

/// Leaves the result in the terminal, once the screen is closed.
pub fn finish(ctx: &Ctx, review: &Review, done: &[Done]) -> Exit {
    let chosen = review.chosen();
    if ctx.opts.dry_run {
        let items = count(chosen.len() as u64, "item");
        ctx.ui.print(format!("Dry run: would delete {items} and free {}.", Size(review.freed())));
        report::table(ctx, &review.items, &chosen);
        return Exit::Ok;
    }
    let answers = review.answers();
    for task in &answers.go {
        ctx.ui.print(format!("{task} goes without a question from now on."));
    }
    for path in &answers.keep {
        ctx.ui.print(format!("{} is kept from now on.", ctx.paths.tilde(path)));
    }
    if chosen.is_empty() {
        ctx.ui.print("Nothing was deleted.");
        return Exit::Ok;
    }
    if done.len() < chosen.len() {
        let left = count((chosen.len() - done.len()) as u64, "item");
        ctx.ui.print(format!("Stopped before {left}."));
    }
    report::results(ctx, done)
}
