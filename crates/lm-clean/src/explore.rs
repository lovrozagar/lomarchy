//! `lm clean explore`: folders by size, and things marked by hand.

use std::{
    cmp::Reverse,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering, mpsc},
    time::Duration,
};

use lm_core::{Ctx, Exit, Result, Size, config::Decide};
use ratatui::text::Line;

use crate::{
    decide::{Age, Group, count},
    delete::Done,
    draw::{self, Page},
    find::by_hand,
    glob,
    in_use::InUse,
    item::{Found, Item},
    report,
    review::{Key, Review},
    scan::gather,
    settings::{Setting, Settings},
    tui::{self, Screen},
    walk::{Walked, Walker},
};

const TICK: Duration = Duration::from_millis(120);

#[derive(Clone, Debug, PartialEq)]
struct Entry {
    path: PathBuf,
    is_dir: bool,
    /// None while it is being measured.
    walked: Option<Walked>,
}

/// The folder that is shown and what is marked. Pure: keys in, wishes out.
struct Explore {
    dir: PathBuf,
    entries: Vec<Entry>,
    at: usize,
    marked: Vec<Item>,
    note: Option<String>,
    help: bool,
    known: HashMap<PathBuf, Walked>,
}

#[derive(Debug, PartialEq)]
enum Wish {
    None,
    Quit,
    Open(PathBuf),
    /// Look whether this may be marked.
    Mark(PathBuf),
    Delete,
}

impl Explore {
    fn new(dir: PathBuf) -> Self {
        let mut explore = Self {
            dir: PathBuf::new(),
            entries: vec![],
            at: 0,
            marked: vec![],
            note: None,
            help: false,
            known: HashMap::new(),
        };
        explore.open(dir);
        explore
    }

    fn open(&mut self, dir: PathBuf) {
        let came_from = std::mem::replace(&mut self.dir, dir);
        let entry = |path: PathBuf| Entry {
            is_dir: path.symlink_metadata().is_ok_and(|meta| meta.is_dir()),
            walked: self.known.get(&path).cloned(),
            path,
        };
        self.entries = glob::children(&self.dir).into_iter().map(entry).collect();
        self.at = 0;
        self.sort();
        self.at = self.entries.iter().position(|entry| entry.path == came_from).unwrap_or(0);
    }

    fn to_measure(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|entry| entry.walked.is_none())
            .map(|entry| entry.path.clone())
            .collect()
    }

    fn measured(&mut self, path: PathBuf, walked: Walked) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| entry.path == path) {
            entry.walked = Some(walked.clone());
            self.sort();
        }
        self.known.insert(path, walked);
    }

    /// Largest first. The cursor stays on its entry, unless it is at the top.
    fn sort(&mut self) {
        let on = self.entries.get(self.at).filter(|_| self.at > 0).map(|entry| entry.path.clone());
        let size = |entry: &Entry| entry.walked.as_ref().map(|walked| walked.frees + walked.shared);
        self.entries.sort_by(|a, b| (Reverse(size(a)), &a.path).cmp(&(Reverse(size(b)), &b.path)));
        self.at =
            on.and_then(|path| self.entries.iter().position(|entry| entry.path == path)).unwrap_or(0);
    }

    fn press(&mut self, key: Key) -> Wish {
        if self.help {
            self.help = false;
            return if key == Key::Char('q') { Wish::Quit } else { Wish::None };
        }
        self.note = None;
        let last = self.entries.len().saturating_sub(1);
        let here = self.entries.get(self.at);
        match key {
            Key::Char('q') => return Wish::Quit,
            Key::Char('?') => self.help = true,
            Key::Up => self.at = self.at.saturating_sub(1),
            Key::Down => self.at = (self.at + 1).min(last),
            Key::PageUp => self.at = self.at.saturating_sub(10),
            Key::PageDown => self.at = (self.at + 10).min(last),
            Key::Enter | Key::Right => {
                if let Some(entry) = here.filter(|entry| entry.is_dir) {
                    return Wish::Open(entry.path.clone());
                }
            }
            Key::Left | Key::Esc | Key::Char('b') => {
                if let Some(above) = self.dir.parent() {
                    return Wish::Open(above.to_owned());
                }
            }
            Key::Char(' ') => {
                let Some(path) = here.map(|entry| entry.path.clone()) else { return Wish::None };
                let before = self.marked.len();
                self.marked.retain(|item| item.found.paths != [path.clone()]);
                if self.marked.len() == before {
                    return Wish::Mark(path);
                }
            }
            Key::Char('d') if self.marked.is_empty() => {
                self.note = Some("Nothing is marked. Mark things with Space first.".into());
            }
            Key::Char('d') => return Wish::Delete,
            Key::Char(_) => {}
        }
        Wish::None
    }

    fn mark(&mut self, item: Item) {
        if item.group() == Group::Stays {
            self.note = Some(format!("{} cannot be deleted. {}", item.name, item.why.text()));
            return;
        }
        self.marked.push(item);
        self.at = (self.at + 1).min(self.entries.len().saturating_sub(1));
    }

    fn page(&self, ctx: &Ctx, width: u16) -> Page {
        if self.help {
            return help();
        }
        let width = usize::from(width);
        let entry = |entry: &Entry| {
            let marked = self.marked.iter().any(|item| entry.path.starts_with(&item.found.paths[0]));
            let size = match &entry.walked {
                None => "...".into(),
                Some(Walked { mount: Some(_), frees: 0, .. }) => "other drive".into(),
                Some(walked) => Size(walked.frees + walked.shared).to_string(),
            };
            let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
            let slash = if entry.is_dir { "/" } else { "" };
            let name = draw::fit(&format!("{name}{slash}"), width.saturating_sub(20));
            Line::raw(format!("  {} {size:>11}  {name}", if marked { "x" } else { " " }))
        };
        let sizes = self.entries.iter().filter_map(|entry| entry.walked.as_ref());
        let sum: u64 = sizes.map(|walked| walked.frees + walked.shared).sum();
        let mut head = format!("{}   {}", draw::fit(&ctx.paths.tilde(&self.dir), width / 2), Size(sum));
        if !self.marked.is_empty() {
            head.push_str(&format!("   {} marked", count(self.marked.len() as u64, "item")));
        }
        let mut list: Vec<_> = self.entries.iter().map(entry).collect();
        if list.is_empty() {
            list.push(Line::raw("  There is nothing here"));
        }
        Page {
            head: Line::raw(head),
            list,
            focus: Some(self.at),
            note: self.note.clone(),
            keys: &[
                ("Enter", "open"),
                ("Left", "up"),
                ("Space", "mark"),
                ("d", "delete marked"),
                ("?", "help"),
                ("q", "quit"),
            ],
            ..Page::default()
        }
    }
}

fn help() -> Page {
    let rows = [
        ("Up Down", "Move"),
        ("Enter Right", "Open a folder"),
        ("Left Esc", "Go to the folder above"),
        ("Space", "Mark or unmark, to delete it"),
        ("d", "See everything that is marked, and confirm"),
        ("q", "Quit without deleting anything"),
    ];
    Page {
        head: Line::raw("Help"),
        list: rows.iter().map(|(key, does)| Line::raw(format!("  {key:<12} {does}"))).collect(),
        keys: &[("any key", "back"), ("q", "quit")],
        ..Page::default()
    }
}

/// Something marked by hand. Caches and build folders are deleted, the rest
/// goes to the Trash.
fn found(ctx: &Ctx, path: &Path) -> Found {
    let setting = Setting { days: 0, decide: Decide::Auto, deep: false };
    Found::new("explore", "Marked by hand", by_hand(path, &ctx.paths.home), setting)
        .path(path)
        .age(Age::Any)
}

/// Measures in the background and reports each size, until it is dropped.
struct Measure {
    walker: Arc<Walker>,
    sizes: mpsc::Receiver<(PathBuf, Walked)>,
}

impl Measure {
    fn start(ctx: &Ctx, paths: Vec<PathBuf>) -> Self {
        let walker = Arc::new(Walker::new(ctx));
        let (send, sizes) = mpsc::channel();
        let working = Arc::clone(&walker);
        std::thread::spawn(move || {
            for path in paths {
                let walked = working.walk(std::slice::from_ref(&path));
                if working.stopped() || send.send((path, walked)).is_err() {
                    break;
                }
            }
        });
        Self { walker, sizes }
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        self.walker.stop.store(true, Ordering::Relaxed);
    }
}

pub fn run(ctx: &Ctx, mut settings: Settings, dir: PathBuf) -> Result<Exit> {
    let mut screen = Screen::open(ctx)?;
    let mut walker = Walker::new(ctx);
    let mut explore = Explore::new(dir);
    let mut measure = Measure::start(ctx, explore.to_measure());
    let mut all: Vec<Done> = vec![];
    loop {
        while let Ok((path, walked)) = measure.sizes.try_recv() {
            explore.measured(path, walked);
        }
        screen.show(|_, width| explore.page(ctx, width))?;
        let Some(key) = tui::next_key(TICK)? else { continue };
        match explore.press(key) {
            Wish::None => {}
            Wish::Quit => break,
            Wish::Open(dir) => {
                explore.open(dir);
                measure = Measure::start(ctx, explore.to_measure());
            }
            Wish::Mark(path) => {
                let page = |_: &(), _: u16| Page {
                    head: Line::raw("Checking whether it can go"),
                    keys: &[("q", "stop")],
                    ..Page::default()
                };
                let item = screen.work(&walker.stop, page, |_| {
                    gather(ctx, &settings, &walker, &InUse::look(ctx), found(ctx, &path))
                })?;
                let stopped = walker.stop.swap(false, Ordering::Relaxed);
                match item.filter(|_| !stopped) {
                    Some(item) => explore.mark(item),
                    None => explore.note = Some("It was not marked.".into()),
                }
            }
            Wish::Delete => {
                let mut review = Review::marked(explore.marked.clone(), tui::setup(&settings));
                if !tui::ask(&mut screen, &walker, &mut review)? {
                    continue;
                }
                if ctx.opts.dry_run {
                    drop(screen);
                    return Ok(tui::finish(ctx, &review, &[]));
                }
                all.extend(tui::carry_out(ctx, &mut settings, &mut walker, &mut screen, &review)?);
                explore.marked.clear();
                explore.known.clear();
                explore.open(explore.dir.clone());
                measure = Measure::start(ctx, explore.to_measure());
            }
        }
    }
    drop(screen);
    if all.is_empty() {
        ctx.ui.print("Nothing was deleted.");
        return Ok(Exit::Ok);
    }
    Ok(report::results(ctx, &all))
}

#[cfg(test)]
mod tests;
