use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use librqbit::Session;
use lm_core::Ctx;
use lm_core::config::{Torrent, TorrentCategory, TorrentSort};
use ratatui::crossterm::event::Event;
use ratatui::widgets::TableState;
use tokio::sync::mpsc::UnboundedSender;

use crate::download::Prepared;
use crate::order;
use crate::play;
use crate::scrape::{self, SwarmStats};
use crate::sources::{self, Aggregate, SearchResult, Source, SourceCategory};

use super::download::{spawn_download, spawn_pause, spawn_remove, spawn_start};

/// Runs a program with the given arguments on its own, away from the screen.
const DETACHED: &str = r#""$@" </dev/null >/dev/null 2>&1"#;

/// Tabs in the header. `All` is the free-text search scope; the rest browse a
/// [`SourceCategory`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    All,
    Audio,
    Video,
    Applications,
    Games,
    Other,
}

impl Category {
    pub const ORDER: [Category; 6] = [
        Category::All,
        Category::Audio,
        Category::Video,
        Category::Applications,
        Category::Games,
        Category::Other,
    ];

    pub fn title(&self) -> &'static str {
        match self {
            Category::All => "All",
            Category::Audio => "Audio",
            Category::Video => "Video",
            Category::Applications => "Apps",
            Category::Games => "Games",
            Category::Other => "Other",
        }
    }

    pub fn index(&self) -> usize {
        Category::ORDER.iter().position(|c| c == self).unwrap_or(0)
    }

    /// The browse scope behind this tab, or `None` for free-text search.
    pub fn source_category(&self) -> Option<SourceCategory> {
        match self {
            Category::All => None,
            Category::Audio => Some(SourceCategory::Audio),
            Category::Video => Some(SourceCategory::Video),
            Category::Applications => Some(SourceCategory::Applications),
            Category::Games => Some(SourceCategory::Games),
            Category::Other => Some(SourceCategory::Other),
        }
    }

    /// Category `delta` steps away, wrapping around the tab bar.
    pub fn cycle(self, delta: isize) -> Category {
        let len = Self::ORDER.len() as isize;
        let idx = (self.index() as isize + delta).rem_euclid(len) as usize;
        Self::ORDER[idx]
    }
}

impl From<TorrentCategory> for Category {
    fn from(category: TorrentCategory) -> Self {
        match category {
            TorrentCategory::All => Category::All,
            TorrentCategory::Audio => Category::Audio,
            TorrentCategory::Video => Category::Video,
            TorrentCategory::Apps => Category::Applications,
            TorrentCategory::Games => Category::Games,
            TorrentCategory::Other => Category::Other,
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
pub enum InputMode {
    /// Navigating the results list.
    Normal,
    /// Typing in the search box.
    Editing,
}

/// Where a download stands.
#[derive(Clone, Debug, PartialEq)]
pub enum DlState {
    /// Requested from the UI; the session is still resolving the magnet link.
    Queued,
    /// In the session, checking existing data or fetching metadata.
    Initializing,
    Downloading,
    Paused,
    Done,
    Error(String),
}

/// A download shown in the downloads panel, identified by its lowercase hex
/// info hash.
#[derive(Clone, Debug)]
pub struct Download {
    pub hash: String,
    pub name: String,
    pub downloaded: u64,
    pub total: u64,
    pub speed: f64,
    pub peers_live: usize,
    pub peers_seen: usize,
    pub eta_secs: Option<u64>,
    pub state: DlState,
}

impl Download {
    /// Still transferring (or about to).
    pub fn is_active(&self) -> bool {
        matches!(self.state, DlState::Queued | DlState::Initializing | DlState::Downloading)
    }
}

/// Which panel Tab / Shift+Tab focus cycles through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Search,
    Categories,
    Results,
    Downloads,
}

/// A pending yes/no question shown in a popup.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    /// Quit while downloads are still running.
    Quit,
    /// Remove the download with this info hash.
    Remove(String),
    /// Overwrite files that are already there for this info hash.
    Overwrite(String),
}

/// Messages funneled into the single event loop from the input thread and the
/// async fetch / download tasks.
pub enum Msg {
    Term(Event),
    /// Results for request `generation` in `category`. Stale generations are dropped.
    Results(u64, Category, Result<Aggregate, String>),
    /// Live UDP tracker scrape stats for request `generation`. Stale generations are dropped.
    Scraped(u64, HashMap<String, SwarmStats>),
    /// Periodic snapshot of every torrent in the session.
    Downloads(Vec<Download>),
    /// Adding the download with this info hash failed.
    DlError {
        hash: String,
        err: String,
    },
    /// This download would overwrite files, so the user has to agree first.
    Exists(Prepared),
    /// A message for the status line.
    Status(String),
}

pub struct App {
    /// Sources enabled for this session.
    pub sources: Vec<Arc<dyn Source>>,
    /// Index into `sources` to query alone, or `None` to query them all.
    pub source_filter: Option<usize>,
    pub session: Option<Arc<Session>>,
    pub output_dir: PathBuf,
    pub tx: UnboundedSender<Msg>,

    pub query: String,
    /// Cursor position within `query`, measured in characters (0..=char_count).
    pub cursor: usize,
    /// Local filter text applied on category tabs.
    pub filter: String,
    /// Cursor position within `filter`, measured in characters.
    pub filter_cursor: usize,
    /// True when the user pressed Ctrl+A to select all text in the active input.
    pub input_selected_all: bool,
    pub input_mode: InputMode,
    pub category: Category,
    /// The command that plays a torrent.
    pub player: String,
    /// Whether to ask trackers for current counts.
    pub live_counts: bool,
    /// Show what a key would do instead of doing it.
    pub dry_run: bool,

    /// All results returned for the current fetch (unfiltered).
    pub raw_results: Vec<SearchResult>,
    /// Filtered & sorted view currently displayed in the table.
    pub results: Vec<SearchResult>,
    pub table_state: TableState,
    /// True once the user explicitly navigates away from the default row 0.
    pub user_moved_selection: bool,
    pub sort_by: TorrentSort,
    pub hide_dead: bool,
    pub loading: bool,
    /// True while background UDP tracker scraping is in flight for `results`.
    pub scraping: bool,
    /// Lowercase info hashes whose SE/LE counts came from a live tracker scrape.
    pub verified: HashSet<String>,
    pub status: String,
    /// Monotonic request id; only the newest fetch is allowed to land.
    pub generation: u64,

    /// Downloads in the order they were started (or restored).
    pub downloads: Vec<Download>,
    /// Selected row in the downloads panel.
    pub dl_selected: usize,
    pub focus: Focus,
    /// Whether the session saves downloads so they resume on the next launch.
    pub persistent: bool,
    /// Queued downloads removed before reaching the session, with whether
    /// their files should be deleted; they are dropped as soon as they appear.
    pub cancelled: HashMap<String, bool>,
    /// Downloads waiting for an answer to [`Confirm::Overwrite`].
    pub pending: HashMap<String, Prepared>,
    pub confirm: Option<Confirm>,
    /// Whether the torrent detail popup is open.
    pub show_detail: bool,
    pub show_help: bool,
    pub should_quit: bool,
}

impl App {
    pub fn new(
        sources: Vec<Arc<dyn Source>>,
        session: Option<Arc<Session>>,
        persistent: bool,
        output_dir: PathBuf,
        tx: UnboundedSender<Msg>,
    ) -> Self {
        Self {
            sources,
            source_filter: None,
            session,
            output_dir,
            tx,
            query: String::new(),
            cursor: 0,
            filter: String::new(),
            filter_cursor: 0,
            input_selected_all: false,
            input_mode: InputMode::Editing,
            category: Category::All,
            player: String::new(),
            live_counts: true,
            dry_run: false,
            raw_results: Vec::new(),
            results: Vec::new(),
            table_state: TableState::default(),
            user_moved_selection: false,
            sort_by: TorrentSort::Seeders,
            hide_dead: false,
            loading: false,
            scraping: false,
            verified: HashSet::new(),
            status: "Type a query and press Enter — or Tab to switch focus".into(),
            generation: 0,
            downloads: Vec::new(),
            dl_selected: 0,
            focus: Focus::Search,
            persistent,
            cancelled: HashMap::new(),
            pending: HashMap::new(),
            confirm: None,
            show_detail: false,
            show_help: false,
            should_quit: false,
        }
    }

    // --- sources ------------------------------------------------------------

    /// The sources the next fetch will query.
    pub fn active_sources(&self) -> Vec<Arc<dyn Source>> {
        match self.source_filter {
            Some(i) => vec![self.sources[i].clone()],
            None => self.sources.clone(),
        }
    }

    /// Label for the current source scope.
    pub fn source_scope(&self) -> &'static str {
        match self.source_filter {
            Some(i) => self.sources[i].name(),
            None if self.sources.len() == 1 => self.sources[0].name(),
            None => "All sources",
        }
    }

    /// Step through "all sources" and then each source alone, and refetch.
    pub fn cycle_source(&mut self) {
        if self.sources.len() < 2 {
            return;
        }
        self.source_filter = match self.source_filter {
            None => Some(0),
            Some(i) if i + 1 < self.sources.len() => Some(i + 1),
            Some(_) => None,
        };
        self.fetch();
        if !self.loading {
            self.status = format!("Source: {}", self.source_scope());
        }
    }

    /// Take over the settings; `s`, `S` and `z` change them for this run only.
    pub fn apply_config(&mut self, config: &Torrent) {
        self.sort_by = config.sort;
        self.hide_dead = config.hide_dead;
        self.live_counts = config.live_counts;
        self.player = config.player.clone();
        self.category = config.category.into();
    }

    // --- focus management ---------------------------------------------------

    /// Move focus to a specific panel, keeping `input_mode` in sync.
    pub fn focus_set(&mut self, target: Focus) {
        let target = if target == Focus::Downloads && self.downloads.is_empty() {
            Focus::Results
        } else {
            target
        };
        self.focus = target;
        self.input_selected_all = false;
        if target == Focus::Search {
            self.input_mode = InputMode::Editing;
            self.input_end();
        } else {
            self.input_mode = InputMode::Normal;
        }
    }

    /// Cycle focus through `Search → Categories → Results → Downloads` (when
    /// downloads exist), wrapping in either direction.
    pub fn focus_cycle(&mut self, delta: isize) {
        let mut ring = vec![Focus::Search, Focus::Categories, Focus::Results];
        if !self.downloads.is_empty() {
            ring.push(Focus::Downloads);
        }
        let cur = ring.iter().position(|&f| f == self.focus).unwrap_or(0) as isize;
        let next = (cur + delta).rem_euclid(ring.len() as isize) as usize;
        self.focus_set(ring[next]);
    }

    // --- search / filter input editing (cursor is a character index) -------

    /// True when typing in the top input edits the local category filter
    /// instead of the global search query.
    pub fn is_filtering(&self) -> bool {
        self.category != Category::All
    }

    /// Active text shown in the top input box.
    pub fn active_input(&self) -> &str {
        if self.is_filtering() { &self.filter } else { &self.query }
    }

    /// Active cursor position (character index) in the top input box.
    pub fn active_cursor(&self) -> usize {
        if self.is_filtering() { self.filter_cursor } else { self.cursor }
    }

    fn active_byte(text: &str, cursor: usize) -> usize {
        text.char_indices().nth(cursor).map(|(i, _)| i).unwrap_or(text.len())
    }

    fn after_filter_edit(&mut self) {
        if self.is_filtering() {
            self.rebuild_view(None);
            self.user_moved_selection = false;
            if self.filter.trim().is_empty() {
                self.status = format!("Showing all {} results", self.results.len());
            } else {
                self.status = format!(
                    "Filtered: {}/{} matching \"{}\"",
                    self.results.len(),
                    self.raw_results.len(),
                    self.filter.trim()
                );
            }
        }
    }

    /// Select all text in the active search/filter box (Ctrl+A).
    pub fn input_select_all(&mut self) {
        if !self.active_input().is_empty() {
            self.input_end();
            self.input_selected_all = true;
        }
    }

    fn clear_active_input(&mut self) {
        if self.is_filtering() {
            self.filter.clear();
            self.filter_cursor = 0;
        } else {
            self.query.clear();
            self.cursor = 0;
        }
        self.input_selected_all = false;
    }

    pub fn input_insert(&mut self, c: char) {
        if self.input_selected_all {
            self.clear_active_input();
        }
        if self.is_filtering() {
            let byte = Self::active_byte(&self.filter, self.filter_cursor);
            self.filter.insert(byte, c);
            self.filter_cursor += 1;
            self.after_filter_edit();
        } else {
            let byte = Self::active_byte(&self.query, self.cursor);
            self.query.insert(byte, c);
            self.cursor += 1;
        }
    }

    /// Delete the character before the cursor (Backspace), or clear all if selected.
    pub fn input_backspace(&mut self) {
        if self.input_selected_all {
            self.clear_active_input();
            self.after_filter_edit();
            return;
        }
        if self.is_filtering() {
            if self.filter_cursor == 0 {
                return;
            }
            self.filter_cursor -= 1;
            let byte = Self::active_byte(&self.filter, self.filter_cursor);
            self.filter.remove(byte);
            self.after_filter_edit();
        } else {
            if self.cursor == 0 {
                return;
            }
            self.cursor -= 1;
            let byte = Self::active_byte(&self.query, self.cursor);
            self.query.remove(byte);
        }
    }

    /// Delete the character under the cursor (Delete), or clear all if selected.
    pub fn input_delete(&mut self) {
        if self.input_selected_all {
            self.clear_active_input();
            self.after_filter_edit();
            return;
        }
        if self.is_filtering() {
            if self.filter_cursor >= self.filter.chars().count() {
                return;
            }
            let byte = Self::active_byte(&self.filter, self.filter_cursor);
            self.filter.remove(byte);
            self.after_filter_edit();
        } else {
            if self.cursor >= self.query.chars().count() {
                return;
            }
            let byte = Self::active_byte(&self.query, self.cursor);
            self.query.remove(byte);
        }
    }

    pub fn input_left(&mut self) {
        if self.input_selected_all {
            self.input_selected_all = false;
            self.input_home();
            return;
        }
        if self.is_filtering() {
            self.filter_cursor = self.filter_cursor.saturating_sub(1);
        } else {
            self.cursor = self.cursor.saturating_sub(1);
        }
    }

    pub fn input_right(&mut self) {
        if self.input_selected_all {
            self.input_selected_all = false;
            self.input_end();
            return;
        }
        if self.is_filtering() {
            if self.filter_cursor < self.filter.chars().count() {
                self.filter_cursor += 1;
            }
        } else if self.cursor < self.query.chars().count() {
            self.cursor += 1;
        }
    }

    pub fn input_home(&mut self) {
        self.input_selected_all = false;
        if self.is_filtering() {
            self.filter_cursor = 0;
        } else {
            self.cursor = 0;
        }
    }

    pub fn input_end(&mut self) {
        self.input_selected_all = false;
        if self.is_filtering() {
            self.filter_cursor = self.filter.chars().count();
        } else {
            self.cursor = self.query.chars().count();
        }
    }

    pub fn selected(&self) -> Option<&SearchResult> {
        self.table_state.selected().and_then(|i| self.results.get(i))
    }

    pub fn select_next(&mut self) {
        if self.results.is_empty() {
            return;
        }
        let i = match self.table_state.selected() {
            Some(i) => (i + 1).min(self.results.len() - 1),
            None => 0,
        };
        self.user_moved_selection = true;
        self.table_state.select(Some(i));
    }

    pub fn select_prev(&mut self) {
        if self.results.is_empty() {
            return;
        }
        let i = self.table_state.selected().map(|i| i.saturating_sub(1)).unwrap_or(0);
        self.user_moved_selection = true;
        self.table_state.select(Some(i));
    }

    pub fn select_page(&mut self, delta: isize) {
        if self.results.is_empty() {
            return;
        }
        let cur = self.table_state.selected().unwrap_or(0) as isize;
        // saturating_add so callers can pass isize::MAX/MIN to jump to an end.
        let next = cur.saturating_add(delta).clamp(0, self.results.len() as isize - 1);
        self.user_moved_selection = next != 0;
        self.table_state.select(Some(next as usize));
    }

    /// Kick off a fetch for the current category / query and bump the generation so
    /// in-flight older requests are ignored when they return.
    pub fn fetch(&mut self) {
        self.generation += 1;
        let generation = self.generation;
        let category = self.category;
        let sources = self.active_sources();
        let tx = self.tx.clone();
        let query = self.query.trim().to_string();

        if category == Category::All && query.is_empty() {
            self.raw_results.clear();
            self.results.clear();
            self.verified.clear();
            self.user_moved_selection = false;
            self.loading = false;
            self.scraping = false;
            self.status = "Type a query and press Enter — or pick a category with ← / →".into();
            return;
        }

        self.loading = true;
        self.scraping = false;
        self.verified.clear();
        self.user_moved_selection = false;
        self.status = match category {
            Category::All => format!("Searching for \"{query}\"…"),
            c => format!("Browsing {}…", c.title()),
        };

        tokio::spawn(async move {
            let res = match category.source_category() {
                None => sources::search_all(&sources, &query).await,
                Some(c) => sources::browse_all(&sources, c).await,
            };
            let res = res.map_err(|e| e.to_string());
            let _ = tx.send(Msg::Results(generation, category, res));
        });
    }

    /// Apply a settled fetch result.
    pub fn apply_results(
        &mut self,
        generation: u64,
        category: Category,
        res: Result<Aggregate, String>,
    ) {
        if generation != self.generation {
            return; // stale response
        }
        self.loading = false;
        self.scraping = false;
        self.verified.clear();
        self.user_moved_selection = false;
        match res {
            Ok(agg) => {
                self.raw_results = agg.results;
                self.rebuild_view(None);
                if self.raw_results.is_empty() {
                    self.table_state.select(None);
                    self.status = "No results found".into();
                } else {
                    let scope = match category {
                        Category::All => format!("\"{}\"", self.query.trim()),
                        c => c.title().to_string(),
                    };
                    self.status = format!("{} results for {}", self.raw_results.len(), scope);
                    if self.live_counts {
                        self.scraping = true;
                        self.status.push_str(" · checking live SE/LE…");
                    }
                }
                for (source, _) in &agg.errors {
                    self.status.push_str(&format!(" · {source} failed"));
                }
            }
            Err(e) => {
                self.raw_results.clear();
                self.results.clear();
                self.table_state.select(None);
                self.status = format!("Error: {e}");
            }
        }
    }

    /// Spawn background UDP/HTTP tracker scraping for the current results.
    pub fn spawn_scrape(&self) {
        if !self.scraping || self.raw_results.is_empty() {
            return;
        }
        let generation = self.generation;
        let snapshot = self.raw_results.clone();
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let stats = scrape::scrape_results(&snapshot).await;
            let _ = tx.send(Msg::Scraped(generation, stats));
        });
    }

    /// Apply live tracker scrape counts and re-sort.
    ///
    /// Keeps selection pinned to the top item (row 0, offset 0) unless the user
    /// explicitly moved away before the scrape completed.
    pub fn apply_scraped(&mut self, generation: u64, stats: HashMap<String, SwarmStats>) {
        if generation != self.generation {
            return; // stale response
        }
        self.scraping = false;
        let follow_hash = if self.user_moved_selection {
            self.selected().map(|t| t.info_hash.to_lowercase())
        } else {
            None
        };
        self.verified = scrape::apply_stats(&mut self.raw_results, &stats);
        self.rebuild_view(follow_hash);
        if !self.raw_results.is_empty() {
            if self.verified.is_empty() {
                self.status = format!("{} results · live scrape unavailable", self.results.len());
            } else {
                self.status = format!(
                    "{}/{} shown · {} verified live",
                    self.results.len(),
                    self.raw_results.len(),
                    self.verified.len()
                );
            }
        }
    }

    /// Cycle the sort order (`SE` → `Size` → `Date` → `LE`).
    pub fn cycle_sort(&mut self) {
        self.sort_by = order::next(self.sort_by);
        self.rebuild_view(None);
        self.user_moved_selection = false;
        self.status = format!("Sorted by {}", order::label(self.sort_by));
    }

    /// Toggle hiding torrents without seeders.
    pub fn toggle_hide_dead(&mut self) {
        self.hide_dead = !self.hide_dead;
        self.rebuild_view(None);
        self.user_moved_selection = false;
        let hidden = self.raw_results.len().saturating_sub(self.results.len());
        self.status = if self.hide_dead {
            format!("Hiding dead torrents ({hidden} hidden)")
        } else {
            format!("Showing all {} results", self.results.len())
        };
    }

    /// Rebuild `self.results` from `self.raw_results` applying `hide_dead`,
    /// local category filtering, and `sort_by`. When `follow_hash` is `None`,
    /// resets selection and scroll offset to the top item.
    fn rebuild_view(&mut self, follow_hash: Option<String>) {
        let verified = &self.verified;
        let hide_dead = self.hide_dead;
        let needle = if self.is_filtering() {
            let trimmed = self.filter.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_lowercase())
        } else {
            None
        };
        self.results = self
            .raw_results
            .iter()
            .filter(|r| {
                if hide_dead && r.seeders == 0 {
                    return false;
                }
                if let Some(q) = &needle {
                    let matches_name = r.name.to_lowercase().contains(q);
                    let matches_uploader =
                        r.uploader.as_deref().is_some_and(|u| u.to_lowercase().contains(q));
                    let matches_source = r.source.to_lowercase().contains(q);
                    if !(matches_name || matches_uploader || matches_source) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect();

        let sort_by = self.sort_by;
        self.results.sort_by(|a, b| order::compare(sort_by, verified, a, b));

        if self.results.is_empty() {
            self.table_state.select(None);
            *self.table_state.offset_mut() = 0;
        } else if let Some(hash) = follow_hash {
            let idx =
                self.results.iter().position(|r| r.info_hash.eq_ignore_ascii_case(&hash)).unwrap_or(0);
            self.table_state.select(Some(idx));
            if idx == 0 {
                *self.table_state.offset_mut() = 0;
            }
        } else {
            self.table_state.select(Some(0));
            *self.table_state.offset_mut() = 0;
        }
    }

    /// Whether a torrent's SE/LE counts were verified by a live tracker scrape.
    pub fn is_verified(&self, info_hash: &str) -> bool {
        self.verified.contains(&info_hash.to_lowercase())
    }

    pub fn set_category(&mut self, category: Category) {
        if self.category != category {
            self.category = category;
            self.filter.clear();
            self.filter_cursor = 0;
            if self.focus == Focus::Search {
                self.focus_set(Focus::Results);
            }
            self.fetch();
        }
    }

    pub fn next_category(&mut self, delta: isize) {
        self.set_category(self.category.cycle(delta));
    }

    /// Start downloading the highlighted torrent, or update the status if it is
    /// already downloading / the session failed to start.
    pub fn download_selected(&mut self) {
        let Some(t) = self.selected() else {
            self.status = "Nothing selected to download".into();
            return;
        };
        let hash = t.info_hash.to_lowercase();
        let name = t.name.clone();
        let magnet = t.magnet();

        if self.downloads.iter().any(|d| d.hash == hash) {
            self.status = format!("Already downloading: {name}");
            return;
        }
        if self.dry_run {
            self.status = format!("Dry run: would download {name} to {}", self.output_dir.display());
            return;
        }
        let Some(session) = self.session.clone() else {
            self.status = "Torrent session unavailable — cannot download".into();
            return;
        };

        self.cancelled.remove(&hash);
        self.downloads.push(Download {
            hash: hash.clone(),
            name,
            downloaded: 0,
            total: 0,
            speed: 0.0,
            peers_live: 0,
            peers_seen: 0,
            eta_secs: None,
            state: DlState::Queued,
        });
        self.status = format!("Downloading → {}", self.output_dir.display());
        spawn_download(session, magnet, hash, self.tx.clone());
    }

    /// Add a download, or ask first if it would overwrite files.
    pub fn on_exists(&mut self, prepared: Prepared) {
        if self.cancelled.remove(&prepared.hash).is_none() {
            self.pending.insert(prepared.hash.clone(), prepared);
        }
    }

    /// Ask the next open question, unless another popup is waiting.
    pub fn ask_pending(&mut self) {
        if self.confirm.is_none() {
            let next = self.downloads.iter().find(|d| self.pending.contains_key(&d.hash));
            self.confirm = next.map(|d| Confirm::Overwrite(d.hash.clone()));
        }
    }

    /// The answer to [`Confirm::Overwrite`].
    pub fn answer_overwrite(&mut self, hash: &str, overwrite: bool) {
        let Some(prepared) = self.pending.remove(hash) else {
            return;
        };
        if !overwrite {
            self.downloads.retain(|d| d.hash != hash);
            self.clamp_dl_selection();
            self.status = format!("Kept the files of {}", prepared.name);
        } else if let Some(session) = self.session.clone() {
            self.status = format!("Downloading → {}", prepared.folder.display());
            spawn_start(session, prepared, true, self.tx.clone());
        }
    }

    /// Open the highlighted torrent's magnet link in the system's default
    /// BitTorrent client (e.g. qBittorrent).
    pub fn open_magnet_external(&mut self, ctx: &Ctx) {
        let Some(t) = self.selected() else {
            self.status = "Nothing selected to open".into();
            return;
        };
        let magnet = t.magnet();
        self.status = if self.dry_run {
            "Dry run: would open the magnet link with xdg-open".into()
        } else if !ctx.have("xdg-open") {
            "xdg-open is not installed".into()
        } else if ctx.shell(&format!("setsid -f xdg-open {DETACHED}")).args(["lm", &magnet]).ok() {
            "Opened magnet with xdg-open".into()
        } else {
            "Failed to launch xdg-open".into()
        };
    }

    /// Stream the highlighted torrent's largest file into the player, in a
    /// separate `lm` so it goes on when this one is closed.
    pub fn stream_selected(&mut self, ctx: &Ctx) {
        let Some(t) = self.selected() else {
            self.status = "Nothing selected to stream".into();
            return;
        };
        let magnet = t.magnet();
        let name = t.name.clone();
        if self.dry_run {
            self.status = format!("Dry run: would play {name} with {}", self.player);
            return;
        }
        if let Err(e) = play::check_player(ctx, &self.player) {
            self.status = format!("{e:#}");
            return;
        }
        if !ctx.have("lm") {
            self.status = "Cannot stream: lm is not in PATH".into();
            return;
        }
        let mut cmd = ctx.shell(&format!("setsid -f lm {DETACHED}")).arg("lm");
        if let Some(repo) = &ctx.opts.repo {
            cmd = cmd.arg("--repo").arg(repo);
        }
        if let Some(host) = &ctx.opts.host {
            cmd = cmd.arg("--host").arg(host);
        }
        self.status = if cmd.args(["torrent", "play", &magnet]).ok() {
            format!("Fetching {name} for {}…", self.player)
        } else {
            "Cannot start the stream".into()
        };
    }

    /// Copy the highlighted torrent's magnet link to the system clipboard.
    pub fn copy_magnet(&mut self, ctx: &Ctx) {
        let Some(t) = self.selected() else {
            self.status = "Nothing selected to copy".into();
            return;
        };
        if self.dry_run {
            self.status = "Dry run: would copy the magnet link".into();
            return;
        }
        self.status = match super::clipboard::copy(ctx, &t.magnet()) {
            Ok(()) => "Magnet link copied to clipboard".into(),
            Err(e) => format!("Copy failed: {e}"),
        };
    }

    /// Merge a session snapshot: update known downloads, append new ones
    /// (e.g. restored from the previous run) and drop ones the session no
    /// longer has. Queued downloads and failed adds live only in the UI, so
    /// they are kept until they show up or are removed.
    pub fn on_downloads(&mut self, snapshot: Vec<Download>) {
        let mut seen = Vec::with_capacity(snapshot.len());
        for snap in snapshot {
            if let Some(delete_files) = self.cancelled.remove(&snap.hash) {
                // Removed while still queued: drop it now that it exists.
                if let Some(session) = self.session.clone() {
                    spawn_remove(session, snap.hash, delete_files, self.tx.clone());
                }
                continue;
            }
            seen.push(snap.hash.clone());
            match self.downloads.iter_mut().find(|d| d.hash == snap.hash) {
                Some(d) => *d = snap,
                None => self.downloads.push(snap),
            }
        }
        self.downloads.retain(|d| {
            seen.contains(&d.hash) || matches!(d.state, DlState::Queued | DlState::Error(_))
        });
        self.clamp_dl_selection();
    }

    pub fn on_download_error(&mut self, hash: String, err: String) {
        if let Some(d) = self.downloads.iter_mut().find(|d| d.hash == hash) {
            d.state = DlState::Error(err);
        }
    }

    /// Number of downloads still running.
    pub fn active_downloads(&self) -> usize {
        self.downloads.iter().filter(|d| d.is_active()).count()
    }

    /// The download for a search result's info hash, if any.
    pub fn download_for(&self, info_hash: &str) -> Option<&Download> {
        let hash = info_hash.to_lowercase();
        self.downloads.iter().find(|d| d.hash == hash)
    }

    // --- downloads panel ---------------------------------------------------

    /// Move keyboard focus between the results and the downloads panel.
    pub fn toggle_focus(&mut self) {
        match self.focus {
            Focus::Downloads => self.focus_set(Focus::Results),
            _ if self.downloads.is_empty() => {
                self.status = "No downloads yet".into();
                self.focus_set(Focus::Results);
            }
            _ => self.focus_set(Focus::Downloads),
        }
        self.clamp_dl_selection();
    }

    fn clamp_dl_selection(&mut self) {
        self.dl_selected = self.dl_selected.min(self.downloads.len().saturating_sub(1));
        if self.downloads.is_empty() && self.focus == Focus::Downloads {
            self.focus = Focus::Results;
        }
    }

    pub fn selected_download(&self) -> Option<&Download> {
        self.downloads.get(self.dl_selected)
    }

    pub fn dl_select_next(&mut self) {
        if self.dl_selected + 1 < self.downloads.len() {
            self.dl_selected += 1;
        }
    }

    pub fn dl_select_prev(&mut self) {
        self.dl_selected = self.dl_selected.saturating_sub(1);
    }

    /// Pause the selected download, or resume it if paused.
    pub fn toggle_pause_selected(&mut self) {
        let Some(d) = self.downloads.get_mut(self.dl_selected) else {
            return;
        };
        let pause = match d.state {
            DlState::Downloading | DlState::Initializing => true,
            DlState::Paused => false,
            DlState::Queued => {
                self.status = "Still fetching metadata — try again in a moment".into();
                return;
            }
            DlState::Done => {
                self.status = "Download already complete".into();
                return;
            }
            DlState::Error(_) => {
                self.status = "Download failed — remove it and retry".into();
                return;
            }
        };
        let Some(session) = self.session.clone() else {
            return;
        };
        // Optimistic update; the next snapshot confirms it.
        d.state = if pause { DlState::Paused } else { DlState::Downloading };
        d.speed = 0.0;
        self.status = format!("{} {}", if pause { "Paused" } else { "Resumed" }, d.name);
        spawn_pause(session, d.hash.clone(), pause, self.tx.clone());
    }

    /// Ask whether to remove the selected download.
    pub fn request_remove_selected(&mut self) {
        if let Some(d) = self.selected_download() {
            self.confirm = Some(Confirm::Remove(d.hash.clone()));
        }
    }

    /// Remove a download from the panel and the session; `delete_files` also
    /// deletes what was downloaded so far.
    pub fn remove_download(&mut self, hash: &str, delete_files: bool) {
        let Some(pos) = self.downloads.iter().position(|d| d.hash == hash) else {
            return;
        };
        let d = self.downloads.remove(pos);
        self.clamp_dl_selection();
        self.status = format!("Removed {}{}", d.name, if delete_files { " and its files" } else { "" });
        if self.pending.remove(&d.hash).is_some() {
            // Never started, so there is nothing to drop.
        } else if d.state == DlState::Queued {
            // Not in the session yet: drop it once the magnet resolves.
            self.cancelled.insert(d.hash, delete_files);
        } else if let Some(session) = self.session.clone() {
            spawn_remove(session, d.hash, delete_files, self.tx.clone());
        }
    }

    /// Quit, asking first if downloads are still running.
    pub fn request_quit(&mut self) {
        if self.active_downloads() > 0 && self.confirm != Some(Confirm::Quit) {
            self.confirm = Some(Confirm::Quit);
        } else {
            self.should_quit = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::{ApiError, NyaaSource, TpbSource};
    use tokio::sync::mpsc;

    fn test_app() -> App {
        let (tx, _rx) = mpsc::unbounded_channel();
        App::new(
            vec![
                Arc::new(TpbSource::new(reqwest::Client::new())),
                Arc::new(NyaaSource::new(reqwest::Client::new())),
            ],
            None,
            true,
            PathBuf::from("/nonexistent"),
            tx,
        )
    }

    fn torrent(id: &str, name: &str) -> SearchResult {
        SearchResult {
            source: "tpb".into(),
            id: id.into(),
            name: name.into(),
            info_hash: format!("{id:0>40}"),
            size: 1024,
            seeders: 10,
            leechers: 1,
            added: Some(1613347200),
            category: SourceCategory::Video,
            adult: false,
            uploader: Some("tester".into()),
            num_files: None,
            download_count: None,
            status: Some("vip".into()),
            descr: None,
            magnet: None,
        }
    }

    fn ok(results: Vec<SearchResult>) -> Result<Aggregate, String> {
        Ok(Aggregate { results, errors: Vec::new() })
    }

    #[test]
    fn category_tabs_map_to_source_categories() {
        assert_eq!(Category::All.source_category(), None);
        assert_eq!(Category::Games.source_category(), Some(SourceCategory::Games));
    }

    #[test]
    fn category_cycle_wraps_both_directions() {
        assert_eq!(Category::All.cycle(1), Category::Audio);
        assert_eq!(Category::All.cycle(-1), Category::Other);
        assert_eq!(Category::Other.cycle(1), Category::All);
        // Full loop returns to start.
        assert_eq!(Category::All.cycle(6), Category::All);
    }

    #[test]
    fn apply_results_populates_and_selects_first() {
        let mut app = test_app();
        let rows = vec![torrent("1", "First"), torrent("2", "Second")];
        app.apply_results(app.generation, Category::Video, ok(rows));
        assert_eq!(app.results.len(), 2);
        assert_eq!(app.table_state.selected(), Some(0));
        assert!(app.status.contains("2 results for Video"));
        assert!(!app.loading);
    }

    #[test]
    fn apply_results_reports_empty() {
        let mut app = test_app();
        app.apply_results(app.generation, Category::All, ok(vec![]));
        assert!(app.results.is_empty());
        assert_eq!(app.table_state.selected(), None);
        assert_eq!(app.status, "No results found");
    }

    #[test]
    fn apply_results_flags_failed_sources() {
        let mut app = test_app();
        let agg = Aggregate {
            results: vec![torrent("1", "Movie")],
            errors: vec![("nyaa", ApiError::RateLimited)],
        };
        app.apply_results(app.generation, Category::Video, Ok(agg));
        assert_eq!(app.results.len(), 1);
        assert!(app.status.ends_with("· nyaa failed"));
    }

    #[test]
    fn cycle_source_walks_each_source_then_all() {
        let mut app = test_app();
        assert_eq!(app.active_sources().len(), 2);
        assert_eq!(app.source_scope(), "All sources");
        app.cycle_source();
        assert_eq!(app.source_scope(), "TPB");
        assert_eq!(app.active_sources().len(), 1);
        app.cycle_source();
        assert_eq!(app.source_scope(), "Nyaa");
        app.cycle_source();
        assert_eq!(app.source_filter, None);
        // Nothing to fetch with an empty query, so the status names the scope.
        assert_eq!(app.status, "Source: All sources");
    }

    #[test]
    fn apply_results_ignores_stale_generation() {
        let mut app = test_app();
        app.generation = 5;
        app.apply_results(4, Category::All, ok(vec![torrent("1", "Late")]));
        assert!(app.results.is_empty());
    }

    #[test]
    fn apply_results_surfaces_errors() {
        let mut app = test_app();
        app.apply_results(app.generation, Category::All, Err("boom".into()));
        assert!(app.results.is_empty());
        assert!(app.status.starts_with("Error:"));
    }

    #[test]
    fn selection_stays_within_bounds() {
        let mut app = test_app();
        let rows = (0..3).map(|i| torrent(&i.to_string(), "T")).collect();
        app.apply_results(app.generation, Category::Video, ok(rows));

        app.select_next(); // 0 -> 1
        app.select_next(); // 1 -> 2
        app.select_next(); // clamp at 2
        assert_eq!(app.table_state.selected(), Some(2));

        app.select_prev(); // 2 -> 1
        assert_eq!(app.table_state.selected(), Some(1));

        app.select_page(isize::MAX); // jump to bottom
        assert_eq!(app.table_state.selected(), Some(2));

        app.select_page(-(isize::MAX)); // jump to top
        assert_eq!(app.table_state.selected(), Some(0));
    }

    #[test]
    fn download_without_session_reports_status() {
        let mut app = test_app();
        app.apply_results(app.generation, Category::Video, ok(vec![torrent("1", "Movie")]));
        app.download_selected();
        // No session was created, so nothing is enqueued.
        assert!(app.downloads.is_empty());
        assert!(app.status.contains("session unavailable"));
    }

    #[test]
    fn input_edits_at_cursor_position() {
        let mut app = test_app();
        for c in "ubuntu".chars() {
            app.input_insert(c);
        }
        assert_eq!(app.query, "ubuntu");
        assert_eq!(app.cursor, 6);

        // Move left twice and insert in the middle.
        app.input_left();
        app.input_left();
        assert_eq!(app.cursor, 4);
        app.input_insert('X');
        assert_eq!(app.query, "ubunXtu");
        assert_eq!(app.cursor, 5);

        // Backspace removes the char before the cursor (the 'X').
        app.input_backspace();
        assert_eq!(app.query, "ubuntu");
        assert_eq!(app.cursor, 4);

        // Delete removes the char under the cursor ('t').
        app.input_delete();
        assert_eq!(app.query, "ubunu");
        assert_eq!(app.cursor, 4);
    }

    #[test]
    fn input_cursor_movement_clamps_at_bounds() {
        let mut app = test_app();
        for c in "ab".chars() {
            app.input_insert(c);
        }
        app.input_home();
        assert_eq!(app.cursor, 0);
        app.input_left(); // already at start — no underflow
        assert_eq!(app.cursor, 0);
        app.input_backspace(); // nothing before cursor — no-op
        assert_eq!(app.query, "ab");

        app.input_end();
        assert_eq!(app.cursor, 2);
        app.input_right(); // already at end — stays
        assert_eq!(app.cursor, 2);
        app.input_delete(); // nothing under cursor — no-op
        assert_eq!(app.query, "ab");
    }

    #[test]
    fn input_handles_multibyte_chars() {
        let mut app = test_app();
        for c in "café".chars() {
            app.input_insert(c);
        }
        assert_eq!(app.cursor, 4);
        // Deleting 'é' (a multibyte char) must not panic or corrupt the string.
        app.input_backspace();
        assert_eq!(app.query, "caf");
    }

    fn download(hash: &str, state: DlState) -> Download {
        Download {
            hash: hash.into(),
            name: hash.to_uppercase(),
            downloaded: 50,
            total: 100,
            speed: 1.0,
            peers_live: 3,
            peers_seen: 10,
            eta_secs: Some(50),
            state,
        }
    }

    #[test]
    fn download_snapshots_track_active_count() {
        let mut app = test_app();
        app.on_downloads(vec![
            download("a", DlState::Downloading),
            download("b", DlState::Done),
            download("c", DlState::Paused),
        ]);
        assert_eq!(app.downloads.len(), 3);
        assert_eq!(app.active_downloads(), 1);
    }

    #[test]
    fn snapshots_keep_queued_and_drop_vanished_downloads() {
        let mut app = test_app();
        app.downloads = vec![
            download("queued", DlState::Queued),
            download("failed", DlState::Error("boom".into())),
            download("gone", DlState::Downloading),
            download("live", DlState::Initializing),
        ];
        app.on_downloads(vec![
            download("live", DlState::Downloading),
            download("restored", DlState::Paused),
        ]);
        let hashes: Vec<_> = app.downloads.iter().map(|d| d.hash.as_str()).collect();
        assert_eq!(hashes, vec!["queued", "failed", "live", "restored"]);
        assert_eq!(app.downloads[2].state, DlState::Downloading);
    }

    #[test]
    fn download_for_matches_hash_case_insensitively() {
        let mut app = test_app();
        app.on_downloads(vec![download("abcdef", DlState::Downloading)]);
        assert!(app.download_for("ABCDEF").is_some());
        assert!(app.download_for("012345").is_none());
    }

    #[test]
    fn focus_moves_to_downloads_only_when_there_are_some() {
        let mut app = test_app();
        app.toggle_focus();
        assert_eq!(app.focus, Focus::Results);
        assert_eq!(app.status, "No downloads yet");

        app.on_downloads(vec![download("a", DlState::Downloading)]);
        app.toggle_focus();
        assert_eq!(app.focus, Focus::Downloads);
        app.toggle_focus();
        assert_eq!(app.focus, Focus::Results);
    }

    #[test]
    fn download_selection_stays_within_bounds() {
        let mut app = test_app();
        app.on_downloads(vec![download("a", DlState::Downloading), download("b", DlState::Downloading)]);
        app.dl_select_prev();
        assert_eq!(app.dl_selected, 0);
        app.dl_select_next();
        app.dl_select_next();
        assert_eq!(app.dl_selected, 1);
        // The selected row vanishing pulls the selection back in range.
        app.on_downloads(vec![download("a", DlState::Downloading)]);
        assert_eq!(app.dl_selected, 0);
    }

    #[test]
    fn pause_toggle_refuses_unpausable_states() {
        let mut app = test_app();
        app.downloads = vec![download("q", DlState::Queued)];
        app.toggle_pause_selected();
        assert!(app.status.contains("metadata"));
        assert_eq!(app.downloads[0].state, DlState::Queued);

        app.downloads = vec![download("d", DlState::Done)];
        app.toggle_pause_selected();
        assert!(app.status.contains("complete"));
    }

    #[test]
    fn removing_a_queued_download_cancels_it() {
        let mut app = test_app();
        app.downloads = vec![download("q", DlState::Queued)];
        app.request_remove_selected();
        assert_eq!(app.confirm, Some(Confirm::Remove("q".into())));
        app.remove_download("q", true);
        assert!(app.downloads.is_empty());
        assert_eq!(app.cancelled.get("q"), Some(&true));

        // When it later shows up in the session it is not listed again.
        app.on_downloads(vec![download("q", DlState::Initializing)]);
        assert!(app.downloads.is_empty());
        assert!(app.cancelled.is_empty());
    }

    #[test]
    fn quitting_with_active_downloads_asks_first() {
        let mut app = test_app();
        app.request_quit();
        assert!(app.should_quit, "nothing running: quit straight away");

        let mut app = test_app();
        app.on_downloads(vec![download("a", DlState::Downloading)]);
        app.request_quit();
        assert!(!app.should_quit);
        assert_eq!(app.confirm, Some(Confirm::Quit));
        // Asking again (e.g. a second Ctrl+C) forces the quit.
        app.request_quit();
        assert!(app.should_quit);
    }

    #[test]
    fn apply_scraped_stays_on_top_unless_user_moved() {
        let mut app = test_app();
        let fake =
            SearchResult { info_hash: "1".repeat(40), seeders: 10000, ..torrent("fake", "Fake Dead") };
        let real =
            SearchResult { info_hash: "2".repeat(40), seeders: 50, ..torrent("real", "Real Live") };
        app.apply_results(app.generation, Category::All, ok(vec![fake, real]));
        let mut stats = HashMap::new();
        stats.insert("1".repeat(40), SwarmStats { seeders: 0, completed: 0, leechers: 1 });
        stats.insert("2".repeat(40), SwarmStats { seeders: 80, completed: 200, leechers: 5 });

        app.apply_scraped(app.generation, stats);
        assert_eq!(app.results[0].name, "Real Live");
        assert_eq!(app.table_state.selected(), Some(0));
        assert_eq!(app.table_state.offset(), 0);
        assert_eq!(app.selected().unwrap().name, "Real Live");
    }

    #[test]
    fn apply_scraped_follows_user_selection_and_hide_dead_filters() {
        let mut app = test_app();
        let fake =
            SearchResult { info_hash: "1".repeat(40), seeders: 10000, ..torrent("fake", "Fake Dead") };
        let real = SearchResult {
            info_hash: "2".repeat(40),
            seeders: 50,
            size: 5000,
            added: Some(1_700_000_000),
            ..torrent("real", "Real Live")
        };
        let small = SearchResult {
            info_hash: "3".repeat(40),
            seeders: 20,
            size: 9000,
            added: Some(1_800_000_000),
            ..torrent("small", "Bigger Newer")
        };
        app.apply_results(app.generation, Category::All, ok(vec![fake, real, small]));
        app.select_next(); // user selects row 1 ("Real Live")
        let mut stats = HashMap::new();
        stats.insert("1".repeat(40), SwarmStats::default());
        stats.insert("2".repeat(40), SwarmStats { seeders: 80, completed: 0, leechers: 5 });
        stats.insert("3".repeat(40), SwarmStats { seeders: 20, completed: 0, leechers: 9 });
        app.apply_scraped(app.generation, stats);
        // Followed user's selection to new index 0 ("Real Live").
        assert_eq!(app.selected().unwrap().name, "Real Live");

        // Hide dead removes "Fake Dead" and restores it when toggled off.
        app.toggle_hide_dead();
        assert_eq!(app.results.len(), 2);
        app.toggle_hide_dead();
        assert_eq!(app.results.len(), 3);

        // Sort cycles SE -> Size -> Date -> LE.
        app.cycle_sort();
        assert_eq!(app.sort_by, TorrentSort::Size);
        assert_eq!(app.results[0].name, "Bigger Newer");
        app.cycle_sort();
        assert_eq!(app.sort_by, TorrentSort::Date);
        assert_eq!(app.results[0].name, "Bigger Newer");
        app.cycle_sort();
        assert_eq!(app.sort_by, TorrentSort::Leechers);
        assert_eq!(app.results[0].name, "Bigger Newer");
        app.cycle_sort();
        assert_eq!(app.sort_by, TorrentSort::Seeders);
        assert_eq!(app.results[0].name, "Real Live");
    }

    #[test]
    fn focus_cycle_wraps_across_all_panels() {
        let mut app = test_app();
        assert_eq!(app.focus, Focus::Search);

        // Without downloads: Search -> Categories -> Results -> Search.
        app.focus_cycle(1);
        assert_eq!(app.focus, Focus::Categories);
        assert_eq!(app.input_mode, InputMode::Normal);
        app.focus_cycle(1);
        assert_eq!(app.focus, Focus::Results);
        app.focus_cycle(1);
        assert_eq!(app.focus, Focus::Search);
        assert_eq!(app.input_mode, InputMode::Editing);

        // Reverse wraps from Search -> Results.
        app.focus_cycle(-1);
        assert_eq!(app.focus, Focus::Results);

        // With downloads: includes Downloads between Results and Search.
        app.on_downloads(vec![download("d1", DlState::Downloading)]);
        app.focus_cycle(1);
        assert_eq!(app.focus, Focus::Downloads);
        app.focus_cycle(1);
        assert_eq!(app.focus, Focus::Search);
        app.focus_cycle(-1);
        assert_eq!(app.focus, Focus::Downloads);
    }

    #[test]
    fn category_filter_updates_results_live_without_touching_query() {
        let mut app = test_app();
        app.query = "linux".into();
        app.category = Category::Video;
        let rows = vec![
            torrent("1", "Gladiator 2000"),
            torrent("2", "Ubuntu Tutorial"),
            torrent("3", "Debian Guide"),
        ];
        app.apply_results(app.generation, Category::Video, ok(rows));
        assert_eq!(app.results.len(), 3);

        for c in "ubun".chars() {
            app.input_insert(c);
        }
        assert_eq!(app.query, "linux");
        assert_eq!(app.filter, "ubun");
        assert_eq!(app.results.len(), 1);
        assert_eq!(app.results[0].name, "Ubuntu Tutorial");

        // Clearing filter restores all loaded rows.
        for _ in 0..4 {
            app.input_backspace();
        }
        assert_eq!(app.results.len(), 3);
    }

    #[test]
    fn ctrl_a_select_all_replaces_or_clears_text() {
        let mut app = test_app();
        for c in "gladiator".chars() {
            app.input_insert(c);
        }
        app.input_select_all();
        assert!(app.input_selected_all);

        // Typing replaces the whole selection.
        app.input_insert('x');
        assert!(!app.input_selected_all);
        assert_eq!(app.query, "x");
        assert_eq!(app.cursor, 1);

        // Backspace clears the whole selection.
        app.input_insert('y');
        app.input_select_all();
        app.input_backspace();
        assert_eq!(app.query, "");
        assert_eq!(app.cursor, 0);
        assert!(!app.input_selected_all);

        // Arrow left jumps to start and clears selection.
        for c in "abc".chars() {
            app.input_insert(c);
        }
        app.input_select_all();
        app.input_left();
        assert!(!app.input_selected_all);
        assert_eq!(app.cursor, 0);
        assert_eq!(app.query, "abc");
    }
}
