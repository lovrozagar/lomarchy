//! The lists in `state/`, written by `lm` only.

use std::{collections::BTreeSet, path::Path};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{config::Capture, fsx};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum List {
    Packages,
    Aur,
    Services,
    Units,
    Groups,
    Flatpaks,
    VscodeExtensions,
    /// One line: the theme name.
    Theme,
    /// One line: the wallpaper, with `~` for the home folder.
    Background,
}

impl List {
    pub const ALL: [Self; 9] = [
        Self::Packages,
        Self::Aur,
        Self::Services,
        Self::Units,
        Self::Groups,
        Self::Flatpaks,
        Self::VscodeExtensions,
        Self::Theme,
        Self::Background,
    ];

    /// File name inside `state/`.
    pub fn file(self) -> &'static str {
        match self {
            Self::Packages => "packages.txt",
            Self::Aur => "aur.txt",
            Self::Services => "services.txt",
            Self::Units => "units.txt",
            Self::Groups => "groups.txt",
            Self::Flatpaks => "flatpaks.txt",
            Self::VscodeExtensions => "vscode-extensions.txt",
            Self::Theme => "theme.txt",
            Self::Background => "background.txt",
        }
    }

    /// Theme and background hold one value: the side that changed wins, and
    /// they are never merged.
    pub fn is_single(self) -> bool {
        matches!(self, Self::Theme | Self::Background)
    }

    pub fn enabled(self, capture: &Capture) -> bool {
        match self {
            Self::Packages => capture.packages,
            Self::Aur => capture.aur,
            Self::Services => capture.services,
            Self::Units => capture.units,
            Self::Groups => capture.groups,
            Self::Flatpaks => capture.flatpaks,
            Self::VscodeExtensions => capture.vscode_extensions,
            Self::Theme => capture.theme,
            Self::Background => capture.background,
        }
    }

    /// Items in the repo. A missing file is an empty list.
    pub fn read(self, repo: &Path) -> Result<BTreeSet<String>> {
        let path = repo.join("state").join(self.file());
        if !path.exists() {
            return Ok(BTreeSet::new());
        }
        let text = std::fs::read_to_string(path)?;
        let items =
            text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
        Ok(items.map(str::to_owned).collect())
    }

    pub fn write(self, repo: &Path, items: &BTreeSet<String>) -> Result<()> {
        let text: String = items.iter().map(|item| format!("{item}\n")).collect();
        fsx::write_atomic(&repo.join("state").join(self.file()), text.as_bytes(), None)
    }
}
