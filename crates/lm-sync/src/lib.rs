//! Machine to config repo: status, diff, save, track, git and the timer.

use std::collections::{BTreeMap, BTreeSet};

use clap::{Arg, ArgAction, Command};
use lm_core::{Config, Ctx, Def, Exit, Result, Section, state::List};

mod capture;
mod credentials;
mod diff;
mod files;
mod lists;
mod place;
mod repo;
mod save;
mod status;
mod timer;
mod track;

#[derive(Clone, Debug, Default)]
pub struct SaveOptions {
    pub message: Option<String>,
    pub no_commit: bool,
    pub no_push: bool,
}

pub fn commands() -> Vec<Def> {
    let def = |build, run| Def { section: Section::Sync, build, run };
    vec![
        def(save_command, |ctx, matches| {
            let words = matches.get_many::<String>("message").unwrap_or_default();
            let options = SaveOptions {
                message: Some(words.cloned().collect::<Vec<_>>().join(" ")),
                no_commit: matches.get_flag("no-commit"),
                no_push: matches.get_flag("no-push"),
            };
            ctx.ui.json(&save::run(ctx, &options)?)?;
            Ok(Exit::Ok)
        }),
        def(status_command, |ctx, _| status::run(ctx)),
        def(diff_command, |ctx, matches| diff::run(ctx, matches.get_one("path"))),
        def(track_command, |ctx, matches| {
            let path = matches.get_one::<String>("path").map_or("", String::as_str);
            track::track(ctx, path, matches.get_one("host"))
        }),
        def(untrack_command, |ctx, matches| {
            track::untrack(ctx, matches.get_one::<String>("path").map_or("", String::as_str))
        }),
    ]
}

fn save_command() -> Command {
    let flag = |name: &'static str, help: &'static str| {
        Arg::new(name).long(name).action(ArgAction::SetTrue).help(help)
    };
    Command::new("save")
        .about("Copy this machine's changes to the config repo, commit and push")
        .arg(Arg::new("message").num_args(0..).help("Commit message; save.message when left out"))
        .arg(flag("no-commit", "Only copy, without a commit"))
        .arg(flag("no-push", "Commit, but do not pull or push"))
        .after_help("Examples:\n  lm save\n  lm save \"new bar layout\"\n  lm save --no-push")
}

fn status_command() -> Command {
    Command::new("status")
        .about("Show what differs between this machine and the config repo")
        .after_help(
            "Exit codes: 0 when both match, 3 when something differs.\n\nExamples:\n  lm status\n  lm status --json",
        )
}

fn diff_command() -> Command {
    Command::new("diff")
        .about("Show the differences line by line, from the repo to this machine")
        .arg(Arg::new("path").help("Only this file or folder"))
        .after_help(
            "Exit codes: 0 when both match, 3 when something differs.\n\nExamples:\n  lm diff\n  lm diff ~/.config/hypr",
        )
}

fn track_command() -> Command {
    Command::new("track")
        .about("Start tracking a file or folder, or save your version of a tracked one")
        .arg(Arg::new("path").required(true).help("File or folder; outside ~ it is a system file"))
        // Shares its name with the global option, so `--host=<name>` works too.
        .arg(
            Arg::new("host")
                .long("host")
                .value_name("name")
                .num_args(0..=1)
                .require_equals(true)
                .default_missing_value("")
                .help("Only for this host, or for the host you name"),
        )
        .after_help("Examples:\n  lm track ~/.config/hypr\n  lm track ~/.config/hypr/monitors.lua --host\n  lm track /etc/sysctl.d/99-my.conf")
}

fn untrack_command() -> Command {
    Command::new("untrack")
        .about("Stop tracking a file or folder; the live file stays")
        .arg(Arg::new("path").required(true).help("As listed in lomarchy.jsonc, with or without ~/"))
        .after_help("Examples:\n  lm untrack ~/.config/hypr")
}

/// Everything `lm save` does.
pub fn save(ctx: &Ctx, options: &SaveOptions) -> Result<()> {
    save::run(ctx, options).map(drop)
}

/// What is on this machine now, for each list enabled in `capture`. Omarchy's
/// own packages, ignored packages and every host's own packages are left out. A
/// list whose program is missing or fails is left out of the map.
pub fn capture(ctx: &Ctx, config: &Config) -> Result<BTreeMap<List, BTreeSet<String>>> {
    Ok(capture::all(ctx, config))
}

/// Pulls with rebase, keeping uncommitted changes. Does nothing without an
/// upstream. A conflict is undone and reported as an error.
pub fn pull(ctx: &Ctx) -> Result<()> {
    repo::pull(ctx)
}

/// Makes the systemd user timer match `save.schedule`.
pub fn sync_timer(ctx: &Ctx, config: &Config) -> Result<()> {
    timer::sync(ctx, config)
}
