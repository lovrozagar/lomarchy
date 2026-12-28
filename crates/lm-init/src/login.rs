//! Signing in to any other git host: an access token, or an SSH key.

use std::path::PathBuf;

use lm_core::{Ctx, Result, bail};

use crate::{
    link::{Link, Login, Place, Scheme},
    support::refused,
};

/// What was already tried for one repo.
#[derive(Default)]
pub struct SignIn {
    token_used: bool,
    key_shown: bool,
}

impl SignIn {
    /// Takes the next step towards access. False when the user gives up or the
    /// token was not accepted.
    pub fn next(&mut self, ctx: &Ctx, link: &mut Link) -> Result<bool> {
        if self.token_used {
            return Ok(false);
        }
        if self.key_shown {
            let answer = ctx.ui.ask(&format!(
                "{} does not accept the key yet. Press Enter to try again, or type q to stop.",
                link.host()
            ))?;
            return Ok(answer.is_empty());
        }
        let way = if link.has_https() {
            let question = format!("{} needs a sign-in. How do you want to sign in?", link.host());
            ctx.ui.choose(&question, &["Paste an access token", "Use an SSH key"])?
        } else {
            1
        };
        if way == 0 {
            *link = link.over_https();
            let user = ctx.ui.ask(&format!("User name on {} (Enter if it needs none):", link.host()))?;
            let password = ctx.ui.secret("Access token (not shown while you type):")?.trim().to_owned();
            if password.is_empty() {
                return Err(refused("no token was entered"));
            }
            keep(ctx, link, &Login { user, password })?;
            self.token_used = true;
        } else {
            let key = public_key(ctx)?;
            *link = link.over_ssh();
            ctx.ui
                .tell(&format!("Add this public key to your account on {}:\n\n{key}\n", link.host()))?;
            ctx.ui.ask("Press Enter when it is added.")?;
            self.key_shown = true;
        }
        Ok(true)
    }
}

/// Hands a login to git, which stores it and uses it from now on.
pub fn keep(ctx: &Ctx, link: &Link, login: &Login) -> Result<()> {
    let Place::Server { scheme, host, port, .. } = &link.place else { return Ok(()) };
    let protocol = if *scheme == Scheme::Http { "http" } else { "https" };
    if protocol == "http" {
        ctx.ui.warn(format!(
            "{host} is reached without encryption, so others on the network can read the token"
        ));
    }
    let host = port.as_ref().map_or(host.clone(), |port| format!("{host}:{port}"));
    // Hosts that check only the token still want some name.
    let user = if login.user.is_empty() { "oauth2" } else { &login.user };
    if (user.to_owned() + &login.password).chars().any(char::is_control) {
        return Err(refused("the user name or token contains characters that cannot be part of it"));
    }
    set_up_store(ctx, &format!("{protocol}://{host}"))?;
    let about = format!("protocol={protocol}\nhost={host}\nusername={user}\n");
    let git = |action| {
        ctx.git_at(&ctx.paths.home).cmd().env("GIT_TERMINAL_PROMPT", "0").args(["credential", action])
    };
    git("approve").input(format!("{about}password={}\n\n", login.password)).change().text()?;
    if !ctx.opts.dry_run {
        let stored = git("fill").env("GIT_ASKPASS", "").input(format!("{about}\n")).capture()?;
        if !stored.stdout.lines().any(|line| line.strip_prefix("password=") == Some(&login.password)) {
            bail!("git did not store the token; check credential.helper in your git settings");
        }
    }
    Ok(())
}

/// Git forgets logins unless a credential helper is set. Sets one for this host
/// only, when there is none.
fn set_up_store(ctx: &Ctx, address: &str) -> Result<()> {
    let git = ctx.git_at(&ctx.paths.home);
    let helper = git.capture(&["config", "--get-urlmatch", "credential.helper", address])?;
    if !helper.stdout.trim().is_empty() {
        return Ok(());
    }
    let keyring = PathBuf::from(git.text(&["--exec-path"])?).join("git-credential-libsecret");
    let session = ctx.env("DBUS_SESSION_BUS_ADDRESS").is_some()
        && (ctx.env("WAYLAND_DISPLAY").is_some() || ctx.env("DISPLAY").is_some());
    let (helper, place) = if session && lm_core::fsx::is_executable(&keyring) {
        ("libsecret", "in the system keyring")
    } else {
        ("store", "in ~/.git-credentials, which only you can read but which is not encrypted")
    };
    ctx.ui.warn(format!("Git has no place to keep logins yet, so this one is kept {place}."));
    let key = format!("credential.{address}.helper");
    git.cmd().args(["config", "--global", &key, helper]).change().run()
}

/// The public half of the user's SSH key, making the key first if there is none.
fn public_key(ctx: &Ctx) -> Result<String> {
    let dir = ctx.paths.home.join(".ssh");
    let names = ["id_ed25519", "id_ecdsa", "id_rsa"];
    let key = match names.iter().map(|name| dir.join(name)).find(|key| key.exists()) {
        Some(key) => key,
        None => {
            let key = dir.join(names[0]);
            ctx.ui.tell(
                "Making a new SSH key. A passphrase protects it; with one, automatic saves can \
                 push only while the key is unlocked.",
            )?;
            let user = ctx.env("USER").unwrap_or("user");
            let comment = format!("{user}@{}", ctx.hostname()?);
            ctx.cmd("ssh-keygen")
                .args(["-t", "ed25519", "-C", &comment, "-f"])
                .arg(&key)
                .change()
                .run()?;
            key
        }
    };
    match std::fs::read_to_string(key.with_extension("pub")) {
        Ok(text) => Ok(text.trim().to_owned()),
        // Made from the private key, which asks for its passphrase.
        Err(_) => ctx.cmd("ssh-keygen").args(["-y", "-f"]).arg(&key).text(),
    }
}
