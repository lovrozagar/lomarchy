//! `lm doctor`

use std::path::PathBuf;

use clap::{ArgMatches, Command};
use lm_apply::{Patch, PatchState};
use lm_core::{
    Config, Ctx, Def, Exit, Result, Section, config_file::NAME, ignore::Ignore, state::List, tracked,
};
use serde::Serialize;
use serde_json::json;

use crate::{config, program, user};

pub fn def() -> Def {
    Def {
        section: Section::Setup,
        build: || {
            Command::new("doctor")
                .about("Check programs, config, repo access, patches and links, with a fix for each problem")
                .after_help("Example:\n  lm doctor")
        },
        run,
    }
}

#[derive(Debug, Serialize)]
struct Check {
    name: &'static str,
    ok: bool,
    detail: String,
    fix: Option<String>,
}

fn good(name: &'static str, detail: impl Into<String>) -> Check {
    Check { name, ok: true, detail: detail.into(), fix: None }
}

fn bad(name: &'static str, detail: impl Into<String>, fix: impl Into<String>) -> Check {
    Check { name, ok: false, detail: detail.into(), fix: Some(fix.into()) }
}

fn run(ctx: &Ctx, _: &ArgMatches) -> Result<Exit> {
    let config = ctx.config().ok();
    let mut checks = vec![programs(ctx, config.as_ref()), binary(ctx), commands(ctx)];
    checks.push(match ctx.repo() {
        Ok(repo) => settings(ctx, &repo),
        Err(error) => bad("config", format!("{error:#}"), "lm init"),
    });
    if ctx.repo().is_ok_and(|repo| repo.is_dir()) {
        checks.push(upstream(ctx)?);
    }
    if let Some(config) = &config {
        checks.push(patches(ctx, config));
        checks.push(links(ctx, config)?);
    }
    for check in &checks {
        let mark = if check.ok { "ok" } else { "problem" };
        ctx.ui.print(format!("{mark:<7}  {:<8}  {}", check.name, check.detail));
        if let Some(fix) = &check.fix {
            ctx.ui.print(format!("{:<7}  {:<8}  Fix: {fix}", "", ""));
        }
    }
    ctx.ui.json(&json!({ "checks": checks }))?;
    Ok(if checks.iter().all(|check| check.ok) { Exit::Ok } else { Exit::Problems })
}

/// The first few, and how many more there are.
fn some(items: &[String]) -> String {
    match items.len() {
        0..=3 => items.join(", "),
        count => format!("{} and {} more", items[..3].join(", "), count - 3),
    }
}

/// What every command needs, and what the lists in `state/` need.
fn programs(ctx: &Ctx, config: Option<&Config>) -> Check {
    let mut needed = vec![
        ("bash", "bash"),
        ("git", "git"),
        ("hyprctl", "hyprland"),
        ("omarchy", "omarchy"),
        ("pacman", "pacman"),
        ("sudo", "sudo"),
        ("systemctl", "systemd"),
    ];
    let helper = config.map(|config| config.packages.aur_helper.word());
    if let (Some(config), Some(helper), Ok(repo)) = (config, &helper, ctx.repo()) {
        for (list, program, package) in [
            (List::Aur, helper.as_str(), helper.as_str()),
            (List::Flatpaks, "flatpak", "flatpak"),
            (List::VscodeExtensions, "code", "visual-studio-code-bin"),
        ] {
            let used = list.read(&repo).is_ok_and(|items| !items.is_empty());
            if used && list.enabled(&config.capture) {
                needed.push((program, package));
            }
        }
    }
    needed.retain(|(program, _)| !ctx.have(program));
    let (missing, packages): (Vec<_>, Vec<_>) = needed.into_iter().unzip();
    if missing.is_empty() {
        return good("programs", "everything lm needs is installed");
    }
    bad(
        "programs",
        format!("not installed: {}", missing.join(", ")),
        format!("omarchy pkg add {}", packages.join(" ")),
    )
}

fn binary(ctx: &Ctx) -> Check {
    let own = ctx.paths.home.join(".local/bin/lm");
    let shown = ctx.paths.tilde(&own);
    if !lm_core::fsx::is_executable(&own) {
        return bad("lm", format!("{shown} is missing or not executable"), "run the install line again");
    }
    match ctx.which("lm") {
        Some(found) if found.canonicalize().ok() == own.canonicalize().ok() => {
            good("lm", format!("{shown} is on PATH"))
        }
        Some(found) => bad(
            "lm",
            format!("{} runs instead of {shown}", found.display()),
            "remove it, or put ~/.local/bin first on PATH",
        ),
        None => {
            bad("lm", "~/.local/bin is not on PATH", "add ~/.local/bin to PATH in your shell config")
        }
    }
}

fn commands(ctx: &Ctx) -> Check {
    let found = user::find(ctx, &program::reserved(&crate::builtins()));
    let mut problems = found.problems;
    let mut fixes = vec![];
    if !problems.is_empty() {
        fixes.push("rename the command in its `# lm:` line or correct the line");
    }
    let mut locked: Vec<_> = found
        .commands
        .iter()
        .filter(|command| !lm_core::fsx::is_executable(&command.script))
        .map(|command| format!("{} is not executable", ctx.paths.tilde(&command.script)))
        .collect();
    locked.dedup();
    if !locked.is_empty() {
        fixes.push("run chmod +x on the script");
        problems.append(&mut locked);
    }
    if let Ok(config) = ctx.config() {
        let mut missing = config.commands.paths;
        missing.retain(|folder| {
            !user::default_folders().contains(folder) && !ctx.paths.expand(folder).is_dir()
        });
        if !missing.is_empty() {
            fixes.push("correct commands.paths with lm config edit");
            problems.push(format!("commands.paths: {} is not a folder", missing.join(", ")));
        }
    }
    if problems.is_empty() {
        good("commands", format!("{} of your own", found.commands.len()))
    } else {
        bad("commands", problems.join("; "), fixes.join("; "))
    }
}

fn settings(ctx: &Ctx, repo: &std::path::Path) -> Check {
    if !repo.is_dir() {
        return bad("config", format!("{} does not exist", ctx.paths.tilde(repo)), "lm init");
    }
    let problems = match ctx.config() {
        Err(error) => return bad("config", format!("{error:#}").replace('\n', "; "), "lm config edit"),
        Ok(config) => config::problems(ctx, &config),
    };
    match problems {
        Err(error) => bad("config", format!("{error:#}"), "lm config check"),
        Ok(found) if found.is_empty() => {
            good("config", format!("{} is valid", ctx.paths.tilde(&repo.join(NAME))))
        }
        Ok(found) => {
            let found: Vec<_> = found.iter().map(ToString::to_string).collect();
            bad("config", some(&found), "lm config check lists them all; correct each file")
        }
    }
}

/// Never asks and gives up after a while, so a dead server cannot hold it.
fn upstream(ctx: &Ctx) -> Result<Check> {
    let git = ctx.git()?;
    if !git.is_repo() {
        return Ok(bad("repo", format!("{} is not a git repo", ctx.paths.tilde(git.path())), "lm init"));
    }
    if git.text(&["remote"])?.is_empty() {
        return Ok(good("repo", "no upstream; saves stay on this machine"));
    }
    let ssh = ctx.env("GIT_SSH_COMMAND").unwrap_or("ssh");
    let output = ctx
        .cmd("timeout")
        .args(["20", "git", "-C"])
        .arg(git.path())
        .args(["ls-remote", "--quiet", "--heads"])
        .env("LC_ALL", "C")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "false")
        .env("GIT_SSH_COMMAND", &format!("{ssh} -o BatchMode=yes -o ConnectTimeout=15"))
        .capture()?;
    let fix = "check the link with lm repo show, then your network and sign-in";
    Ok(match output.code {
        0 => good("repo", "the upstream answers"),
        124 => bad("repo", "the upstream does not answer", fix),
        _ => {
            let reason =
                output.stderr.lines().find(|line| !line.trim().is_empty()).unwrap_or("git failed");
            bad("repo", format!("cannot reach the upstream: {}", reason.trim()), fix)
        }
    })
}

fn patches(ctx: &Ctx, config: &Config) -> Check {
    match lm_apply::patches(ctx, config) {
        Ok(found) => judge(&found),
        Err(error) => bad("patches", format!("{error:#}"), "lm patch check"),
    }
}

fn judge(found: &[Patch]) -> Check {
    let named = |state: PatchState| {
        let names = found.iter().filter(|patch| patch.state == state).map(|patch| patch.name.clone());
        names.collect::<Vec<_>>()
    };
    let (missing, broken) = (named(PatchState::Missing), named(PatchState::Broken));
    let (mut details, mut fixes) = (vec![], vec![]);
    if !missing.is_empty() {
        details.push(format!("not installed: {}", missing.join(", ")));
        fixes.push("lm apply --only system".to_owned());
    }
    if !broken.is_empty() {
        details.push(format!("no longer fits this Omarchy: {}", broken.join(", ")));
        fixes.push(format!("update the script of {}, then lm patch apply", broken.join(", ")));
    }
    if details.is_empty() {
        let unknown = named(PatchState::CannotCheck);
        let mut text = format!("{} in place", found.len() - unknown.len());
        if !unknown.is_empty() {
            text += &format!("; not checked, no --check in the script: {}", unknown.join(", "));
        }
        return good("patches", text);
    }
    bad("patches", details.join("; "), fixes.join("; "))
}

fn links(ctx: &Ctx, config: &Config) -> Result<Check> {
    let ignore = Ignore::new(&config.files.ignore)?;
    let tracked = tracked::list(ctx, config)?;
    let mut broken: Vec<PathBuf> =
        tracked.iter().flat_map(|item| config::files(&item.here, &ignore)).collect();
    broken.retain(|path| path.is_symlink() && path.metadata().is_err());
    broken.sort();
    broken.dedup();
    let broken: Vec<_> = broken.iter().map(|path| ctx.paths.tilde(path)).collect();
    Ok(match broken.is_empty() {
        true => good("links", "no broken links among tracked files"),
        false => bad(
            "links",
            format!("broken: {}", some(&broken)),
            "remove each link, or restore what it points to",
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patches_that_are_missing_or_no_longer_fit() {
        let patch = |name: &str, state| Patch { name: name.into(), state };
        assert!(judge(&[patch("a", PatchState::Applied)]).ok);
        let found = judge(&[patch("a", PatchState::Missing), patch("b", PatchState::Broken)]);
        assert!(!found.ok);
        assert_eq!(found.detail, "not installed: a; no longer fits this Omarchy: b");
        let fix = found.fix.unwrap();
        assert!(fix.contains("lm apply --only system") && fix.contains("lm patch apply"), "{fix}");
    }
}
