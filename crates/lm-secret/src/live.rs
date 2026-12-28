//! The readable files under `~`.

use std::{
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
};

use age::secrecy::ExposeSecret;
use lm_core::{Context, Ctx, Result, bail, fsx};

use crate::crypt::{self, Plain};

/// Where `path`, relative to `~`, really is. Links are followed only inside
/// `~`, and never into the config repo, where the text would be published.
pub fn locate(ctx: &Ctx, path: &str) -> Result<PathBuf> {
    let home = fs::canonicalize(&ctx.paths.home).context("cannot open the home folder")?;
    let mut at = home.clone();
    for part in Path::new(path).components() {
        let next = at.join(part);
        let linked = fs::symlink_metadata(&next).is_ok_and(|meta| meta.is_symlink());
        at = if linked {
            fs::canonicalize(&next)
                .with_context(|| format!("{} is a broken link", ctx.paths.tilde(&next)))?
        } else {
            next
        };
        if !at.starts_with(&home) {
            bail!("a link leads outside your home folder, to {}", at.display());
        }
    }
    let repo = ctx.repo()?;
    if at.starts_with(fs::canonicalize(&repo).unwrap_or(repo)) {
        bail!("it is inside the config repo");
    }
    Ok(at)
}

/// The content, or None if there is no such file. Anything that is there but
/// cannot be used is an error, so it never counts as deleted.
pub fn read(ctx: &Ctx, path: &str, max: u64) -> Result<Option<Plain>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    let real = locate(ctx, path)?;
    let meta = match fs::metadata(&real) {
        Ok(meta) => meta,
        Err(error) if matches!(error.kind(), NotFound | NotADirectory) => return Ok(None),
        Err(error) => return Err(error).context("cannot read it"),
    };
    if meta.is_dir() {
        bail!("it is a folder; list its files one by one");
    }
    if !meta.is_file() {
        bail!("it is not a regular file");
    }
    if meta.len() > max {
        bail!("it is larger than save.maxFileSize");
    }
    let file = fs::File::open(&real).context("cannot read it")?;
    Ok(Some(crypt::read_plain(file, meta.len() as usize).context("cannot read it")?))
}

pub fn write(ctx: &Ctx, path: &str, plain: &Plain) -> Result<()> {
    write_private(&locate(ctx, path)?, plain)
}

pub fn delete(ctx: &Ctx, path: &str) -> Result<()> {
    locate(ctx, path)?;
    fs::remove_file(ctx.paths.home.join(path)).context("cannot delete it")
}

/// Writes in one step with mode 0600, in a folder made with 0700 if missing.
pub fn write_private(path: &Path, plain: &Plain) -> Result<()> {
    let folder = path.parent().context("no parent folder")?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(|| format!("cannot create {}", folder.display()))?;
    fsx::write_atomic(path, plain.expose_secret(), Some(0o600))
}
