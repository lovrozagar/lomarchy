//! What a command gets: paths, options, the connected repo, output and programs.

use std::{
    collections::BTreeMap,
    fs::{File, TryLockError},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::{
    config::Config,
    config_file::{ConfigFile, NAME},
    exec::Cmd,
    failure::Failure,
    fsx,
    git::Git,
    paths::Paths,
    record::Record,
    ui::Ui,
};

/// Options every command accepts.
#[derive(Clone, Debug, Default)]
pub struct Globals {
    pub json: bool,
    pub yes: bool,
    pub dry_run: bool,
    pub quiet: bool,
    pub no_color: bool,
    pub repo: Option<PathBuf>,
    pub host: Option<String>,
}

/// `machine.json`: which repo this machine uses and under which name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub repo: PathBuf,
    pub host: String,
}

pub struct Ctx {
    pub paths: Paths,
    pub ui: Ui,
    pub opts: Globals,
    /// The environment children get. Use `env()` instead of `std::env`.
    env: BTreeMap<String, String>,
}

/// See [`Ctx::lock`].
pub struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the file is not enough: a program being started right now
        // still has a copy of it, which would hold the lock a moment longer.
        let _ = self.0.unlock();
    }
}

impl Ctx {
    pub fn from_env(opts: Globals) -> Result<Self> {
        let env = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
            .collect();
        Self::new(opts, env)
    }

    pub fn new(opts: Globals, env: BTreeMap<String, String>) -> Result<Self> {
        let home = env.get("HOME").filter(|home| !home.is_empty()).context("HOME is not set")?;
        let or = |key: &str, default: &str| PathBuf::from(env.get(key).map_or(default, String::as_str));
        let paths = Paths {
            home: PathBuf::from(home),
            root: or("LM_ROOT", "/"),
            omarchy: or("OMARCHY_PATH", "/usr/share/omarchy"),
        };
        let ui = Ui::new(&opts, &env);
        Ok(Self { paths, ui, opts, env })
    }

    /// The same machine and environment with other options.
    pub fn with_opts(&self, change: impl FnOnce(&mut Globals)) -> Result<Self> {
        let mut opts = self.opts.clone();
        change(&mut opts);
        Self::new(opts, self.env.clone())
    }

    /// Held while something changes the config repo, the record or the tracked
    /// files, and freed when dropped. Another `lm` that wants it fails at once.
    pub fn lock(&self) -> Result<Option<Lock>> {
        if self.opts.dry_run {
            return Ok(None);
        }
        std::fs::create_dir_all(self.paths.state())?;
        let file = File::create(self.paths.state().join("lock"))?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Lock(file))),
            Err(TryLockError::WouldBlock) => {
                bail!("another lm is saving or applying; try again when it is done")
            }
            Err(TryLockError::Error(error)) => Err(error).context("cannot lock the config repo"),
        }
    }

    /// The folder this program is in.
    pub fn program_folder(&self) -> Option<PathBuf> {
        std::env::current_exe().ok()?.parent().map(Path::to_owned)
    }

    pub fn env(&self, key: &str) -> Option<&str> {
        self.env.get(key).map(String::as_str)
    }

    pub(crate) fn environment(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Reads `machine.json`, if this machine is connected.
    pub fn machine(&self) -> Result<Option<Machine>> {
        let path = self.paths.machine();
        if !path.exists() {
            return Ok(None);
        }
        let text = std::fs::read_to_string(&path)?;
        let machine = serde_json::from_str(&text)
            .with_context(|| format!("{} is damaged", self.paths.tilde(&path)))?;
        Ok(Some(machine))
    }

    pub fn write_machine(&self, machine: &Machine) -> Result<()> {
        let mut text = serde_json::to_string_pretty(machine)?;
        text.push('\n');
        fsx::write_atomic(&self.paths.machine(), text.as_bytes(), None)
    }

    /// The config repo folder: `--repo`, or the connected one.
    pub fn repo(&self) -> Result<PathBuf> {
        if let Some(repo) = &self.opts.repo {
            return Ok(repo.clone());
        }
        match self.machine()? {
            Some(machine) => Ok(machine.repo),
            None => Err(Failure::usage("no config repo is connected; run lm init")),
        }
    }

    /// The name used under `hosts`: `--host`, `machine.json`, or the hostname.
    pub fn host(&self) -> Result<String> {
        if let Some(host) = &self.opts.host {
            return Ok(host.clone());
        }
        if let Some(machine) = self.machine()? {
            return Ok(machine.host);
        }
        self.hostname()
    }

    pub fn hostname(&self) -> Result<String> {
        self.cmd("uname").arg("-n").text()
    }

    pub fn config_file(&self) -> Result<ConfigFile> {
        ConfigFile::load(&self.repo()?.join(NAME))
    }

    /// The validated config. Read it once per command and pass it on.
    pub fn config(&self) -> Result<Config> {
        self.config_file()?.config()
    }

    pub fn record(&self) -> Result<Record> {
        Record::load(&self.paths)
    }

    pub fn git(&self) -> Result<Git<'_>> {
        Ok(Git::new(self, self.repo()?))
    }

    pub fn git_at(&self, dir: &Path) -> Git<'_> {
        Git::new(self, dir.to_owned())
    }

    /// A program found through `PATH`.
    pub fn cmd(&self, program: &str) -> Cmd<'_> {
        Cmd::new(self, program)
    }

    /// The same as root. Under `--dry-run` it is only printed.
    pub fn sudo(&self, program: &str) -> Cmd<'_> {
        Cmd::new(self, "sudo").arg(program).change()
    }

    /// A line for `bash -c`, as used by config properties of type "shell".
    pub fn shell(&self, line: &str) -> Cmd<'_> {
        Cmd::new(self, "bash").arg("-c").arg(line)
    }

    pub fn which(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            return Some(PathBuf::from(program)).filter(|path| fsx::is_executable(path));
        }
        std::env::split_paths(self.env("PATH")?)
            .map(|dir| dir.join(program))
            .find(|path| fsx::is_executable(path))
    }

    pub fn have(&self, program: &str) -> bool {
        self.which(program).is_some()
    }
}
