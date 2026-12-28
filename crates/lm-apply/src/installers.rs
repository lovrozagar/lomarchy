//! Apps from outside pacman: a check, and a script that installs.

use clap::{Arg, ArgMatches, Command};
use lm_core::{Config, Ctx, Exit, Failure, Result, bail, config::Installer, fsx};
use serde::Serialize;

use crate::{
    plan::{Answer, Plan},
    work::Work,
};

fn is_installed(ctx: &Ctx, installer: &Installer) -> bool {
    ctx.shell(&installer.check).cwd(&ctx.paths.home).ok()
}

fn install(ctx: &Ctx, installer: &Installer) -> Result<()> {
    let script = ctx.repo()?.join(&installer.run);
    if !script.is_file() {
        bail!("{} is not in the config repo", installer.run);
    }
    let command = if fsx::is_executable(&script) {
        ctx.cmd(&script.to_string_lossy())
    } else {
        ctx.cmd("bash").arg(&script)
    };
    command.cwd(&ctx.paths.home).change().run()?;
    if !is_installed(ctx, installer) {
        // Often only a PATH that a new login has.
        ctx.ui.warn(format!("{} was installed, but its check does not succeed yet", installer.name));
    }
    Ok(())
}

pub fn plan(work: &Work, plan: &mut Plan) {
    let missing = work.config.installers.iter().filter(|item| !is_installed(work.ctx, item));
    let shown = missing.map(|installer| format!("{} (runs: {})", installer.name, installer.run));
    plan.add("Run installers", shown.collect());
}

pub fn run(work: &mut Work) {
    // One installer may bring what the next one checks, so each is checked in turn.
    for installer in work.config.installers.clone() {
        if is_installed(work.ctx, &installer) {
            continue;
        }
        work.ctx.ui.title(format!("Installing {}", installer.name));
        let result = install(work.ctx, &installer);
        work.done(&format!("installer {}", installer.name), result);
    }
}

pub fn command() -> Command {
    Command::new("install")
        .about("Apps from outside pacman")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("List the installers and whether each is installed")
                .after_help("Example:\n  lm install list"),
        )
        .subcommand(
            Command::new("run")
                .about("Run one installer, or all that are missing")
                .arg(Arg::new("name").help("Run this one, even when it is installed"))
                .after_help("Examples:\n  lm install run\n  lm install run my-app"),
        )
        .after_help("Examples:\n  lm install list\n  lm install run my-app")
}

#[derive(Serialize)]
struct Listed<'a> {
    name: &'a str,
    installed: bool,
}

pub fn main(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let config = ctx.config()?;
    match matches.subcommand() {
        Some(("run", args)) => run_command(ctx, &config, args.get_one::<String>("name")),
        _ => list(ctx, &config),
    }
}

fn list<'a>(ctx: &Ctx, config: &'a Config) -> Result<Exit> {
    let listed = |item: &'a Installer| Listed { name: &item.name, installed: is_installed(ctx, item) };
    let found: Vec<_> = config.installers.iter().map(listed).collect();
    if found.is_empty() {
        ctx.ui.print("No installers in the config.");
    }
    let state = |installed: bool| if installed { "installed" } else { "missing" };
    let rows: Vec<_> =
        found.iter().map(|item| vec![item.name.to_owned(), state(item.installed).into()]).collect();
    ctx.ui.table(&rows);
    ctx.ui.json(&found)?;
    Ok(Exit::Ok)
}

fn run_command(ctx: &Ctx, config: &Config, name: Option<&String>) -> Result<Exit> {
    let chosen: Vec<_> = match name {
        Some(name) => config.installers.iter().filter(|item| item.name == *name).collect(),
        None => config.installers.iter().filter(|item| !is_installed(ctx, item)).collect(),
    };
    if let Some(name) = name.filter(|_| chosen.is_empty()) {
        let names: Vec<_> = config.installers.iter().map(|item| item.name.as_str()).collect();
        return Err(Failure::usage(format!(
            "there is no installer `{name}`; the config has: {}",
            names.join(", ")
        )));
    }
    let mut plan = Plan::default();
    plan.add(
        "Run installers",
        chosen.iter().map(|item| format!("{} (runs: {})", item.name, item.run)).collect(),
    );
    if plan.is_empty() {
        ctx.ui.info("Everything is installed.");
    }
    let (mut ran, mut failed) = (vec![], vec![]);
    if plan.agree(ctx, "Run these installers?")? == Answer::Go {
        for installer in chosen {
            ctx.ui.title(format!("Installing {}", installer.name));
            match install(ctx, installer) {
                Ok(()) => ran.push(&installer.name),
                Err(error) => failed.push(format!("installer {}: {error:#}", installer.name)),
            }
        }
    }
    failed.iter().for_each(|failure| ctx.ui.warn(failure));
    ctx.ui.json(&serde_json::json!({ "plan": plan, "ran": ran, "failed": failed }))?;
    Ok(if failed.is_empty() { Exit::Ok } else { Exit::Code(1) })
}
