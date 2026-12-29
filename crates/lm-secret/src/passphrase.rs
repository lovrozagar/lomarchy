//! Asking for the secrets passphrase and choosing a new one.

use age::{
    pq,
    secrecy::{ExposeSecret, SecretBox, SecretString},
};
use lm_core::{Ctx, Result, bail};

use crate::{
    crypt::{self, Pass},
    store::Store,
};

/// Asks for the passphrase; gets the number of wrong answers so far.
pub type Ask<'a> = &'a mut dyn FnMut(usize) -> Result<Pass>;

const TRIES: usize = 3;

pub enum Unlocked {
    Key(Box<pq::Identity>),
    Wrong,
    /// Enter was pressed instead.
    Skipped,
}

/// Asks up to three times.
pub fn unlock(store: &Store, ask: Ask) -> Result<Unlocked> {
    let locked = store.key()?;
    for attempt in 0..TRIES {
        let pass = ask(attempt)?;
        if pass.expose_secret().is_empty() {
            return Ok(Unlocked::Skipped);
        }
        if let Some(key) = crypt::unlock_key(&locked, &pass)? {
            return Ok(Unlocked::Key(Box::new(key)));
        }
    }
    Ok(Unlocked::Wrong)
}

pub fn ask(ctx: &Ctx, attempt: usize, question: &str) -> Result<Pass> {
    if attempt > 0 {
        ctx.ui.tell("Wrong passphrase.")?;
    }
    hidden(ctx, question)
}

fn hidden(ctx: &Ctx, question: &str) -> Result<Pass> {
    // Boxed first, so the typed text itself is cleared after the exact copy.
    let typed = SecretBox::new(Box::new(ctx.ui.secret(question)?));
    Ok(SecretString::from(typed.expose_secret().as_str()))
}

/// Unlocks the key for a command that cannot go on without it.
pub fn require(ctx: &Ctx, store: &Store) -> Result<Box<pq::Identity>> {
    match unlock(store, &mut |attempt| ask(ctx, attempt, "Current secrets passphrase:"))? {
        Unlocked::Key(key) => Ok(key),
        Unlocked::Wrong => bail!("wrong passphrase; nothing was changed"),
        Unlocked::Skipped => bail!("no passphrase was typed; nothing was changed"),
    }
}

/// A new passphrase, asked for like `ssh-keygen` does. Nothing when Enter is
/// pressed instead.
pub fn choose(ctx: &Ctx) -> Result<Option<Pass>> {
    loop {
        let pass = hidden(ctx, "Enter passphrase (empty to skip):")?;
        if pass.expose_secret().is_empty() {
            return Ok(None);
        }
        if hidden(ctx, "Enter same passphrase again:")?.expose_secret() == pass.expose_secret() {
            return Ok(Some(pass));
        }
        ctx.ui.tell("Passphrases do not match. Try again.")?;
    }
}
