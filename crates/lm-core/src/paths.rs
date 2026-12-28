//! Every location `lm` uses. Nothing else reads `HOME` or writes a fixed path.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    /// `/`, except in tests (`LM_ROOT`), where system files live in a scratch folder.
    pub root: PathBuf,
    /// Omarchy's own files, `/usr/share/omarchy`.
    pub omarchy: PathBuf,
}

impl Paths {
    /// `~/.config/lomarchy/machine.json`
    pub fn machine(&self) -> PathBuf {
        self.home.join(".config/lomarchy/machine.json")
    }

    /// `~/.local/state/lomarchy`
    pub fn state(&self) -> PathBuf {
        self.home.join(".local/state/lomarchy")
    }

    /// `~/.local/share/lomarchy/config`, where a repo is cloned by default.
    pub fn default_repo(&self) -> PathBuf {
        self.home.join(".local/share/lomarchy/config")
    }

    /// `~/.local/bin/lm`, where the installer puts this program.
    pub fn program(&self) -> PathBuf {
        self.home.join(".local/bin/lm")
    }

    /// `~/.config/systemd/user`
    pub fn user_units(&self) -> PathBuf {
        self.home.join(".config/systemd/user")
    }

    /// Turns `~/x` into a full path. A relative path is relative to `~`.
    pub fn expand(&self, path: &str) -> PathBuf {
        match path.strip_prefix('~') {
            Some("") => self.home.clone(),
            Some(rest) if rest.starts_with('/') => self.home.join(&rest[1..]),
            _ => self.home.join(path),
        }
    }

    /// Shows a path with `~`.
    pub fn tilde(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// Where the absolute path of a system file really is.
    pub fn system(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }
}
