//! Signing in to GitHub with its own `gh` program, and creating a repo there.

use std::{fs, path::Path, time::Duration};

use lm_core::{Context, Ctx, Result, anyhow, exec::Output};
use serde::Deserialize;

use crate::{
    access::{Trouble, needs_sign_in},
    link::Link,
    support::refused,
};

const HOST: &str = "github.com";

/// What was already tried for one repo.
#[derive(Default)]
pub struct SignIn {
    used_saved: bool,
    signed_in: bool,
}

impl SignIn {
    /// Takes the next step towards access. False when nothing is left to try.
    pub fn next(&mut self, ctx: &Ctx, link: &mut Link, trouble: &Trouble) -> Result<bool> {
        if self.signed_in {
            return Ok(false);
        }
        *link = link.over_https();
        if !std::mem::replace(&mut self.used_saved, true) && has_login(ctx) {
            set_up_git(ctx)?;
            return Ok(true);
        }
        if *trouble == Trouble::NotFound {
            let question = format!(
                "{} does not exist, or your GitHub account may not open it. Sign in with another account?",
                link.url
            );
            if !ctx.ui.has_terminal() || !ctx.ui.confirm(&question)? {
                return Ok(false);
            }
        }
        if !ctx.ui.has_terminal() {
            return Err(needs_sign_in(link));
        }
        sign_in(ctx, "This repo is private.")?;
        self.signed_in = true;
        Ok(true)
    }
}

fn has_login(ctx: &Ctx) -> bool {
    ctx.have("gh") && gh(ctx, &["auth", "token", "--hostname", HOST]).ok()
}

/// `gh` that never asks and prints no colors.
fn gh<'a>(ctx: &'a Ctx, args: &[&str]) -> lm_core::exec::Cmd<'a> {
    ctx.cmd("gh").args(args).env("GH_PROMPT_DISABLED", "1").env("GH_FORCE_TTY", "").env("NO_COLOR", "1")
}

/// Makes git use the login of `gh`.
fn set_up_git(ctx: &Ctx) -> Result<()> {
    gh(ctx, &["auth", "setup-git", "--hostname", HOST]).change().text()?;
    Ok(())
}

/// Signs in unless `gh` already is.
pub fn ensure(ctx: &Ctx) -> Result<()> {
    if has_login(ctx) {
        return set_up_git(ctx);
    }
    sign_in(ctx, "")
}

/// Signs in through the browser. `why` starts the first line.
fn sign_in(ctx: &Ctx, why: &str) -> Result<()> {
    if !ctx.have("gh") {
        ctx.ui.tell("Installing gh, GitHub's sign-in program. This needs your password.")?;
        ctx.sudo("pacman").args(["-S", "--needed", "--noconfirm", "github-cli"]).run()?;
    }
    let browser = has_browser(ctx);
    if browser {
        ctx.ui.ask(format!("{why} Press Enter to sign in to GitHub in your browser.").trim_start())?;
    } else {
        ctx.ui.tell(format!("{why} Sign in to GitHub to continue.").trim_start())?;
    }

    // `gh` prints the code and then waits until the sign-in is done, so its
    // messages go to a file that is read meanwhile.
    let dir = tempfile::tempdir()?;
    let messages = dir.path().join("messages");
    let output = std::thread::scope(|scope| -> Result<Output> {
        let login = scope.spawn(|| {
            ctx.shell(
                r#"exec gh auth login --hostname "$1" --git-protocol https --web --skip-ssh-key 2>"$0""#,
            )
            .arg(&messages)
            .arg(HOST)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_FORCE_TTY", "")
            .env("NO_COLOR", "1")
            .change()
            .capture()
        });
        let mut shown = Ok(());
        while !login.is_finished() {
            if let Some((code, url)) = read_code(&messages) {
                shown = show_code(ctx, browser, &code, &url);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = login.join().map_err(|_| anyhow!("the GitHub sign-in stopped"))??;
        shown?;
        Ok(output)
    })?;
    if !output.ok() {
        let text = fs::read_to_string(&messages).unwrap_or_default();
        let last = text.lines().rfind(|line| !line.trim().is_empty()).unwrap_or("no reason given");
        return Err(refused(format!("the GitHub sign-in did not work: {}", last.trim())));
    }
    set_up_git(ctx)
}

fn show_code(ctx: &Ctx, browser: bool, code: &str, url: &str) -> Result<()> {
    if !browser {
        return ctx.ui.tell(&format!("Open {url} in a browser.\nYour code is {code}"));
    }
    let copied = ctx.have("wl-copy")
        // The copy that stays in the background must not keep our pipes open.
        && ctx.shell("wl-copy >/dev/null 2>&1").input(code).ok();
    ctx.ui.tell(&format!("Your code is {code}{}.", if copied { " (copied)" } else { "" }))?;
    if !open(ctx, url) {
        ctx.ui.tell(&format!("The browser did not open. Open {url} yourself."))?;
    }
    Ok(())
}

/// A browser can open here: a graphical session that is not used over SSH.
fn has_browser(ctx: &Ctx) -> bool {
    let set = |key: &str| ctx.env(key).is_some_and(|value| !value.is_empty());
    (set("WAYLAND_DISPLAY") || set("DISPLAY")) && !set("SSH_CONNECTION") && ctx.have("xdg-open")
}

/// Opens a page without waiting for the browser to close. A quick failure is
/// still noticed.
fn open(ctx: &Ctx, url: &str) -> bool {
    let script = r#"xdg-open "$0" >/dev/null 2>&1 & pid=$!
        for _ in {1..20}; do kill -0 $pid 2>/dev/null || { wait $pid; exit; }; sleep 0.1; done"#;
    ctx.shell(script).arg(url).ok()
}

/// Finds the code and the address in what `gh auth login` prints:
///
/// ```text
/// ! First copy your one-time code: AB12-CD34
/// Open this URL to continue in your web browser: https://github.com/login/device
/// ```
fn read_code(messages: &Path) -> Option<(String, String)> {
    let text = fs::read_to_string(messages).ok()?;
    // The last line may be half written.
    let text = &text[..text.rfind('\n')?];
    let words = || text.split_whitespace().map(|word| word.trim_matches(['(', ')', '.']));
    let part = |part: &str| {
        part.len() == 4 && part.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    };
    let code = words().find(|word| word.split_once('-').is_some_and(|(a, b)| part(a) && part(b)))?;
    let url = words().find(|word| word.starts_with("https://"))?;
    Some((code.to_owned(), url.to_owned()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repo {
    url: String,
    is_empty: bool,
    is_private: bool,
}

/// Creates a private repo. An empty private one of that name, left by an
/// interrupted run, is used as it is.
pub fn create_repo(ctx: &Ctx, name: &str) -> Result<Link> {
    let output = gh(ctx, &["repo", "create", "--private", "--", name]).change().capture()?;
    if output.ok() {
        let url = output.stdout.split_whitespace().rfind(|word| word.starts_with("https://"));
        return Link::parse(ctx, url.context("gh did not say where the new repo is")?);
    }
    let view = gh(ctx, &["repo", "view", "--json", "url,isEmpty,isPrivate", "--", name]).capture()?;
    if let Ok(repo) = serde_json::from_str::<Repo>(&view.stdout) {
        if repo.is_empty && repo.is_private {
            return Link::parse(ctx, &repo.url);
        }
        return Err(refused(format!("you already have a repo at {}", repo.url)));
    }
    Err(refused(format!("GitHub did not create the repo: {}", output.stderr.trim())))
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    #[test]
    fn reads_the_code_once_it_is_complete() {
        let sandbox = Sandbox::new();
        let read = |text: &str| read_code(&sandbox.write("messages", text));
        let first = "! First copy your one-time code: AB12-CD34\n";
        let second = "Open this URL to continue in your web browser: https://github.com/login/device";
        assert_eq!(read(""), None);
        assert_eq!(read(first), None);
        assert_eq!(read(&format!("{first}{second}")), None);
        let both = Some(("AB12-CD34".into(), "https://github.com/login/device".into()));
        assert_eq!(read(&format!("{first}{second}\n")), both);
    }
}
