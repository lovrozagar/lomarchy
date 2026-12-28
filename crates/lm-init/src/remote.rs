//! The upstream of the config repo.

use std::path::Path;

use lm_core::{Context, Ctx, Result, git::Git};

use crate::{
    access,
    link::{Link, without_login},
    support::refused,
};

/// Branches on the server as (commit, name). Empty for a new repo. Signs in if
/// needed.
pub fn branches(ctx: &Ctx, link: &mut Link) -> Result<Vec<(String, String)>> {
    let text = access::reach(ctx, link, |link| {
        access::git(ctx, &ctx.paths.home).args(["ls-remote", "--heads", "--", &link.url])
    })?;
    let row = |line: &str| {
        let (commit, name) = line.split_once('\t')?;
        Some((commit.to_owned(), name.strip_prefix("refs/heads/")?.to_owned()))
    };
    Ok(text.lines().filter_map(row).collect())
}

pub fn branch(git: &Git) -> Result<String> {
    git.text(&["symbolic-ref", "--short", "HEAD"]).context("the config repo is not on a branch")
}

/// The remote the branch follows, or `origin`.
pub fn name(git: &Git) -> String {
    let follows = |branch: String| git.text(&["config", &format!("branch.{branch}.remote")]).ok();
    branch(git).ok().and_then(follows).filter(|name| name != ".").unwrap_or_else(|| "origin".into())
}

/// The address of the upstream, without a login that may be part of it.
pub fn address(git: &Git) -> Option<String> {
    git.text(&["remote", "get-url", &name(git)]).ok().map(|url| without_login(&url))
}

/// Makes `link` the upstream and brings both sides together: an empty server
/// gets the commits, one that already has them is followed. A server with
/// unrelated commits is refused before anything changes.
pub fn attach(ctx: &Ctx, repo: &Path, link: &mut Link) -> Result<()> {
    let git = ctx.git_at(repo);
    if let crate::link::Place::Folder(folder) = &link.place
        && std::fs::canonicalize(folder).ok() == std::fs::canonicalize(repo).ok()
    {
        return Err(refused("that is the config repo itself"));
    }
    let branch = branch(&git)?;
    let there = branches(ctx, link)?;
    let has_branch = there.iter().any(|(_, name)| *name == branch);
    if let Some((_, first)) = there.first() {
        let from = if has_branch { &branch } else { first };
        // Read-only for the user: it only adds objects and FETCH_HEAD.
        access::reach(ctx, link, |link| {
            access::git(ctx, repo).args(["fetch", "-q", "--no-tags", "--", &link.url, from])
        })?;
        if git.head().is_some() && !git.capture(&["merge-base", "HEAD", "FETCH_HEAD"])?.ok() {
            return Err(refused(format!("{} already holds other commits", link.url)));
        }
    }

    let remote = name(&git);
    let exists = git.capture(&["remote", "get-url", &remote])?.ok();
    let action = if exists { "set-url" } else { "add" };
    git.cmd().args(["remote", action, &remote, &link.url]).change().run()?;
    if exists {
        // An address only for pushing would keep sending commits to the old place.
        let key = format!("remote.{remote}.pushurl");
        if git.capture(&["config", "--get", &key])?.ok() {
            git.cmd().args(["config", "--unset-all", &key]).change().run()?;
        }
    }
    accept_pushes(ctx, link)?;
    if has_branch {
        run(access::git(ctx, repo).args(["fetch", "-q", "--prune", &remote]).change())?;
        let follow = format!("--set-upstream-to={remote}/{branch}");
        run(git.cmd().args(["branch", "-q", &follow]).change())?;
    }
    push(ctx, repo)
}

/// Sends the commits and follows the branch from now on.
pub fn push(ctx: &Ctx, repo: &Path) -> Result<()> {
    let git = ctx.git_at(repo);
    if git.head().is_none() {
        return Ok(());
    }
    let (remote, branch) = (name(&git), branch(&git)?);
    let behind = format!("HEAD..{remote}/{branch}");
    if let Ok(count) = git.text(&["rev-list", "--count", &behind])
        && count != "0"
    {
        ctx.ui.info(format!(
            "The upstream has {count} newer commits; the next save brings them together."
        ));
        return Ok(());
    }
    run(access::git(ctx, repo).args(["push", "-q", "-u", &remote, &branch]).change())
}

/// A folder with files checked out refuses pushes unless git may update them.
pub fn accept_pushes(ctx: &Ctx, link: &Link) -> Result<()> {
    let crate::link::Place::Folder(folder) = &link.place else { return Ok(()) };
    let git = ctx.git_at(folder);
    let bare = git.text(&["rev-parse", "--is-bare-repository"])? == "true";
    let key = "receive.denyCurrentBranch";
    if bare || git.capture(&["config", "--get", key])?.ok() {
        return Ok(());
    }
    ctx.ui.info(format!("Letting {} accept saves from this machine", ctx.paths.tilde(folder)));
    git.cmd().args(["config", key, "updateInstead"]).change().run()
}

fn run(command: lm_core::exec::Cmd) -> Result<()> {
    let output = command.capture()?;
    if !output.ok() {
        return Err(refused(format!(
            "git could not reach the upstream: {}",
            access::reason(&output.stderr)
        )));
    }
    Ok(())
}
