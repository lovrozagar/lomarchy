use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use indicatif::{ProgressBar, ProgressStyle};
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig,
};
use lm_core::{Ctx, Exit};
use owo_colors::OwoColorize;
use serde_json::json;

use crate::format::{clean, size};

pub enum Input {
    Magnet(String),
    /// The contents of a `.torrent` file.
    Bytes(Vec<u8>),
}

/// A torrent whose file list is known, but which is not on disk yet.
#[derive(Clone, Debug, Default)]
pub struct Prepared {
    pub name: String,
    pub hash: String,
    /// Where the files go: a folder of its own if there are several.
    pub folder: PathBuf,
    /// Paths below `folder`, with sizes.
    pub files: Vec<(PathBuf, u64)>,
    torrent: Vec<u8>,
    peers: Vec<SocketAddr>,
}

impl Prepared {
    pub fn size(&self) -> u64 {
        self.files.iter().map(|(_, size)| size).sum()
    }

    /// Files that a download would check and, where they differ, overwrite.
    pub fn existing(&self) -> Vec<PathBuf> {
        let paths = self.files.iter().map(|(path, _)| self.folder.join(path));
        paths.filter(|path| path.symlink_metadata().is_ok()).collect()
    }
}

/// Options for every session. With `state`, unfinished downloads are kept there
/// and continue the next time.
pub fn session_options(state: Option<PathBuf>) -> SessionOptions {
    SessionOptions {
        // Tests must stay off the network.
        disable_dht: cfg!(test),
        // It would write to the cache folder, outside of our own state.
        disable_dht_persistence: true,
        fastresume: state.is_some(),
        persistence: state.map(|folder| SessionPersistenceConfig::Json { folder: Some(folder) }),
        ..Default::default()
    }
}

pub async fn session(folder: &Path, state: Option<PathBuf>) -> Result<Arc<Session>> {
    Session::new_with_opts(folder.to_path_buf(), session_options(state))
        .await
        .map_err(|e| anyhow!("cannot start the torrent engine: {e:#}"))
}

/// Finds out what is in a torrent. For a magnet link this waits for peers.
pub async fn prepare(session: &Arc<Session>, input: Input) -> Result<Prepared> {
    let add = match input {
        Input::Magnet(link) => AddTorrent::from_url(link),
        Input::Bytes(bytes) => AddTorrent::from_bytes(bytes),
    };
    let opts = AddTorrentOptions { list_only: true, ..Default::default() };
    let answer = session
        .add_torrent(add, Some(opts))
        .await
        .map_err(|e| anyhow!("cannot read this torrent: {e:#}"))?;
    let AddTorrentResponse::ListOnly(list) = answer else {
        bail!("this torrent is already being downloaded");
    };
    let mut files = Vec::new();
    for file in list.info.iter_file_details()? {
        files.push((file.filename.to_pathbuf()?, file.len));
    }
    let hash = list.info_hash.as_string();
    let name = list.info.name.as_ref().map(|name| String::from_utf8_lossy(name.as_ref()).into_owned());
    Ok(Prepared {
        name: name.filter(|name| !name.is_empty()).unwrap_or_else(|| hash.clone()),
        hash,
        folder: list.output_folder,
        files,
        torrent: list.torrent_bytes.to_vec(),
        peers: list.seen_peers,
    })
}

/// Starts the download, of one file if `only` is given. Files that are already
/// there are used and corrected if `overwrite` is set, else they are an error.
pub async fn start(
    session: &Arc<Session>,
    prepared: Prepared,
    only: Option<usize>,
    overwrite: bool,
) -> Result<Arc<ManagedTorrent>> {
    let opts = AddTorrentOptions {
        overwrite,
        only_files: only.map(|file| vec![file]),
        output_folder: Some(prepared.folder.to_string_lossy().into_owned()),
        initial_peers: Some(prepared.peers),
        ..Default::default()
    };
    session
        .add_torrent(AddTorrent::from_bytes(prepared.torrent), Some(opts))
        .await
        .map_err(|e| anyhow!("cannot start the download: {e:#}"))?
        .into_handle()
        .ok_or_else(|| anyhow!("the torrent engine did not start the download"))
}

/// Progress messages, which go to stderr.
pub struct Log {
    quiet: bool,
    color: bool,
}

impl Log {
    pub fn new(ctx: &Ctx) -> Self {
        let plain = ctx.opts.no_color || ctx.env("NO_COLOR").is_some_and(|value| !value.is_empty());
        Self { quiet: ctx.opts.quiet || ctx.opts.json, color: !plain && std::io::stderr().is_terminal() }
    }

    /// A line such as `:: name`.
    pub fn line(&self, mark: &str, text: &str) {
        if self.quiet {
            return;
        }
        let text = clean(text);
        if self.color {
            let mark = mark.truecolor(0, 232, 198);
            eprintln!("{} {}", mark.bold(), text.truecolor(130, 100, 255).bold());
        } else {
            eprintln!("{mark} {text}");
        }
    }
}

pub fn run(ctx: &Ctx, input: Input, output: &Path) -> Result<Exit> {
    let log = Log::new(ctx);
    let runtime = crate::runtime()?;
    if ctx.opts.dry_run && matches!(input, Input::Magnet(_)) {
        // The file list is only known after contacting peers.
        ctx.ui.info(format!("would download to {}", ctx.paths.tilde(output)));
        ctx.ui.json(&json!({ "folder": output, "downloaded": false }))?;
        return Ok(Exit::Ok);
    }
    // A relative folder would be stored as it is, so make it absolute.
    let output = std::path::absolute(output)?;
    let session = runtime.block_on(session(&output, None))?;
    if matches!(input, Input::Magnet(_)) {
        log.line("->", "asking peers for the file list; press Ctrl+C to stop");
    }
    let prepared = runtime.block_on(prepare(&session, input))?;
    let folder = clean(&ctx.paths.tilde(&prepared.folder));
    let existing = prepared.existing();
    let report = |downloaded: bool| {
        let files: Vec<_> = prepared
            .files
            .iter()
            .map(|(path, size)| json!({ "path": prepared.folder.join(path), "size": size }))
            .collect();
        json!({
            "name": prepared.name, "infoHash": prepared.hash, "folder": prepared.folder,
            "size": prepared.size(), "files": files, "downloaded": downloaded,
        })
    };
    log.line("::", &prepared.name);
    log.line("->", &format!("{folder} ({})", size(prepared.size())));
    if !existing.is_empty() {
        ctx.ui.warn(format!("{} of these files are already in {folder}:", existing.len()));
        for path in existing.iter().take(10) {
            ctx.ui.warn(clean(&ctx.paths.tilde(path)));
        }
        if existing.len() > 10 {
            ctx.ui.warn(format!("and {} more", existing.len() - 10));
        }
    }
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would download {} files to {folder}", prepared.files.len()));
        ctx.ui.json(&report(false))?;
        return Ok(Exit::Ok);
    }
    if !existing.is_empty()
        && !ctx.ui.confirm("Keep the parts that match this torrent and overwrite the rest?")?
    {
        ctx.ui.info("Nothing was changed");
        ctx.ui.json(&report(false))?;
        return Ok(Exit::Code(1));
    }

    let done = report(true);
    runtime.block_on(async {
        let handle = start(&session, prepared, None, !existing.is_empty()).await?;
        let bar = progress_bar(ctx);
        let progress = tokio::spawn(drive_progress(handle.clone(), bar.clone()));
        let result = handle.wait_until_completed().await;
        progress.abort();
        // The abort is the only error here.
        let _ = progress.await;
        bar.finish_and_clear();
        session.stop().await;
        result.map_err(|e| anyhow!("the download failed: {e:#}"))
    })?;
    log.line("✓", &format!("saved to {folder}"));
    ctx.ui.json(&done)?;
    Ok(Exit::Ok)
}

fn progress_bar(ctx: &Ctx) -> ProgressBar {
    if ctx.opts.quiet || ctx.opts.json {
        return ProgressBar::hidden();
    }
    let bar = ProgressBar::new(1);
    let plain = ctx.opts.no_color || ctx.env("NO_COLOR").is_some_and(|value| !value.is_empty());
    // 256-colour indices approximating the theme: teal 43, sky 45, orange 215,
    // muted 250 (indicatif's template syntax doesn't take truecolor RGB).
    let template = if plain {
        "  {spinner} [{elapsed_precise}] [{bar:32}] {bytes:>10}/{total_bytes} \
         {bytes_per_sec:>11}  ETA {eta}"
    } else {
        "  {spinner:.43} [{elapsed_precise:.250}] [{bar:32.43/238}] \
         {bytes:>10.45}/{total_bytes:.250} {bytes_per_sec:>11.215}  ETA {eta:.250}"
    };
    if let Ok(style) = ProgressStyle::with_template(template) {
        bar.set_style(style.progress_chars("━╸ ").tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"));
    }
    bar.enable_steady_tick(Duration::from_millis(100));
    bar
}

async fn drive_progress(handle: Arc<ManagedTorrent>, pb: ProgressBar) {
    let mut interval = tokio::time::interval(Duration::from_millis(500));
    loop {
        interval.tick().await;
        let stats = handle.stats();
        if stats.total_bytes > 0 && pb.length() != Some(stats.total_bytes) {
            pb.set_length(stats.total_bytes);
        }
        pb.set_position(stats.progress_bytes);
        if stats.finished {
            break;
        }
    }
}
