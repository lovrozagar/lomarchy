//! What there is to delete, task by task. Finders only look: how old an item is,
//! whether it is in use and what it frees is checked later, the same way for all.

mod browsers;
mod caches;
mod docker;
mod flatpak;
mod large;
mod mise;
mod projects;
mod rules;
mod system;
#[cfg(test)]
mod tests;
mod trash;

pub use large::by_hand;

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Result, config::CleanTask};

use crate::{
    glob,
    item::Found,
    settings::{Setting, Settings, Turn},
};

/// What a finder works with.
#[derive(Clone, Copy)]
pub struct Finder<'a> {
    pub ctx: &'a Ctx,
    pub settings: &'a Settings,
    pub setting: Setting,
}

impl Finder<'_> {
    fn home(&self, path: &str) -> PathBuf {
        self.ctx.paths.home.join(path)
    }

    /// One item per path in `dir`.
    fn each(&self, dir: &Path, make: impl Fn() -> Found) -> Vec<Found> {
        glob::children(dir).into_iter().map(|path| make().path(path)).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Source {
    Task(CleanTask),
    Rule(usize),
    /// What no task covers.
    Rest,
}

/// Left out by `--no-sudo`, before they even look.
const NEED_ROOT: &[CleanTask] = &[CleanTask::Pacman, CleanTask::Snapshots, CleanTask::Journal];

/// Name of what no task covers.
pub const REST: &str = "large items";

/// The tasks of a run, in order.
pub struct Plan {
    steps: Vec<(Source, String, Setting)>,
}

#[derive(Default)]
pub struct Catch {
    pub found: Vec<Found>,
    /// Checks that could not be made, for the user to know.
    pub notes: Vec<String>,
}

pub fn plan(settings: &Settings) -> (Plan, Vec<String>) {
    let (mut steps, mut notes) = (vec![], vec![]);
    let named = !settings.options.tasks.is_empty();
    let mut add = |source: Source, name: String, turn: Turn| match turn {
        Turn::Runs(setting) => steps.push((source, name, setting)),
        Turn::Off if named => notes.push(format!("{name} is off in your config")),
        Turn::NeedsDeep if named => notes.push(format!("{name} only runs with --deep")),
        _ => {}
    };
    for task in CleanTask::ALL {
        if settings.options.no_sudo && NEED_ROOT.contains(task) {
            continue;
        }
        add(Source::Task(*task), task.word(), settings.task(*task));
    }
    for (index, rule) in settings.clean.rules.iter().enumerate() {
        let turn = settings.turn(&rule.name, rule.run, rule.stale_days, rule.decide);
        add(Source::Rule(index), rule.name.clone(), turn);
    }
    if !named {
        let setting =
            Setting { days: settings.stale_days(), decide: lm_core::config::Decide::Auto, deep: false };
        steps.push((Source::Rest, REST.into(), setting));
    }
    (Plan { steps }, notes)
}

impl Plan {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.steps.iter().map(|(_, name, _)| name.as_str())
    }

    /// Runs every finder. `tell` gets the name of each task and may stop it.
    pub fn run(
        &self,
        ctx: &Ctx,
        settings: &Settings,
        mut tell: impl FnMut(&str) -> bool,
    ) -> Result<Catch> {
        let mut catch = Catch::default();
        for (source, name, setting) in &self.steps {
            if !tell(name) {
                break;
            }
            let finder = Finder { ctx, settings, setting: *setting };
            match find(finder, source, &catch.found) {
                Ok(found) => catch.found.extend(found),
                // Wrong patterns are for the user to fix; the rest is one task less.
                Err(error) if lm_core::failure::code(&error) == lm_core::failure::USAGE => {
                    return Err(error);
                }
                Err(error) => catch.notes.push(format!("{name} was not checked: {error:#}")),
            }
        }
        let mut seen = HashSet::new();
        catch.found.retain(|found| {
            let root = found.needs_root() && settings.options.no_sudo;
            let empty = found.paths.is_empty() && found.label.is_none();
            !root && !empty && seen.insert((found.paths.clone(), found.label.clone()))
        });
        Ok(catch)
    }
}

/// Finds one item again, to see what its tool says about it now.
pub fn again(ctx: &Ctx, settings: &Settings, old: &Found) -> Result<Option<Found>> {
    let (plan, _) = plan(settings);
    let Some((source, _, setting)) = plan.steps.iter().find(|(_, name, _)| *name == old.task) else {
        return Ok(None);
    };
    let found = find(Finder { ctx, settings, setting: *setting }, source, &[])?;
    Ok(found.into_iter().find(|new| new.label == old.label && new.paths == old.paths))
}

fn find(finder: Finder<'_>, source: &Source, before: &[Found]) -> Result<Vec<Found>> {
    use CleanTask::*;
    let task = match source {
        Source::Task(task) => *task,
        Source::Rule(index) => return rules::find(finder, &finder.settings.clean.rules[*index]),
        Source::Rest => return large::find(finder, before),
    };
    match task {
        Scratch => projects::scratch(finder),
        Npm => caches::npm(finder),
        Pnpm => caches::pnpm(finder),
        Bun => caches::bun(finder),
        Uv => caches::uv(finder),
        Pip => caches::pip(finder),
        GoCache => caches::go_cache(finder),
        GoModules => caches::go_modules(finder),
        CargoSources => caches::cargo_sources(finder),
        CargoCrates => caches::cargo_crates(finder),
        NodeCompileCache => caches::node_compile_cache(finder),
        Thumbnails => caches::thumbnails(finder),
        NextOutput => projects::next_output(finder),
        BrowserOffline => browsers::offline(finder),
        BrowserHttp => browsers::http(finder),
        Yay => caches::yay(finder),
        AgentSessions => trash::agent_sessions(finder),
        MiseVersions => mise::versions(finder),
        MiseStaleDownloads => mise::stale_downloads(finder),
        MiseAllDownloads => mise::all_downloads(finder),
        Trash => trash::trash(finder),
        Pacman => system::pacman(finder),
        Snapshots => system::snapshots(finder),
        Journal => system::journal(finder),
        Docker => docker::find(finder),
        Flatpak => flatpak::find(finder),
    }
}

/// Reads sizes as programs print them, such as `1.2GB`, `91.6M` or `12 bytes`.
fn printed_size(text: &str, thousand: f64) -> Option<u64> {
    let text = text.trim();
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..end].parse().ok()?;
    let unit = text[end..].trim().to_ascii_lowercase();
    let power = match unit.chars().next() {
        None | Some('b') => 0,
        Some('k') => 1,
        Some('m') => 2,
        Some('g') => 3,
        Some('t') => 4,
        _ => return None,
    };
    Some((number * thousand.powi(power)) as u64)
}

#[cfg(test)]
mod size_tests {
    use super::printed_size;

    #[test]
    fn reads_printed_sizes() {
        for (text, thousand, bytes) in [
            ("643MB", 1000.0, 643_000_000),
            ("4.096kB", 1000.0, 4096),
            ("0B", 1000.0, 0),
            ("1.5\u{a0}GB", 1000.0, 1_500_000_000),
            ("12 bytes", 1000.0, 12),
            ("2.0G", 1024.0, 2 << 30),
        ] {
            assert_eq!(printed_size(text, thousand), Some(bytes), "{text}");
        }
        assert_eq!(printed_size("many", 1000.0), None);
    }
}
