//! Asking for the secrets passphrase and choosing a new one.

use std::{fs::File, io::Read};

use age::{
    pq,
    secrecy::{ExposeSecret, ExposeSecretMut, SecretBox, SecretString},
};
use lm_core::{Context, Ctx, Result, bail};

use crate::{
    crypt::{self, Pass},
    store::Store,
};

/// Asks for the passphrase; gets the number of wrong answers so far.
pub type Ask<'a> = &'a mut dyn FnMut(usize) -> Result<Pass>;

const TRIES: usize = 3;
const SHORTEST: usize = 12;

/// The English BIP-39 list: 2048 short words (MIT).
pub const WORDS: &str = include_str!("words.txt");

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

/// A new passphrase, typed twice or made of random words.
pub fn choose(ctx: &Ctx) -> Result<Pass> {
    let ui = &ctx.ui;
    let kinds = ["Type my own", "Suggest six random words"];
    if ui
        .choose("Choose a new secrets passphrase. Without it, the files cannot be recovered.", &kinds)?
        == 1
    {
        let words = random_words()?;
        ui.tell("Write these words down or put them in your password manager:")?;
        ui.tell(words.expose_secret())?;
        while hidden(ctx, "Type them to confirm:")?.expose_secret() != words.expose_secret() {
            ui.tell("That is not the same. The words are separated by single spaces.")?;
        }
        return Ok(words);
    }
    loop {
        let pass = hidden(ctx, "New secrets passphrase:")?;
        if let Err(error) = check(&pass) {
            ui.tell(&format!("{error}."))?;
        } else if hidden(ctx, "The same again:")?.expose_secret() == pass.expose_secret() {
            return Ok(pass);
        } else {
            ui.tell("The two are not the same.")?;
        }
    }
}

/// Anyone with the repo can guess offline, so a short one is refused.
pub fn check(pass: &Pass) -> Result<()> {
    if pass.expose_secret().trim().chars().count() < SHORTEST {
        bail!("Use at least {SHORTEST} characters");
    }
    Ok(())
}

pub fn random_words() -> Result<Pass> {
    let mut random = SecretBox::new(Box::new([0u8; 12]));
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(random.expose_secret_mut()))
        .context("cannot get random numbers from the system")?;
    let list: Vec<_> = WORDS.lines().collect();
    // 2048 words divide the range of two bytes evenly, so each is equally likely.
    let picked: Vec<_> = random
        .expose_secret()
        .as_chunks()
        .0
        .iter()
        .map(|two| list[usize::from(u16::from_be_bytes(*two)) % list.len()])
        .collect();
    Ok(SecretString::from(picked.join(" ")))
}
