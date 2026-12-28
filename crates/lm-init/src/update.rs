//! `lm update`: replaces `~/.local/bin/lm` with the latest release.

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use clap::{ArgMatches, Command};
use lm_core::{Context, Ctx, Exit, Result, bail, fsx};
use serde_json::json;

/// Where releases are, unless `LM_RELEASE_URL` says otherwise. `install.sh`
/// reads the same variable.
const RELEASE: &str = "https://github.com/lovrozagar/lomarchy/releases/latest/download";
const ASSET: &str = "lm-x86_64-linux";

pub fn command() -> Command {
    Command::new("update").about("Update lm to the latest release").after_help(
        "LM_RELEASE_URL changes where the release is taken from.\n\nExamples:\n  lm update\n  lm update --dry-run",
    )
}

pub fn run(ctx: &Ctx, _: &ArgMatches) -> Result<Exit> {
    let bin = ctx.paths.home.join(".local/bin");
    let lm = bin.join("lm");
    let shown = ctx.paths.tilde(&lm);
    if let Ok(link) = fs::read_link(&lm) {
        bail!("{shown} is a link to {}; update that program instead", ctx.paths.tilde(&link));
    }
    let base = ctx.env("LM_RELEASE_URL").unwrap_or(RELEASE).trim_end_matches('/');
    let old = env!("CARGO_PKG_VERSION");
    let done = |updated: bool, version: &str| {
        ctx.ui.json(&json!({ "updated": updated, "version": version, "previous": old }))?;
        Ok(Exit::Ok)
    };

    let scratch = tempfile::tempdir()?;
    let sum = checksum(ctx, base, scratch.path())?;
    if fs::read(&lm).is_ok_and(|bytes| fsx::sha256(&bytes) == sum) {
        ctx.ui.print(format!("lm {old} is the latest release"));
        return done(false, old);
    }

    // On the same disk as `lm`, so that replacing it is one step.
    if !ctx.opts.dry_run {
        fs::create_dir_all(&bin)?;
    }
    let place = if bin.is_dir() && !ctx.opts.dry_run { &bin } else { scratch.path() };
    let near = tempfile::Builder::new().prefix(".lm-update-").tempdir_in(place)?;
    let new = near.path().join("lm");
    ctx.ui.title("Downloading the latest release");
    fetch(ctx, &format!("{base}/{ASSET}"), &new)?;
    if fsx::sha256(&fs::read(&new)?) != sum {
        bail!("the download does not match its checksum, so nothing was changed");
    }
    fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    let version = version_of(ctx, &new)?;
    if number(&version) < number(old) {
        ctx.ui.print(format!("lm {old} is newer than the latest release, {version}"));
        return done(false, old);
    }
    ctx.ui.info(format!("Replaces {shown} {old} with {version}"));
    if ctx.opts.dry_run {
        return done(false, old);
    }
    if !ctx.ui.confirm("Update lm?")? {
        ctx.ui.info("Nothing changed.");
        return done(false, old);
    }
    fs::rename(&new, &lm).with_context(|| format!("cannot replace {shown}"))?;
    let alias = bin.join("lomarchy");
    if alias.symlink_metadata().is_err() {
        symlink("lm", &alias)?;
    }
    ctx.ui.print(format!("Updated lm from {old} to {version}"));
    done(true, &version)
}

/// The published checksum of the program.
fn checksum(ctx: &Ctx, base: &str, scratch: &Path) -> Result<String> {
    let file = scratch.join("sum");
    fetch(ctx, &format!("{base}/{ASSET}.sha256"), &file)?;
    let text = fs::read(&file)?;
    let text = String::from_utf8_lossy(&text);
    let sum = text.split_whitespace().next().unwrap_or_default().to_lowercase();
    if sum.len() != 64 || !sum.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("the release has no valid checksum, so nothing was changed");
    }
    Ok(sum)
}

fn fetch(ctx: &Ctx, url: &str, to: &Path) -> Result<()> {
    let curl = ctx.cmd("curl").args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "-o"]);
    let output = curl.arg(to).arg("--").arg(url).capture()?;
    if !output.ok() {
        bail!("cannot download {url}: {}", output.stderr.trim());
    }
    Ok(())
}

/// Runs the new program once, so one that does not work here is never installed.
fn version_of(ctx: &Ctx, new: &Path) -> Result<String> {
    let output = ctx.cmd(&new.to_string_lossy()).arg("--version").capture()?;
    let version = output.stdout.trim().strip_prefix("lm ").filter(|_| output.ok());
    Ok(version.context("the new release does not run here, so nothing was changed")?.to_owned())
}

/// `1.2.3` as numbers that compare.
fn number(version: &str) -> Vec<u64> {
    let plain = version.split(['-', '+']).next().unwrap_or_default();
    plain.split('.').map(|part| part.parse().unwrap_or(0)).collect()
}
