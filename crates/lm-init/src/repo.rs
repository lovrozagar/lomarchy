//! `lm repo`: the folder and upstream of the config repo.

use std::{fs, io, path::Path};

use clap::{Arg, ArgMatches, Command};
use lm_core::{Context, Ctx, Exit, Failure, Result, bail, config_file::NAME, ctx::Machine};
use serde_json::json;

use crate::{
    link::Link,
    remote,
    support::{folder, is_free},
};

pub fn command() -> Command {
    Command::new("repo")
        .about("The folder and upstream of your config repo")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("show")
                .about("Show the folder, upstream, branch and commits not pushed yet")
                .after_help("Example:\n  lm repo show"),
        )
        .subcommand(
            Command::new("remote")
                .about("Set or remove the upstream, after checking it can be reached")
                .arg(
                    Arg::new("url")
                        .value_name("git-url|none")
                        .required(true)
                        .help("Address of the repo, or none to keep the config on this machine only"),
                )
                .after_help(
                    "Examples:\n  lm repo remote git@example.com:me/setup.git\n  lm repo remote none",
                ),
        )
        .subcommand(
            Command::new("move")
                .about("Move the folder and remember its new place")
                .arg(
                    Arg::new("dir")
                        .required(true)
                        .help("The new folder; it must not exist yet or be empty"),
                )
                .after_help("Example:\n  lm repo move ~/setup"),
        )
}

pub fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let text =
        |inner: &ArgMatches, name: &str| inner.get_one::<String>(name).cloned().unwrap_or_default();
    match matches.subcommand() {
        Some(("remote", inner)) => set_remote(ctx, &text(inner, "url"))?,
        Some(("move", inner)) => move_to(ctx, &text(inner, "dir"))?,
        _ => show(ctx, &ctx.repo()?)?,
    }
    Ok(Exit::Ok)
}

pub fn show(ctx: &Ctx, repo: &Path) -> Result<()> {
    let git = ctx.git_at(repo);
    if !git.is_repo() {
        bail!("{} is not a git repo", ctx.paths.tilde(repo));
    }
    let upstream = remote::address(&git);
    let branch = remote::branch(&git).ok();
    let unpushed = git.unpushed()?;
    ctx.ui.table(&[
        vec!["Folder".into(), ctx.paths.tilde(repo)],
        vec!["Upstream".into(), upstream.clone().unwrap_or_else(|| "none".into())],
        vec!["Branch".into(), branch.clone().unwrap_or_else(|| "none".into())],
        vec![
            "Not pushed".into(),
            if unpushed == 1 { "1 commit".into() } else { format!("{unpushed} commits") },
        ],
    ]);
    ctx.ui.json(&json!({ "folder": repo, "upstream": upstream, "branch": branch, "unpushed": unpushed }))
}

fn set_remote(ctx: &Ctx, text: &str) -> Result<()> {
    let repo = ctx.repo()?;
    let git = ctx.git_at(&repo);
    if !git.is_repo() {
        bail!("{} is not a git repo", ctx.paths.tilde(&repo));
    }
    let current = remote::address(&git);
    if text == "none" {
        let Some(current) = current else {
            ctx.ui.info("There is no upstream.");
            return ctx.ui.json(&json!({ "upstream": null }));
        };
        ctx.ui.info(format!("Removes the upstream {current}. The repo there and this folder stay."));
        if !ctx.opts.dry_run && !ctx.ui.confirm("Remove it?")? {
            return unchanged(ctx, Some(&current));
        }
        git.cmd().args(["remote", "remove", &remote::name(&git)]).change().run()?;
        ctx.ui.info("lm save now commits on this machine only.");
        return ctx.ui.json(&json!({ "upstream": null }));
    }

    let mut link = Link::parse(ctx, text)?;
    // Reached first, so a wrong address is reported before any question.
    remote::branches(ctx, &mut link)?;
    if let Some(current) = &current
        && *current != link.url
    {
        ctx.ui.info(format!("Changes the upstream from {current} to {}", link.url));
        if !ctx.opts.dry_run && !ctx.ui.confirm("Change it?")? {
            return unchanged(ctx, Some(current));
        }
    }
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would set the upstream to {} and push", link.url));
        return ctx.ui.json(&json!({ "upstream": current }));
    }
    remote::attach(ctx, &repo, &mut link)?;
    ctx.ui.info(format!("The upstream is {}", link.url));
    ctx.ui.json(&json!({ "upstream": link.url }))
}

fn unchanged(ctx: &Ctx, upstream: Option<&str>) -> Result<()> {
    ctx.ui.info("Nothing changed.");
    ctx.ui.json(&json!({ "upstream": upstream }))
}

fn move_to(ctx: &Ctx, text: &str) -> Result<()> {
    if ctx.opts.repo.is_some() {
        return Err(Failure::usage("lm repo move works on the connected repo; leave out --repo"));
    }
    let machine =
        ctx.machine()?.ok_or_else(|| Failure::usage("no config repo is connected; run lm init"))?;
    let to = folder(ctx, text)?;
    let done = |moved: bool| ctx.ui.json(&json!({ "folder": to, "moved": moved }));
    let connect = || ctx.write_machine(&Machine { repo: to.clone(), host: machine.host.clone() });
    let from = &machine.repo;

    if !from.exists() && to.join(NAME).is_file() && to.join(".git").exists() {
        // Moved by hand, or by a run that was interrupted before the last step.
        if ctx.opts.dry_run {
            ctx.ui.info(format!("would connect {}", ctx.paths.tilde(&to)));
            return done(false);
        }
        connect()?;
        ctx.ui.info(format!("Connected {}", ctx.paths.tilde(&to)));
        return done(true);
    }
    if !from.is_dir() {
        bail!("the config repo folder {} is missing", ctx.paths.tilde(from));
    }
    let real = fs::canonicalize(from)?;
    if fs::canonicalize(&to).is_ok_and(|to| to == real) {
        ctx.ui.info("It is already there.");
        return done(false);
    }
    if within(&to, &real) {
        bail!("{} is inside the config repo itself", ctx.paths.tilde(&to));
    }
    if !is_free(&to)? {
        bail!("{} already exists and is not empty", ctx.paths.tilde(&to));
    }
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would move {} to {}", ctx.paths.tilde(from), ctx.paths.tilde(&to)));
        return done(false);
    }
    let parent = to.parent().context("that is not a folder that can be made")?;
    fs::create_dir_all(parent).with_context(|| format!("cannot make {}", ctx.paths.tilde(parent)))?;
    match fs::rename(&real, &to) {
        Ok(()) => {
            if let Err(error) = connect() {
                fs::rename(&to, &real)?;
                return Err(error.context("the folder was moved back"));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            copy_verified(ctx, &real, &to)?;
            connect()?;
            // Only now is the old folder no longer needed.
            if let Err(error) = fs::remove_dir_all(&real) {
                ctx.ui.warn(format!(
                    "the old folder {} could not be removed: {error}",
                    ctx.paths.tilde(&real)
                ));
            }
        }
        Err(error) => {
            return Err(error).with_context(|| format!("cannot move to {}", ctx.paths.tilde(&to)));
        }
    }
    ctx.ui.info(format!("Moved to {}", ctx.paths.tilde(&to)));
    done(true)
}

/// Whether `path`, which may not exist yet, is below `dir`.
fn within(path: &Path, dir: &Path) -> bool {
    let known = path.ancestors().find_map(|part| fs::canonicalize(part).ok());
    known.is_some_and(|known| known.starts_with(dir))
}

/// Copies to another disk next to the final place and compares every file
/// before the copy gets its name.
fn copy_verified(ctx: &Ctx, from: &Path, to: &Path) -> Result<()> {
    let parent = to.parent().context("no parent folder")?;
    let temporary = tempfile::Builder::new().prefix(".lm-move-").tempdir_in(parent)?;
    let copy = temporary.path().join("repo");
    ctx.cmd("cp").arg("-a").arg("--").arg(from).arg(&copy).change().text()?;
    ctx.cmd("diff").args(["-r", "-q", "--no-dereference"]).arg(from).arg(&copy).text()?;
    fs::rename(&copy, to).with_context(|| format!("cannot move to {}", ctx.paths.tilde(to)))
}
