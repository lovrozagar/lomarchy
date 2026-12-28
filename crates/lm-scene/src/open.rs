//! Opening an app and waiting for its window.

use std::{
    collections::HashSet,
    thread::sleep,
    time::{Duration, Instant},
};

use clap::ValueEnum;
use lm_core::{Ctx, Failure, Result, bail};
use regex::Regex;
use serde::Serialize;

use crate::{
    apps::{App, Source},
    hypr::{self, Window},
};

const POLL: Duration = Duration::from_millis(100);
/// How long a new window has to show up before one that was already open, or one
/// that an installed app opened under another class, is taken instead.
const SETTLE: Duration = Duration::from_secs(2);

/// What to do when the app is already open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Running {
    /// Bring its window over
    Move,
    /// Open another window
    New,
    /// Do nothing
    Leave,
}

pub struct Request {
    pub workspace: Option<String>,
    pub title: Option<Regex>,
    pub running: Running,
    pub args: Vec<String>,
    pub wait: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Opened,
    Moved,
    Unchanged,
}

impl Request {
    fn fits(&self, app: &App, window: &Window) -> bool {
        app.owns(window) && self.title_fits(window)
    }

    fn title_fits(&self, window: &Window) -> bool {
        self.title.as_ref().is_none_or(|title| title.is_match(&window.title))
    }
}

/// Opens `app` and returns its window, which is None only in a dry run. The
/// workspace in front stays in front, unless the app itself changes that.
pub fn open(ctx: &Ctx, app: &App, request: &Request) -> Result<(Action, Option<Window>)> {
    let before = hypr::windows(ctx)?;
    let open = before.iter().find(|window| request.fits(app, window));
    if let Some(window) = open
        && request.args.is_empty()
        && request.running != Running::New
    {
        return bring(ctx, request, window.clone());
    }
    launch(ctx, app, &request.args)?;
    if ctx.opts.dry_run {
        return Ok((Action::Opened, None));
    }
    let mut window = wait(ctx, app, request, &before)?;
    if before.iter().any(|old| old.address == window.address) {
        return bring(ctx, request, window);
    }
    if let Some(workspace) = &request.workspace {
        place(ctx, &mut window, workspace)?;
    }
    Ok((Action::Opened, Some(window)))
}

/// Handles a window that was open before.
fn bring(ctx: &Ctx, request: &Request, mut window: Window) -> Result<(Action, Option<Window>)> {
    let mut action = Action::Unchanged;
    if request.running == Running::Move {
        let workspace = match &request.workspace {
            Some(workspace) => workspace.clone(),
            None => hypr::active_workspace(ctx)?,
        };
        if place(ctx, &mut window, &workspace)? {
            action = Action::Moved;
        }
    }
    Ok((action, Some(window)))
}

/// Puts a window on a workspace. Returns false if it is already there.
fn place(ctx: &Ctx, window: &mut Window, workspace: &str) -> Result<bool> {
    if window.workspace.selector() == workspace {
        return Ok(false);
    }
    hypr::move_to(ctx, window, workspace)?;
    window.workspace = hypr::Workspace::from_selector(workspace);
    Ok(true)
}

/// Starts the app in its own session, so it outlives `lm` and the terminal.
fn launch(ctx: &Ctx, app: &App, args: &[String]) -> Result<()> {
    if app.launch.trim().is_empty() {
        return Err(Failure::usage(format!("{} has no `launch` in windows.appsFile", app.name)));
    }
    if !args.is_empty() && matches!(app.source, Source::Installed { takes_args: false, .. }) {
        return Err(Failure::usage(format!("{} takes no arguments", app.name)));
    }
    let line = format!("exec >/dev/null 2>&1; {} \"$@\"", app.launch.trim());
    ctx.cmd("setsid").args(["--fork", "bash", "-c", &line, "lm"]).args(args).change().text()?;
    Ok(())
}

/// Waits for a window that is new, or that fits only now, such as a browser
/// window showing a new tab.
fn wait(ctx: &Ctx, app: &App, request: &Request, before: &[Window]) -> Result<Window> {
    let old: HashSet<&str> = before
        .iter()
        .filter(|window| request.running == Running::New || request.fits(app, window))
        .map(|window| window.address.as_str())
        .collect();
    let known: HashSet<&str> = before.iter().map(|window| window.address.as_str()).collect();
    let started = Instant::now();
    loop {
        let windows = hypr::windows(ctx)?;
        let mut fitting = windows.iter().filter(|window| request.fits(app, window));
        if let Some(window) = fitting.clone().find(|window| !old.contains(window.address.as_str())) {
            return Ok(window.clone());
        }
        let passed = started.elapsed();
        if passed >= SETTLE.min(request.wait) {
            if request.running != Running::New
                && let Some(window) = fitting.next()
            {
                return Ok(window.clone());
            }
            let stranger = |window: &&Window| {
                !known.contains(window.address.as_str()) && request.title_fits(window)
            };
            if matches!(app.source, Source::Installed { .. })
                && let Some(window) = windows.iter().find(stranger)
            {
                return Ok(window.clone());
            }
        }
        if passed >= request.wait {
            return Err(missing(app, request, &windows));
        }
        sleep(POLL.min(request.wait - passed));
    }
}

fn missing(app: &App, request: &Request, windows: &[Window]) -> anyhow::Error {
    let seconds = request.wait.as_secs();
    let plural = if seconds == 1 { "" } else { "s" };
    let new = if request.running == Running::New { "new " } else { "" };
    let titles = request.title.as_ref().map(|title| {
        let open: Vec<_> = windows
            .iter()
            .filter(|window| app.owns(window))
            .map(|window| format!("\"{}\"", window.title))
            .collect();
        let open = if open.is_empty() { "none".into() } else { open.join(", ") };
        format!("\n  Wanted title: {title}\n  Open titles: {open}")
    });
    anyhow::anyhow!(
        "no {new}window of {} appeared within {seconds} second{plural}{}\n  Launched with: {}",
        app.name,
        titles.unwrap_or_default(),
        app.launch
    )
}

/// Focuses the window of an app that is open.
pub fn focus(ctx: &Ctx, app: &App, title: Option<&Regex>) -> Result<Window> {
    let windows = hypr::windows(ctx)?;
    let mut owned = windows.iter().filter(|window| app.owns(window)).peekable();
    if owned.peek().is_none() {
        bail!("{} is not open", app.name);
    }
    match owned.find(|window| title.is_none_or(|title| title.is_match(&window.title))) {
        Some(window) => {
            hypr::focus(ctx, window)?;
            Ok(window.clone())
        }
        None => bail!(
            "{} has no window with a title matching {}",
            app.name,
            title.map_or("", |title| title.as_str())
        ),
    }
}
