//! The calls into `age`. Everything readable is in a `SecretBox`, which clears
//! its memory and prints nothing.

use std::io::{Read, Write};

use age::{
    DecryptError, Decryptor, Encryptor, pq,
    secrecy::{ExposeSecret, ExposeSecretMut, SecretBox, SecretString},
};
use lm_core::{Context, Result, anyhow, bail};

pub type Pass = SecretString;
pub type Plain = SecretBox<Vec<u8>>;

/// Cost of one passphrase guess, as a power of two. Fixed to what the `age` tool
/// uses: by default the library measures this computer, and a slower one might
/// then refuse the key. Tests need no strong locks.
const WORK: u8 = if cfg!(test) { 10 } else { 18 };
/// The most the `age` tool accepts.
const MAX_WORK: u8 = 22;

pub fn plain(bytes: Vec<u8>) -> Plain {
    SecretBox::new(Box::new(bytes))
}

/// Reads to the end into memory that is cleared. `size` is the expected length;
/// enough room means no copy is left behind by a growing buffer.
pub fn read_plain(mut from: impl Read, size: usize) -> std::io::Result<Plain> {
    let mut plain = plain(Vec::with_capacity(size + 64));
    from.read_to_end(plain.expose_secret_mut())?;
    Ok(plain)
}

pub fn encrypt(recipient: &pq::Recipient, plain: &Plain) -> Result<Vec<u8>> {
    age::encrypt(recipient, plain.expose_secret()).map_err(|error| anyhow!("cannot encrypt: {error}"))
}

pub fn decrypt(key: &pq::Identity, locked: &[u8]) -> Result<Plain> {
    let open = || -> Result<Plain, DecryptError> {
        let reader = Decryptor::new(locked)?.decrypt(std::iter::once(key as _))?;
        Ok(read_plain(reader, locked.len())?)
    };
    open().map_err(|error| match error {
        DecryptError::NoMatchingKeys => anyhow!("it was encrypted with another key"),
        _ => anyhow!("the encrypted copy is damaged"),
    })
}

/// Locks the private key with a passphrase.
pub fn lock_key(key: &pq::Identity, pass: &Pass) -> Result<Vec<u8>> {
    let mut recipient = age::scrypt::Recipient::new(pass.clone());
    recipient.set_work_factor(WORK);
    let mut locked = vec![];
    let mut writer = Encryptor::with_recipients(std::iter::once(&recipient as _))
        .and_then(|encryptor| Ok(encryptor.wrap_output(&mut locked)?))
        .map_err(|error| anyhow!("cannot lock the key: {error}"))?;
    writer.write_all(key.to_string().expose_secret().as_bytes())?;
    writer.write_all(b"\n")?;
    writer.finish()?;
    Ok(locked)
}

/// Unlocks the private key. None means the passphrase is wrong.
pub fn unlock_key(locked: &[u8], pass: &Pass) -> Result<Option<pq::Identity>> {
    let damaged = "secrets/key.age is damaged";
    let decryptor = Decryptor::new(locked).ok().context(damaged)?;
    if !decryptor.is_scrypt() {
        bail!("secrets/key.age is not locked with a passphrase");
    }
    let mut unlock = age::scrypt::Identity::new(pass.clone());
    unlock.set_max_work_factor(MAX_WORK);
    let reader = match decryptor.decrypt(std::iter::once(&unlock as _)) {
        Ok(reader) => reader,
        Err(DecryptError::DecryptionFailed | DecryptError::KeyDecryptionFailed) => return Ok(None),
        Err(_) => bail!(damaged),
    };
    let text = read_plain(reader, locked.len()).ok().context(damaged)?;
    let text = std::str::from_utf8(text.expose_secret()).ok().context(damaged)?;
    let line = text.lines().find(|line| !line.is_empty() && !line.starts_with('#'));
    Ok(Some(line.and_then(|line| line.trim().parse().ok()).context(damaged)?))
}
