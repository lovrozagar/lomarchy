//! Patches: a script in `/usr/local/bin` that edits files Omarchy owns, and a
//! pacman hook that runs it again after every update.

use std::fs;

use clap::{Arg, ArgMatches, Command};
use lm_core::{Config, Ctx, Exit, Failure, Result, bail, fsx, tracked::patch_files};

use crate::{
    Patch, PatchState,
    plan::{Answer, Plan},
    work::Work,
};

/// Whether the script handles `--check`. Without that, calling it with the
/// option would patch for real, so a comment that mentions it does not count.
fn has_check(script: &[u8]) -> bool {
    script
        .split(|byte| *byte == b'\n')
        .map(<[u8]>::trim_ascii_start)
        .filter(|line| !line.starts_with(b"#") && !line.starts_with(b"//"))
        .any(|line| line.windows(7).any(|word| word == b"--check"))
}

fn state(ctx: &Ctx, name: &str) -> Result<PatchState> {
    let [script, hook] = patch_files(name).map(|path| ctx.paths.system(&path));
    if !fsx::is_executable(&script) || !hook.exists() {
        return Ok(PatchState::Missing);
    }
    if !has_check(&fs::read(&script)?) {
        return Ok(PatchState::CannotCheck);
    }
    let fits = ctx.cmd(&script.to_string_lossy()).arg("--check").capture()?.ok();
    Ok(if fits { PatchState::Applied } else { PatchState::Broken })
}

pub fn all(ctx: &Ctx, config: &Config) -> Result<Vec<Patch>> {
    let patch = |name: &String| Ok(Patch { name: name.clone(), state: state(ctx, name)? });
    config.system.patches.iter().map(patch).collect()
}

fn apply_one(ctx: &Ctx, name: &str) -> Result<()> {
    let [script, _] = patch_files(name);
    let path = ctx.paths.system(&script);
    if !fsx::is_executable(&path) {
        bail!("{script} is not installed");
    }
    ctx.sudo(&path.to_string_lossy()).run()?;
    if !ctx.opts.dry_run && state(ctx, name)? == PatchState::Broken {
        bail!("it ran, but its check still fails; does it fit the installed Omarchy?");
    }
    Ok(())
}

/// What to do with a patch during apply.
enum Pending {
    Run,
    Nothing,
    Problem(String),
}

fn pending(work: &Work, name: &str, installed: &[String], arriving: bool) -> Pending {
    let files = patch_files(name);
    let state = match state(work.ctx, name) {
        Ok(state) => state,
        Err(error) => return Pending::Problem(format!("patch {name}: {error:#}")),
    };
    let new = files.iter().any(|file| installed.contains(file));
    match state {
        PatchState::Missing if arriving && new => Pending::Run,
        PatchState::Missing => {
            Pending::Problem(format!("patch {name}: its script or pacman hook is not installed"))
        }
        PatchState::Broken => Pending::Run,
        PatchState::Applied | PatchState::CannotCheck if new => Pending::Run,
        PatchState::Applied | PatchState::CannotCheck => Pending::Nothing,
    }
}

/// `installed` are the system files that are new or changed.
pub fn plan(work: &Work, plan: &mut Plan, installed: &[String]) {
    let mut names = vec![];
    for name in &work.config.system.patches {
        match pending(work, name, installed, true) {
            Pending::Run => names.push(name.clone()),
            Pending::Nothing => {}
            Pending::Problem(problem) => plan.problems.push(problem),
        }
    }
    plan.add_sudo("Run patches", names);
}

pub fn run(work: &mut Work, installed: &[String]) {
    let mut names = vec![];
    for name in work.config.system.patches.clone() {
        match pending(work, &name, installed, false) {
            Pending::Run => names.push(name),
            Pending::Nothing => {}
            Pending::Problem(problem) => {
                work.held.extend(patch_files(&name));
                work.fail(problem);
            }
        }
    }
    if !names.is_empty() {
        work.ctx.ui.title("Running patches");
    }
    for name in names {
        work.ctx.ui.info(&name);
        let result = apply_one(work.ctx, &name);
        if !work.done(&format!("patch {name}"), result) {
            work.held.extend(patch_files(&name));
        }
    }
}

pub fn command() -> Command {
    let name = || Arg::new("name").help("Only this patch");
    Command::new("patch")
        .about("Patches to Omarchy's own files")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("List the patches and their state")
                .after_help("Example:\n  lm patch list"),
        )
        .subcommand(
            Command::new("check")
                .about("Check whether each patch still fits the installed Omarchy")
                .arg(name())
                .after_help(
                    "Example:\n  lm patch check\n\nExit code 3 means that a patch has a problem.",
                ),
        )
        .subcommand(
            Command::new("apply")
                .about("Run one patch, or all of them, now")
                .arg(name())
                .after_help("Example:\n  lm patch apply my-patch"),
        )
        .after_help("Examples:\n  lm patch check\n  lm patch apply my-patch")
}

pub fn main(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let mut config = ctx.config()?;
    let Some((action, args)) = matches.subcommand() else { return Ok(Exit::Ok) };
    if action != "list"
        && let Some(name) = args.get_one::<String>("name")
    {
        if !config.system.patches.contains(name) {
            let names = config.system.patches.join(", ");
            return Err(Failure::usage(format!(
                "there is no patch `{name}`; system.patches has: {names}"
            )));
        }
        config.system.patches = vec![name.clone()];
    }
    if config.system.patches.is_empty() {
        ctx.ui.print("No patches in system.patches.");
    }
    if action == "apply" {
        return apply_command(ctx, &config);
    }
    let patches = all(ctx, &config)?;
    let rows: Vec<_> =
        patches.iter().map(|patch| vec![patch.name.clone(), describe(patch.state)]).collect();
    ctx.ui.table(&rows);
    ctx.ui.json(&patches)?;
    let problem = |patch: &Patch| matches!(patch.state, PatchState::Missing | PatchState::Broken);
    Ok(if action == "check" && patches.iter().any(problem) { Exit::Problems } else { Exit::Ok })
}

fn describe(state: PatchState) -> String {
    match state {
        PatchState::Applied => "ok",
        PatchState::Missing => "missing: its script or pacman hook is not installed",
        PatchState::Broken => "broken: it does not fit the installed Omarchy, or is not applied",
        PatchState::CannotCheck => "cannot check: its script has no --check",
    }
    .into()
}

fn apply_command(ctx: &Ctx, config: &Config) -> Result<Exit> {
    let mut plan = Plan::default();
    plan.add_sudo("Run patches", config.system.patches.clone());
    let (mut applied, mut failed) = (vec![], vec![]);
    if plan.agree(ctx, "Run these patches?")? == Answer::Go {
        for name in &config.system.patches {
            match apply_one(ctx, name) {
                Ok(()) => applied.push(name),
                Err(error) => failed.push(format!("patch {name}: {error:#}")),
            }
        }
    }
    failed.iter().for_each(|failure| ctx.ui.warn(failure));
    if !applied.is_empty() {
        ctx.ui.info(format!("{} of {} patches ran.", applied.len(), config.system.patches.len()));
    }
    ctx.ui.json(&serde_json::json!({ "plan": plan, "applied": applied, "failed": failed }))?;
    Ok(if failed.is_empty() { Exit::Ok } else { Exit::Code(1) })
}
