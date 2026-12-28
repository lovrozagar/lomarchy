//! The commands and their options.

use std::{
    ffi::OsStr,
    fs,
    io::IsTerminal,
    path::{Component, Path, PathBuf},
};

use clap::{
    Arg, ArgAction, ArgMatches, Command,
    builder::{PossibleValue, StringValueParser, TypedValueParser},
    value_parser,
};
use lm_core::{Ctx, Exit, Failure, Result, Size, config::CleanTask};
use serde_json::json;

use crate::{
    decide::count,
    guard, health, report, run,
    settings::{Options, Settings},
    sizes,
};

/// Any name, because rules in the config add their own. Help and completions
/// list the built-in ones; an unknown one is refused once the config is read.
#[derive(Clone)]
struct TaskName;

impl TypedValueParser for TaskName {
    type Value = String;

    fn parse_ref(&self, cmd: &Command, arg: Option<&Arg>, value: &OsStr) -> Result<String, clap::Error> {
        StringValueParser::new().parse_ref(cmd, arg, value)
    }

    fn possible_values(&self) -> Option<Box<dyn Iterator<Item = PossibleValue> + '_>> {
        Some(Box::new(CleanTask::ALL.iter().map(|task| PossibleValue::new(task.word()))))
    }
}

fn pick(command: Command) -> Command {
    command
        .arg(
            Arg::new("task")
                .value_name("task")
                .num_args(0..)
                .value_parser(TaskName)
                .help("Only these tasks, or rules from your config"),
        )
        .arg(
            Arg::new("deep")
                .long("deep")
                .action(ArgAction::SetTrue)
                .help("Also run the tasks set to deep"),
        )
        .arg(
            Arg::new("days")
                .long("days")
                .value_name("n")
                .value_parser(value_parser!(u32))
                .help("Count as old after this many days, instead of the config"),
        )
        .arg(
            Arg::new("free")
                .long("free")
                .value_name("size")
                .value_parser(|text: &str| text.parse::<Size>())
                .help("Stop when this much is freed, cheapest to lose first, such as 20GB"),
        )
}

fn no_sudo() -> Arg {
    let help = "Leave out what needs root: package cache, snapshots, logs";
    Arg::new("no-sudo").long("no-sudo").action(ArgAction::SetTrue).help(help)
}

fn permanent() -> Arg {
    let help = "Delete for good what would go to the Trash";
    Arg::new("permanent").long("permanent").action(ArgAction::SetTrue).help(help)
}

pub fn build() -> Command {
    let path = |help: &'static str| Arg::new("path").value_parser(value_parser!(PathBuf)).help(help);
    pick(Command::new("clean"))
        .about("Free disk space: delete what is safe, ask about the rest")
        .after_help(
            "Examples:\n  lm clean\n  lm clean --free 20GB\n  lm clean npm docker\n  lm clean run --yes\n\n\
             Nothing is deleted before the confirm screen. For scripts, use `lm clean run --yes`.",
        )
        .args_conflicts_with_subcommands(true)
        .arg(permanent())
        .arg(no_sudo())
        .subcommand(
            pick(Command::new("scan"))
                .about("Show what could go, what needs your call and what stays")
                .after_help("Example:\n  lm clean scan --deep"),
        )
        .subcommand(
            pick(Command::new("run"))
                .about("Delete only what is safe, and list what needs your call")
                .arg(no_sudo())
                .after_help("Example:\n  lm clean run --yes --no-sudo"),
        )
        .subcommand(
            Command::new("explore")
                .about("Browse folders by size and mark things to delete")
                .arg(path("Folder to start in; your home folder by default"))
                .arg(permanent())
                .after_help("Example:\n  lm clean explore ~/Videos"),
        )
        .subcommand(
            Command::new("grown")
                .about("Show what grew since an earlier scan")
                .arg(
                    Arg::new("since")
                        .long("since")
                        .value_name("days")
                        .value_parser(value_parser!(u32))
                        .default_value("7")
                        .help("Compare with a scan at least this old, or the first one"),
                )
                .after_help("Example:\n  lm clean grown --since 30"),
        )
        .subcommand(
            Command::new("keep")
                .about("Never offer or delete a path, or list such paths")
                .arg(path("File or folder to keep; without it, the list is shown"))
                .after_help("Example:\n  lm clean keep ~/Downloads/manual.pdf"),
        )
        .subcommand(
            Command::new("health")
                .about("Check drives, btrfs errors, free space and failed services")
                .after_help("Example:\n  lm clean health\n\nExit code 3 means a problem was found."),
        )
}

fn options(args: &ArgMatches) -> Options {
    let flag = |name| args.try_get_one::<bool>(name).ok().flatten().copied().unwrap_or(false);
    Options {
        tasks: args.get_many::<String>("task").into_iter().flatten().cloned().collect(),
        deep: flag("deep"),
        days: args.get_one("days").copied(),
        free: args.get_one("free").copied(),
        permanent: flag("permanent"),
        no_sudo: flag("no-sudo"),
    }
}

/// Whether a full-screen program can be shown.
fn screen(ctx: &Ctx) -> bool {
    ctx.ui.has_terminal() && !ctx.ui.is_json() && std::io::stdout().is_terminal()
}

pub fn run(ctx: &Ctx, args: &ArgMatches) -> Result<Exit> {
    match args.subcommand() {
        None if !screen(ctx) => report::scan(ctx, &Settings::load(ctx, options(args))?),
        None => crate::tui::clean(ctx, Settings::load(ctx, options(args))?),
        Some(("scan", args)) => report::scan(ctx, &Settings::load(ctx, options(args))?),
        Some(("run", args)) => run::run(ctx, &Settings::load(ctx, options(args))?),
        Some(("explore", args)) => {
            let place = args
                .get_one::<PathBuf>("path")
                .map_or(Ok(ctx.paths.home.clone()), |path| here(ctx, path))?;
            if !place.is_dir() {
                return Err(Failure::usage(format!("{} is not a folder", ctx.paths.tilde(&place))));
            }
            if !screen(ctx) {
                return Err(Failure::needs_terminal("lm clean explore needs a terminal"));
            }
            crate::explore::run(ctx, Settings::load(ctx, options_for_explore(args))?, place)
        }
        Some(("grown", args)) => grown(ctx, args.get_one::<u32>("since").copied().unwrap_or(7)),
        Some(("keep", args)) => keep(ctx, args.get_one::<PathBuf>("path")),
        _ => health::run(ctx),
    }
}

fn options_for_explore(args: &ArgMatches) -> Options {
    Options { permanent: args.get_flag("permanent"), ..Options::default() }
}

/// A path as typed, seen from the folder the user is in.
fn here(ctx: &Ctx, path: &Path) -> Result<PathBuf> {
    let from = ctx.env("PWD").map_or_else(|| ctx.paths.home.clone(), PathBuf::from);
    let full = match path.strip_prefix("~") {
        Ok(rest) => ctx.paths.home.join(rest),
        Err(_) => from.join(path),
    };
    let missing = |_| Failure::usage(format!("{} does not exist", path.display()));
    fs::symlink_metadata(&full).map_err(missing)?;
    if full.components().any(|part| part == Component::ParentDir) {
        return guard::real(&full).map_err(missing);
    }
    // Drops `.` and double slashes.
    Ok(full.components().collect())
}

fn keep(ctx: &Ctx, path: Option<&PathBuf>) -> Result<Exit> {
    let mut file = ctx.config_file()?;
    let Some(path) = path else {
        let list = file.config()?.clean.keep;
        ctx.ui.json(&list)?;
        list.iter().for_each(|path| ctx.ui.print(path));
        if list.is_empty() {
            ctx.ui.info("Nothing is kept yet. Add a path with `lm clean keep <path>`.");
        }
        return Ok(Exit::Ok);
    };
    let path = ctx.paths.tilde(&here(ctx, path)?);
    let added = file.push("clean.keep", &json!(path))?;
    if added && !ctx.opts.dry_run {
        file.write()?;
    }
    ctx.ui.json(&json!({ "path": path, "added": added }))?;
    ctx.ui.print(match (added, ctx.opts.dry_run) {
        (true, false) => format!("{path} is kept from now on."),
        (true, true) => format!("Would add {path} to clean.keep."),
        (false, _) => format!("{path} was already kept."),
    });
    Ok(Exit::Ok)
}

fn grown(ctx: &Ctx, since: u32) -> Result<Exit> {
    let past = sizes::load(ctx);
    let grown = sizes::grown(&past, since.into());
    ctx.ui.json(&grown)?;
    if past.len() < 2 {
        ctx.ui.print("There are no two scans to compare yet. Run `lm clean scan` now and again later.");
    } else if grown.is_empty() {
        ctx.ui.print("Nothing grew.");
    }
    let row = |growth: &sizes::Growth| {
        vec![
            format!("+{}", Size(growth.grew)),
            growth.name.clone(),
            format!("{} -> {}", Size(growth.before), Size(growth.now)),
            format!(
                "in {}",
                if growth.days == 0 { "a day".into() } else { count(growth.days as u64, "day") }
            ),
        ]
    };
    ctx.ui.table(&grown.iter().map(row).collect::<Vec<_>>());
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests;
