//! `lm config check`

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use lm_core::{Config, Ctx, Exit, Result, config_file::NAME, fsx, ignore::Ignore, tracked};
use serde::Serialize;
use serde_json::json;

use super::{areas, files, syntax};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    pub file: String,
    pub line: Option<usize>,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file, self.message),
            None => write!(f, "{}: {}", self.file, self.message),
        }
    }
}

pub fn run(ctx: &Ctx) -> Result<Exit> {
    let found = match ctx.config_file()?.config() {
        Ok(config) => problems(ctx, &config)?,
        // Its message already has one `file:line: message` per line.
        Err(error) => error.to_string().lines().map(invalid).collect(),
    };
    for problem in &found {
        ctx.ui.print(problem.to_string());
    }
    if found.is_empty() {
        ctx.ui.info("No problems found.");
    }
    ctx.ui.json(&json!({ "problems": found }))?;
    Ok(if found.is_empty() { Exit::Ok } else { Exit::Problems })
}

fn invalid(text: &str) -> Problem {
    let parts = || {
        let (line, message) = text.strip_prefix(NAME)?.strip_prefix(':')?.split_once(": ")?;
        Some((line.parse().ok()?, message))
    };
    let (line, message) = parts().map_or((None, text), |(line, message)| (Some(line), message));
    Problem { file: NAME.into(), line, message: message.into() }
}

/// Broken tracked files and references to things that do not exist.
pub fn problems(ctx: &Ctx, config: &Config) -> Result<Vec<Problem>> {
    let mut found = references(ctx, config)?;
    let ignore = Ignore::new(&config.files.ignore)?;
    let mut seen = BTreeSet::new();
    let mut check = |path: &Path| {
        let small = path
            .metadata()
            .is_ok_and(|meta| meta.is_file() && meta.len() <= config.save.max_file_size.0);
        if !small || !seen.insert(path.to_owned()) {
            return;
        }
        // One that cannot be read here, such as a root-only file, is not broken.
        let Ok(bytes) = fs::read(path) else { return };
        if let Some((line, message)) = syntax::error(path, &bytes) {
            found.push(Problem { file: ctx.paths.tilde(path), line: Some(line), message });
        }
    };
    for item in tracked::list(ctx, config)? {
        for path in files(&item.here, &ignore) {
            check(&path);
        }
        // The saved copy matters on its own when it differs from the live one.
        for path in files(&item.repo, &ignore) {
            let below = path.strip_prefix(&item.repo).unwrap_or(&path);
            let live =
                if below.as_os_str().is_empty() { item.here.clone() } else { item.here.join(below) };
            if syntax_matters(&path) && fs::read(&live).ok() != fs::read(&path).ok() {
                check(&path);
            }
        }
    }
    Ok(found)
}

fn syntax_matters(path: &Path) -> bool {
    path.extension().is_some_and(|end| end == "json" || end == "jsonc" || end == "toml")
}

fn references(ctx: &Ctx, config: &Config) -> Result<Vec<Problem>> {
    let repo = ctx.repo()?;
    let mut found = vec![];
    let mut report = |message: String| found.push(Problem { file: NAME.into(), line: None, message });

    let scenes =
        config.scenes.iter().map(|(name, scene)| (format!("scenes.{name}.script"), &scene.script));
    let installers = config.installers.iter().enumerate();
    let installers = installers.map(|(index, item)| (format!("installers.{index}.run"), &item.run));
    for (key, script) in scenes.chain(installers) {
        let path = repo.join(script);
        if !path.is_file() {
            report(format!("{key}: {script} is not a file in the config repo"));
        } else if !fsx::is_executable(&path) {
            report(format!(
                "{key}: {script} is not executable; run chmod +x {}",
                ctx.paths.tilde(&path)
            ));
        }
    }

    let exists = |path: &PathBuf| path.symlink_metadata().is_ok();
    for item in tracked::list(ctx, config)? {
        if exists(&item.here) || exists(&item.repo) {
            continue;
        }
        let nowhere = format!("{} is not on this machine and not in the config repo", item.path);
        report(match areas::patch_of(config, &item) {
            Some(name) => format!("system.patches: `{name}` is incomplete: {nowhere}"),
            None => nowhere,
        });
    }
    for path in &config.secrets.track {
        if !exists(&ctx.paths.home.join(path))
            && !exists(&repo.join(format!("secrets/files/{path}.age")))
        {
            report(format!("secrets.track: {path} is not on this machine and not in the config repo"));
        }
    }
    if let Some(file) = &config.windows.apps_file {
        let path = ctx.paths.expand(file);
        match fs::read(&path) {
            Err(_) => report(format!("windows.appsFile: {file} cannot be read")),
            Ok(bytes) => {
                if let Some((line, message)) = syntax::error(&path, &bytes) {
                    report(format!("windows.appsFile: {file}:{line}: {message}"));
                }
            }
        }
    }
    Ok(found)
}
