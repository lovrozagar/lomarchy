//! Committing, pulling and pushing the config repo.
//!
//! Nothing here touches the user's own staged or unsaved work: a commit is
//! prepared in an index of its own, and a rebase happens in a separate folder.

use std::{collections::BTreeSet, fs, path::Path};

use lm_core::{Config, Context, Ctx, Result, bail, config_file, exec::Cmd, git::Git, state::List};
use serde::Serialize;

use crate::{
    credentials::Scanner,
    lists::{at_path, merge_three},
};

/// Copies `lm` made. They are committed even if a `.gitignore` inside a tracked
/// folder names them.
const COPIES: &[&str] = &[config_file::NAME, "home", "hosts", "secrets", "state", "system"];
/// The user's own scripts.
const SCRIPTS: &[&str] = &["installers", "scenes"];

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Push {
    /// Switched off, or nothing was committed on purpose.
    Off,
    NoUpstream,
    UpToDate,
    Pushed,
    /// The server could not be reached or refused. The commit is kept.
    Waiting,
}

struct Upstream {
    branch: String,
    remote: String,
    /// `refs/heads/main` on the server.
    target: String,
}

/// Stops early when a commit would be impossible or would mix with an
/// unfinished merge.
pub fn check(git: &Git) -> Result<()> {
    let dir = git.dir.display();
    if !git.is_repo() {
        bail!("{dir} is not a git repo yet; run git init there, or save with --no-commit");
    }
    let unmerged = !git.text(&["ls-files", "--unmerged"])?.is_empty();
    if unmerged || git.capture(&["rev-parse", "-q", "--verify", "MERGE_HEAD"])?.ok() {
        bail!("{dir} has an unfinished merge; finish it with git or run git merge --abort there");
    }
    if branch(git).is_none() {
        bail!("{dir} is not on a branch, maybe because of an unfinished rebase; run git status there");
    }
    Ok(())
}

fn branch(git: &Git) -> Option<String> {
    git.text(&["symbolic-ref", "-q", "--short", "HEAD"]).ok()
}

/// Commits what save manages and returns the commit, or None without changes.
pub fn commit(ctx: &Ctx, git: &Git, config: &Config, message: &str) -> Result<Option<String>> {
    let index = Path::new(&git.text(&["rev-parse", "--absolute-git-dir"])?).join("lm-index");
    let clean = || {
        let _ = fs::remove_file(&index);
        let _ = fs::remove_file(index.with_extension("lock"));
    };
    clean();
    let name = index.display().to_string();
    let run = |args: &[&str]| git.cmd().env("GIT_INDEX_FILE", &name).args(args);
    let result = commit_with(git, config, message, &run);
    clean();
    if result.is_ok() && git.head().is_some() {
        // The user's index still has the old state of the managed files.
        let paths = managed(git, &[COPIES, SCRIPTS].concat())?;
        let reset = git.cmd().args(["reset", "-q", "--"]).args(paths).change().text();
        if let Err(error) = reset {
            ctx.ui.warn(format!("the commit worked, but git could not refresh its index: {error:#}"));
        }
    }
    result
}

fn commit_with<'a>(
    git: &Git,
    config: &Config,
    message: &str,
    run: &dyn Fn(&[&str]) -> Cmd<'a>,
) -> Result<Option<String>> {
    let has_head = git.head().is_some();
    run(&["read-tree", if has_head { "HEAD" } else { "--empty" }]).text()?;
    let copies = managed(git, COPIES)?;
    if !copies.is_empty() {
        run(&["add", "-A", "-f", "--"]).args(copies).text()?;
    }
    for path in managed(git, SCRIPTS)? {
        if !git.capture(&["check-ignore", "-q", "--no-index", path])?.ok() {
            run(&["add", "-A", "--", path]).text()?;
        }
    }
    if run(&["diff", "--cached", "--quiet"]).capture()?.ok() {
        return Ok(None);
    }
    let names = ["diff", "--cached", "--name-only", "-z", "--no-renames", "--diff-filter=d"];
    let names = run(&names).text()?;
    scan(config, &git.dir, names.split('\0').filter(|name| !name.is_empty()))?;
    run(&["commit", "-q", "-m", message]).change().text().context("nothing was committed")?;
    Ok(git.head())
}

/// The managed paths that exist, on disk or in the last commit.
fn managed(git: &Git, paths: &[&'static str]) -> Result<Vec<&'static str>> {
    let last = git.capture(&["ls-tree", "--name-only", "HEAD"])?.stdout;
    let last: BTreeSet<_> = last.lines().collect();
    let exists = |path: &&&str| last.contains(**path) || git.dir.join(path).symlink_metadata().is_ok();
    Ok(paths.iter().filter(exists).copied().collect())
}

fn scan<'a>(config: &Config, repo: &Path, names: impl Iterator<Item = &'a str>) -> Result<()> {
    let scanner = Scanner::new(config)?;
    let mut found = vec![];
    for name in names {
        let path = repo.join(name);
        let meta = fs::symlink_metadata(&path)
            .with_context(|| format!("cannot check {name} for credentials; nothing was committed"))?;
        if !meta.is_file() {
            continue;
        }
        for hit in scanner.repo_file(config, name, &fs::read(&path)?) {
            found.push(format!("  {name}:{}  {} {}...", hit.line, hit.what, hit.start));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    let more = found.len().saturating_sub(20);
    found.truncate(20);
    if more > 0 {
        found.push(format!("  and {more} more"));
    }
    bail!(
        "nothing was committed, because this looks like a credential:\n{}\n\
         Take it out of the file, store the file encrypted with lm secret add, leave it out with \
         files.ignore, or list it in save.secretAllow if it is harmless.",
        found.join("\n")
    )
}

/// The configured upstream, also when nothing was ever pushed to it.
fn upstream(git: &Git) -> Option<Upstream> {
    let branch = branch(git)?;
    let get = |key: &str| git.text(&["config", "--get", &format!("branch.{branch}.{key}")]).ok();
    let (remote, target) = (get("remote")?, get("merge")?);
    Some(Upstream { branch, remote, target })
}

/// Commits the server does not have. Zero without an upstream.
pub fn unpushed(git: &Git) -> Result<usize> {
    if !git.is_repo() || upstream(git).is_none() { Ok(0) } else { git.unpushed() }
}

pub fn pull(ctx: &Ctx) -> Result<()> {
    let git = ctx.git()?;
    if !git.is_repo() {
        return Ok(());
    }
    let Some(upstream) = upstream(&git) else { return Ok(()) };
    check(&git)?;
    if let Some(problem) = fetch(&git, &upstream)? {
        bail!("cannot get changes from {}: {problem}", upstream.remote);
    }
    integrate(ctx, &git, &upstream)
}

/// Pulls and pushes. Returns the reason too when the push has to wait.
pub fn publish(ctx: &Ctx, git: &Git) -> Result<(Push, Option<String>)> {
    let Some(upstream) = upstream(git) else { return Ok((Push::NoUpstream, None)) };
    let waiting = |reason: String| Ok((Push::Waiting, Some(reason)));
    let server = || git.upstream().and_then(|name| git.text(&["rev-parse", &name]).ok());
    let mut failed: Option<(String, Option<String>)> = None;
    // Another machine can push between our pull and push.
    for _ in 0..4 {
        if let Some(problem) = fetch(git, &upstream)? {
            return waiting(problem);
        }
        if let Some((problem, _)) = failed.take_if(|(_, before)| *before == server()) {
            return waiting(problem);
        }
        integrate(ctx, git, &upstream)?;
        if let Some(tracking) = git.upstream()
            && git.text(&["rev-list", "--count", &format!("{tracking}..HEAD")])? == "0"
        {
            return Ok((Push::UpToDate, None));
        }
        let target = format!("HEAD:{}", upstream.target);
        let output = remote(git).args(["push", "-q", &upstream.remote, &target]).change().capture()?;
        if output.ok() {
            return Ok((Push::Pushed, None));
        }
        failed = Some((reason(&output.stderr), server()));
    }
    waiting("other machines keep pushing at the same time".into())
}

/// A command that reaches the server and never waits for a person or a dead line.
fn remote<'a>(git: &Git<'a>) -> Cmd<'a> {
    git.remote_cmd().env("GIT_ASKPASS", "true").env("SSH_ASKPASS_REQUIRE", "never").args([
        "-c",
        "http.lowSpeedLimit=1",
        "-c",
        "http.lowSpeedTime=60",
    ])
}

/// Returns the problem when the server cannot be reached.
fn fetch(git: &Git, upstream: &Upstream) -> Result<Option<String>> {
    let output = remote(git).args(["fetch", "-q", &upstream.remote]).change().capture()?;
    Ok((!output.ok()).then(|| reason(&output.stderr)))
}

fn reason(stderr: &str) -> String {
    let lines = stderr.lines().map(str::trim);
    let mut useful =
        lines.filter(|line| !line.is_empty() && !line.to_lowercase().starts_with("warning:"));
    useful.next().unwrap_or("git gave no reason").to_owned()
}

/// Puts local commits on top of the fetched ones.
fn integrate(ctx: &Ctx, git: &Git, upstream: &Upstream) -> Result<()> {
    let Some(tracking) = git.upstream() else { return Ok(()) };
    let theirs = git.text(&["rev-parse", &tracking])?;
    let ancestor = |one: &str, other: &str| {
        git.capture(&["merge-base", "--is-ancestor", one, other]).map(|output| output.ok())
    };
    let target = match git.head() {
        Some(head) if ancestor(&theirs, &head)? => return Ok(()),
        Some(head) if !ancestor(&head, &theirs)? => rebase(ctx, git, &head, &theirs, &tracking)?,
        _ => theirs,
    };
    // Unlike a reset, this keeps unsaved and staged work, or refuses.
    let output =
        git.cmd().args(["checkout", "-q", "-B", &upstream.branch, &target]).change().capture()?;
    if !output.ok() {
        bail!(
            "{tracking} changed files that also have uncommitted changes in {}, so nothing was \
             pulled. Commit or undo them there and try again.\n{}",
            git.dir.display(),
            output.stderr.trim()
        );
    }
    Ok(())
}

/// Rebases in a folder of its own, so the repo is untouched if it fails or is
/// interrupted. Returns the new commit.
fn rebase(ctx: &Ctx, git: &Git, head: &str, onto: &str, tracking: &str) -> Result<String> {
    let dir = ctx.paths.state().join("rebase");
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would put your commits on top of {tracking}"));
        return Ok(head.to_owned());
    }
    let clean = || {
        let _ = fs::remove_dir_all(&dir);
        let _ = git.capture(&["worktree", "prune"]);
    };
    clean();
    fs::create_dir_all(ctx.paths.state())?;
    let name = dir.display().to_string();
    let result = git
        .cmd()
        .args(["worktree", "add", "-q", "--detach", &name, head])
        .change()
        .text()
        .and_then(|_| rebase_in(&ctx.git_at(&dir), &git.dir, onto, tracking));
    clean();
    result
}

fn rebase_in(aside: &Git, repo: &Path, onto: &str, tracking: &str) -> Result<String> {
    let step = |args: &[&str]| {
        let options =
            ["-c", "core.editor=true", "-c", "rebase.updateRefs=false", "-c", "rebase.autoSquash=false"];
        aside.cmd().args(options).arg("rebase").args(args).change().capture()
    };
    let mut output = step(&["-q", onto])?;
    while !output.ok() {
        let names = aside.text(&["diff", "--name-only", "-z", "--diff-filter=U"])?;
        let names: Vec<_> = names.split('\0').filter(|name| !name.is_empty()).collect();
        if names.is_empty() {
            bail!("git could not put your commits on top of {tracking}: {}", output.stderr.trim());
        }
        for name in &names {
            if !merge_list(aside, name)? {
                bail!(conflict(repo, tracking, &names));
            }
        }
        output = step(&["--continue"])?;
    }
    aside.text(&["rev-parse", "HEAD"])
}

/// Settles a conflict in a list of `state/`. False when it is not one.
fn merge_list(aside: &Git, name: &str) -> Result<bool> {
    let Some(list) = at_path(name) else { return Ok(false) };
    let stage = |number: u8| -> Result<Option<BTreeSet<String>>> {
        let output = aside.capture(&["show", &format!(":{number}:{name}")])?;
        Ok(output.ok().then(|| output.stdout.lines().map(str::to_owned).collect()))
    };
    let (base, Some(theirs), Some(mine)) = (stage(1)?.unwrap_or_default(), stage(2)?, stage(3)?) else {
        return Ok(false);
    };
    List::write(list, &aside.dir, &merge_three(&base, &theirs, &mine))?;
    aside.cmd().args(["add", "--", name]).change().text()?;
    Ok(true)
}

fn conflict(repo: &Path, tracking: &str, names: &[&str]) -> String {
    format!(
        "{} changed here and in {tracking}, in the same lines:\n  {}\n\
         Both versions are kept: yours is committed in {}, the other one is {tracking}. Nothing was \
         pushed.\nTo settle it, run git pull --rebase in that folder, edit the files, then git add, \
         git rebase --continue and lm save.",
        if names.len() == 1 { "This file" } else { "These files" },
        names.join("\n  "),
        repo.display()
    )
}
