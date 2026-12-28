//! A new config made from this machine.

use std::{fs, path::Path};

use lm_core::{Config, Context, Ctx, Exit, Result, bail, config_file::NAME, ctx::Machine, fsx};
use lm_sync::SaveOptions;
use serde_json::json;

use crate::{
    github,
    init::{Neighbors, set_identity},
    link::Link,
    pick,
    progress::{Progress, Step},
    remote,
    scan::{self, Item, What},
    support::{is_free, is_refused, refused},
    text,
};

pub struct Plan<'a> {
    pub repo: &'a Path,
    pub host: &'a str,
    /// The folder is a clone that gets the config.
    pub into_clone: bool,
    pub remote: Option<String>,
    /// Let the user change the ticks and choose an upstream.
    pub ask: bool,
}

/// Compares, asks and writes the config. None when there is nothing to go on
/// with: the user quit, or this is a dry run.
pub fn start(ctx: &Ctx, neighbors: &Neighbors, plan: Plan) -> Result<Option<Progress>> {
    let repo = plan.repo;
    let place = ctx.paths.tilde(repo);
    if !plan.into_clone && !is_free(repo)? {
        bail!("{place} already exists and is not empty; choose another folder with --path");
    }
    let remote = plan.remote.map(|text| new_upstream(ctx, &text)).transpose()?;

    ctx.ui.title("Comparing this machine with Omarchy's defaults");
    let there = ctx.with_opts(|opts| {
        opts.repo = Some(repo.to_owned());
        opts.host = Some(plan.host.to_owned());
    })?;
    let empty = Config::parse(r#"{ "version": 1 }"#, NAME)?;
    let lists = (neighbors.capture)(&there, &empty)?;
    let mut items = scan::find(ctx, &lists, empty.save.max_file_size.0)?;
    if plan.ask {
        let Some(chosen) = pick::pick(ctx, items)? else {
            ctx.ui.info("Nothing was created.");
            return Ok(None);
        };
        items = chosen;
    }
    let config = text::write(ctx, &items, plan.host)?;
    if ctx.opts.dry_run {
        show(ctx, &items);
        ctx.ui.info(format!("would create a config repo in {place}"));
        return Ok(None);
    }

    let secret = |item: &Item| match &item.what {
        What::Credential(path) if item.ticked => Some(path.clone()),
        _ => None,
    };
    let progress = Progress {
        repo: repo.to_owned(),
        host: plan.host.to_owned(),
        step: Step::Save,
        remote,
        secrets: items.iter().filter_map(secret).collect(),
    };
    if plan.into_clone {
        progress.write(ctx)?;
        fsx::write_atomic(&repo.join(NAME), config.as_bytes(), None)?;
        return Ok(Some(progress));
    }
    // Complete before it gets its name, so an interrupted run leaves no
    // half-made repo.
    let parent = repo.parent().context("the config repo cannot be /")?;
    fs::create_dir_all(parent)?;
    let temporary = tempfile::Builder::new().prefix(".lm-init-").tempdir_in(parent)?;
    let made = temporary.path().join("repo");
    fs::create_dir(&made)?;
    ctx.git_at(&made).cmd().args(["init", "-q", "-b", "main"]).change().text()?;
    set_identity(ctx, &made)?;
    fsx::write_atomic(&made.join(NAME), config.as_bytes(), None)?;
    progress.write(ctx)?;
    fs::rename(&made, repo).with_context(|| format!("cannot make {place}"))?;
    Ok(Some(progress))
}

/// Checks `--remote` before anything is made. Returns its address.
fn new_upstream(ctx: &Ctx, text: &str) -> Result<String> {
    let mut link = Link::parse(ctx, text)?;
    if !remote::branches(ctx, &mut link)?.is_empty() {
        bail!("{} already has commits; lm init {} connects it", link.url, link.url);
    }
    Ok(link.url)
}

fn show(ctx: &Ctx, items: &[Item]) {
    let mut group = None;
    for item in items.iter().filter(|item| item.ticked) {
        if group.replace(item.group) != Some(item.group) {
            ctx.ui.print(ctx.ui.bold(item.group.title()));
        }
        let line = format!("  {}  {}", item.label, item.note);
        ctx.ui.print(line.trim_end());
    }
}

/// Saves, sets the upstream and says how the next machine gets the config.
pub fn finish(ctx: &Ctx, neighbors: &Neighbors, mut progress: Progress, ask: bool) -> Result<Exit> {
    let place = ctx.paths.tilde(&progress.repo);
    ctx.write_machine(&Machine { repo: progress.repo.clone(), host: progress.host.clone() })?;
    if progress.step == Step::Save {
        ctx.ui.title(format!("Copying your files to {place}"));
        let options = SaveOptions {
            message: Some(format!("first save of {}", progress.host)),
            no_commit: false,
            no_push: true,
        };
        (neighbors.save)(ctx, &options).with_context(|| {
            format!("the config is in {place}, but not saved yet; run lm init again to continue")
        })?;
        progress.step = Step::Upstream;
        progress.write(ctx)?;
    }
    set_upstream(ctx, &progress, ask)?;
    Progress::clear(ctx)?;

    let address = remote::address(&ctx.git_at(&progress.repo));
    ctx.ui.title(format!("Your config is in {place}"));
    if let Some(address) = &address {
        ctx.ui.info("On your next machine, install lomarchy and paste this link when it asks:");
        ctx.ui.print(address);
    } else {
        ctx.ui.info("It is on this machine only. lm repo remote <git-url> adds an upstream.");
    }
    if !progress.secrets.is_empty() {
        ctx.ui.info("The credentials you ticked are not in it yet. These commands add them encrypted:");
        ctx.ui.print("lm secret init");
        for path in &progress.secrets {
            ctx.ui.print(format!("lm secret add ~/{path}"));
        }
    }
    ctx.ui.json(&json!({
        "folder": progress.repo,
        "host": progress.host,
        "upstream": address,
        "connected": true,
        "secrets": progress.secrets,
    }))?;
    Ok(Exit::Ok)
}

fn set_upstream(ctx: &Ctx, progress: &Progress, ask: bool) -> Result<()> {
    let repo = &progress.repo;
    let mut result = if let Some(address) = remote::address(&ctx.git_at(repo)) {
        // From the clone, or set by a run that was interrupted.
        remote::accept_pushes(ctx, &Link::parse(ctx, &address)?)?;
        remote::push(ctx, repo)
    } else if let Some(address) = &progress.remote {
        remote::attach(ctx, repo, &mut Link::parse(ctx, address)?)
    } else if ask {
        choose(ctx, repo)
    } else {
        return Ok(());
    };
    while ask
        && let Err(error) = &result
        && is_refused(error)
    {
        ctx.ui.warn(format!("{error:#}"));
        result = choose(ctx, repo);
    }
    result
}

fn choose(ctx: &Ctx, repo: &Path) -> Result<()> {
    let options =
        ["Create a private repo on GitHub", "Paste the address of an empty repo", "None for now"];
    let mut link =
        match ctx.ui.choose("Where should your config be stored, besides this machine?", &options)? {
            0 => {
                github::ensure(ctx)?;
                let name = ctx.ui.ask("Name of the new repo (Enter for lomarchy-config):")?;
                github::create_repo(ctx, if name.is_empty() { "lomarchy-config" } else { &name })?
            }
            1 => {
                let text = ctx.ui.ask("Address of the repo:")?;
                if text.is_empty() {
                    return Err(refused("no address was entered"));
                }
                Link::parse(ctx, &text)?
            }
            _ => return Ok(()),
        };
    remote::attach(ctx, repo, &mut link)
}
