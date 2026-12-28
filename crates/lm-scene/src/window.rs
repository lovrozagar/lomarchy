//! `lm window`.

use std::time::Duration;

use clap::{Arg, ArgMatches, Command, builder::EnumValueParser};
use lm_core::{Ctx, Def, Exit, Result, Section, config::Windows};
use regex::Regex;
use serde_json::json;

use crate::{
    apps::Apps,
    hypr::{self, Window},
    open::{self, Action, Request, Running},
};

pub fn def() -> Def {
    Def { section: Section::Tools, build, run }
}

fn build() -> Command {
    let app =
        || Arg::new("app").required(true).help("App name, from windows.appsFile or the installed apps");
    let title = || {
        Arg::new("title")
            .long("title")
            .value_name("regex")
            .allow_hyphen_values(true)
            .value_parser(|text: &str| Regex::new(text).map_err(|_| "not a valid regular expression"))
            .help("Only a window whose title matches")
    };
    Command::new("window")
        .about("List, open and focus windows")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("Open windows with app name, workspace and title")
                .after_help("Example:\n  lm window list"),
        )
        .subcommand(
            Command::new("open")
                .about("Open an app and return once its window is there")
                .arg(app())
                .arg(
                    Arg::new("workspace")
                        .long("workspace")
                        .value_name("id")
                        .allow_hyphen_values(true)
                        .value_parser(hypr::workspace)
                        .help("Put the window there: a number, name:<name> or special:<name>"),
                )
                .arg(title())
                .arg(
                    Arg::new("running")
                        .long("running")
                        .value_name("what")
                        .default_value("move")
                        .value_parser(EnumValueParser::<Running>::new())
                        .help("When it is already open"),
                )
                .arg(
                    Arg::new("args")
                        .last(true)
                        .num_args(0..)
                        .help("Passed to the app, which is then always launched"),
                )
                .after_help(
                    "Without --workspace, a window that is already open comes to the active \
                     workspace, and a new one stays where it opens. Your view does not follow the \
                     window.\n\nExamples:\n  lm window open Files --workspace 2\n  \
                     lm window open Chromium --workspace 1 -- https://example.com",
                ),
        )
        .subcommand(
            Command::new("focus")
                .about("Focus an app that is open")
                .arg(app())
                .arg(title())
                .after_help("Example:\n  lm window focus Files --title Downloads"),
        )
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let settings = settings(ctx)?;
    let apps = Apps::load(ctx, &settings)?;
    match matches.subcommand() {
        Some(("open", matches)) => {
            let app = apps.find(&text(matches, "app"))?;
            let request = Request {
                workspace: matches.get_one("workspace").cloned(),
                title: matches.get_one("title").cloned(),
                running: *matches.get_one("running").unwrap_or(&Running::Move),
                args: matches.get_many("args").unwrap_or_default().cloned().collect(),
                wait: Duration::from_secs(settings.wait_seconds.into()),
            };
            let (action, window) = open::open(ctx, app, &request)?;
            if let Some(window) = &window
                && (!ctx.opts.dry_run || action == Action::Unchanged)
            {
                let place = window.workspace.selector();
                ctx.ui.title(match action {
                    Action::Opened => format!("Opened {} on workspace {place}", app.name),
                    Action::Moved => format!("Moved {} to workspace {place}", app.name),
                    Action::Unchanged => format!("{} is already open on workspace {place}", app.name),
                });
            }
            let window = window.as_ref().map(|window| window.shown(Some(&app.name)));
            ctx.ui.json(&json!({ "app": app.name, "action": action, "window": window }))?;
        }
        Some(("focus", matches)) => {
            let app = apps.find(&text(matches, "app"))?;
            let window = open::focus(ctx, app, matches.get_one("title"))?;
            ctx.ui.json(&json!({ "app": app.name, "window": window.shown(Some(&app.name)) }))?;
        }
        _ => list(ctx, &apps)?,
    }
    Ok(Exit::Ok)
}

fn text(matches: &ArgMatches, name: &str) -> String {
    matches.get_one(name).cloned().unwrap_or_default()
}

/// The `windows` settings. They have defaults, so no config repo is needed.
pub fn settings(ctx: &Ctx) -> Result<Windows> {
    if ctx.opts.repo.is_none() && ctx.machine()?.is_none() {
        return Ok(Windows::default());
    }
    Ok(ctx.config()?.windows)
}

/// The open windows by workspace, and on it from left to right.
pub fn in_order(ctx: &Ctx) -> Result<Vec<Window>> {
    let mut windows = hypr::windows(ctx)?;
    windows.sort_by_key(|window| (window.workspace.id, window.workspace.name.clone(), window.at));
    Ok(windows)
}

fn list(ctx: &Ctx, apps: &Apps) -> Result<()> {
    let windows = in_order(ctx)?;
    let shown: Vec<_> = windows.iter().map(|window| window.shown(apps.name_of(window))).collect();
    let rows: Vec<_> = shown
        .iter()
        .map(|window| {
            let name = window.app.unwrap_or(window.class);
            vec![name.to_owned(), window.workspace.clone(), window.title.to_owned()]
        })
        .collect();
    ctx.ui.table(&rows);
    ctx.ui.json(&shown)
}
