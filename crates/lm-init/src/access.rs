//! Reaching a repo with git, and signing in only when it says no.

use lm_core::{Ctx, Failure, Result, exec::Cmd};

use crate::{github, link::Link, login, support::refused};

/// Why git could not reach a repo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// A sign-in is missing or was not accepted.
    Denied,
    /// Not there, or hidden from this account.
    NotFound,
    Other,
}

pub fn classify(stderr: &str) -> Trouble {
    let text = stderr.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if has(&[
        "could not read username",
        "could not read password",
        "authentication failed",
        "access denied",
        "invalid username or",
        "permission denied (",
        "too many authentication failures",
        "returned error: 401",
        "returned error: 403",
    ]) {
        Trouble::Denied
    } else if has(&[
        "not found",
        "does not exist",
        "does not appear to be a git repository",
        "returned error: 404",
    ]) {
        Trouble::NotFound
    } else {
        Trouble::Other
    }
}

/// Git for a command that reaches a server. With a terminal, SSH may ask about
/// a new server or a key's passphrase, and remembers the unlocked key in the
/// agent. Passwords are never asked: they would not work for `lm save` later.
pub fn git<'a>(ctx: &'a Ctx, dir: &std::path::Path) -> Cmd<'a> {
    let git = ctx.git_at(dir);
    if !ctx.ui.has_terminal() {
        return git.remote_cmd().env("GIT_ASKPASS", "");
    }
    let ssh = ctx.env("GIT_SSH_COMMAND").unwrap_or("ssh");
    let options = "-o ConnectTimeout=15 -o AddKeysToAgent=yes -o PasswordAuthentication=no \
                   -o KbdInteractiveAuthentication=no";
    git.cmd()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "")
        .env("GIT_SSH_COMMAND", &format!("{ssh} {options}"))
}

/// The line of git's output that says what went wrong.
pub fn reason(stderr: &str) -> String {
    let lines: Vec<_> = stderr.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let line = lines
        .iter()
        .find(|line| {
            line.starts_with("fatal:") || line.starts_with("error:") || line.starts_with("ERROR:")
        })
        .or(lines.last());
    let line = line.map_or("git gave no reason", |line| line);
    line.trim_start_matches("fatal: ")
        .trim_start_matches("error: ")
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Runs a git command on `link`, signing in and trying again when access is
/// denied. The sign-in may change `link`, for example from SSH to HTTPS.
/// Returns what git printed.
pub fn reach<'a>(ctx: &'a Ctx, link: &mut Link, command: impl Fn(&Link) -> Cmd<'a>) -> Result<String> {
    if let Some(given) = link.login.take() {
        login::keep(ctx, link, &given)?;
    }
    let mut github = github::SignIn::default();
    let mut other = login::SignIn::default();
    loop {
        let output = command(link).capture()?;
        if output.ok() {
            return Ok(output.stdout);
        }
        let trouble = classify(&output.stderr);
        let signed_in = match trouble {
            _ if ctx.opts.dry_run => false,
            Trouble::Denied | Trouble::NotFound if link.is_github() => {
                github.next(ctx, link, &trouble)?
            }
            Trouble::Denied => {
                if !ctx.ui.has_terminal() {
                    return Err(needs_sign_in(link));
                }
                other.next(ctx, link)?
            }
            _ => false,
        };
        if !signed_in {
            let why = reason(&output.stderr);
            return Err(refused(match trouble {
                Trouble::NotFound => {
                    format!("there is no repo at {}, or it is hidden from you", link.url)
                }
                _ => format!("cannot open {}: {why}", link.url),
            }));
        }
    }
}

pub fn needs_sign_in(link: &Link) -> anyhow::Error {
    Failure::needs_terminal(format!(
        "{} needs a sign-in, and there is no terminal to do it; run the same command in a terminal",
        link.url
    ))
}
