//! The `secrets/` folder of the config repo.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use age::pq;
use lm_core::{Context, Ctx, Result, bail, fsx};

use crate::crypt::{self, Pass};

const RECIPIENT: &str = "recipient.txt";
const KEY: &str = "key.age";

pub struct Store {
    dir: PathBuf,
    /// The next `secrets/` while it is being made.
    new: PathBuf,
    /// The previous one while they are being swapped.
    old: PathBuf,
}

impl Store {
    /// Opens the folder, which may not exist yet. If a swap was interrupted
    /// between its two renames, the old folder is put back first.
    pub fn open(ctx: &Ctx) -> Result<Self> {
        let repo = ctx.repo()?;
        let mut store = Self {
            dir: repo.join("secrets"),
            new: repo.join(".secrets.new"),
            old: repo.join(".secrets.old"),
        };
        if store.old.exists() {
            if store.dir.exists() {
                if !ctx.opts.dry_run {
                    remove_folder(&store.old)?;
                }
            } else if ctx.opts.dry_run {
                store.dir = store.old.clone();
            } else {
                fs::rename(&store.old, &store.dir).context("cannot put the secrets folder back")?;
            }
        }
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn has_key(&self) -> bool {
        self.dir.join(KEY).is_file()
    }

    pub fn is_empty(&self) -> bool {
        fs::read_dir(&self.dir).map_or(true, |mut files| files.next().is_none())
    }

    /// The locked private key.
    pub fn key(&self) -> Result<Vec<u8>> {
        fs::read(self.dir.join(KEY)).context("cannot read secrets/key.age")
    }

    /// The public key.
    pub fn recipient(&self) -> Result<pq::Recipient> {
        if !self.has_key() {
            bail!("there is no key for encrypted files yet; run lm secret init");
        }
        let text = fs::read_to_string(self.dir.join(RECIPIENT)).unwrap_or_default();
        text.trim().parse().ok().context(
            "secrets/recipient.txt is missing or damaged; lm secret passphrase writes it again from the key",
        )
    }

    /// Writes the key pair, locked with `pass`.
    pub fn write_key(&self, key: &pq::Identity, pass: &Pass) -> Result<()> {
        write_key(&self.dir, key, pass)
    }

    /// The encrypted copy of `path`, which is relative to `~`.
    pub fn file(&self, path: &str) -> PathBuf {
        self.dir.join("files").join(format!("{path}.age"))
    }

    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>> {
        let file = self.file(path);
        match fs::read(&file) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
                Ok(None)
            }
            Err(error) => Err(error).with_context(|| format!("cannot read {}", file.display())),
        }
    }

    pub fn write(&self, path: &str, locked: &[u8]) -> Result<()> {
        fsx::write_atomic(&self.file(path), locked, None)
    }

    /// Deletes the encrypted copy and the folders it leaves empty.
    pub fn delete(&self, path: &str) -> Result<()> {
        let file = self.file(path);
        fs::remove_file(&file).with_context(|| format!("cannot delete {}", file.display()))?;
        for folder in file.ancestors().skip(1).take_while(|folder| *folder != self.dir) {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
        Ok(())
    }

    /// Creates the folder with a new key pair in one step.
    pub fn create(&self, key: &pq::Identity, pass: &Pass) -> Result<()> {
        self.prepare(|new| write_key(new, key, pass))?;
        // An empty folder may be there; a rename replaces only an empty one.
        fs::rename(&self.new, &self.dir).context("cannot create the secrets folder")
    }

    /// Replaces the key pair and passes every encrypted file through `change`.
    /// All of it is written next to the old folder first, so until the swap at
    /// the end nothing old is touched. Returns the paths.
    pub fn replace(
        &self,
        key: &pq::Identity,
        pass: &Pass,
        mut change: impl FnMut(&str, &[u8]) -> Result<Vec<u8>>,
    ) -> Result<Vec<String>> {
        let mut paths = vec![];
        self.prepare(|new| {
            write_key(new, key, pass)?;
            for name in walk(&self.dir, Path::new(""))? {
                let from = self.dir.join(&name);
                let to = new.join(&name);
                let shown = name.to_string_lossy();
                if let Some(path) =
                    shown.strip_prefix("files/").and_then(|name| name.strip_suffix(".age"))
                {
                    let locked =
                        fs::read(&from).with_context(|| format!("cannot read secrets/{shown}"))?;
                    let changed = change(path, &locked).with_context(|| format!("secrets/{shown}"))?;
                    fsx::write_atomic(&to, &changed, None)?;
                    paths.push(path.to_owned());
                } else if shown != KEY && shown != RECIPIENT {
                    fsx::copy(&from, &to)?;
                }
            }
            Ok(())
        })?;
        fs::rename(&self.dir, &self.old).context("cannot replace the secrets folder")?;
        if let Err(error) = fs::rename(&self.new, &self.dir) {
            fs::rename(&self.old, &self.dir).context("cannot put the secrets folder back")?;
            return Err(error).context("cannot replace the secrets folder");
        }
        remove_folder(&self.old)?;
        Ok(paths)
    }

    /// Fills the new folder, or leaves none behind.
    fn prepare(&self, fill: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        remove_folder(&self.new)?;
        fill(&self.new).inspect_err(|_| {
            let _ = fs::remove_dir_all(&self.new);
        })
    }
}

fn write_key(dir: &Path, key: &pq::Identity, pass: &Pass) -> Result<()> {
    let locked = crypt::lock_key(key, pass)?;
    fsx::write_atomic(&dir.join(RECIPIENT), format!("{}\n", key.to_public()).as_bytes(), None)?;
    fsx::write_atomic(&dir.join(KEY), &locked, Some(0o600))
}

fn remove_folder(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("cannot delete {}", dir.display()))
        }
        _ => Ok(()),
    }
}

/// Files and links below `dir`, sorted, relative to it.
fn walk(dir: &Path, below: &Path) -> Result<Vec<PathBuf>> {
    let mut found = vec![];
    let path = dir.join(below);
    for child in fs::read_dir(&path).with_context(|| format!("cannot read {}", path.display()))? {
        let child = child?;
        let name = below.join(child.file_name());
        if child.file_type()?.is_dir() {
            found.extend(walk(dir, &name)?);
        } else {
            found.push(name);
        }
    }
    found.sort();
    Ok(found)
}
