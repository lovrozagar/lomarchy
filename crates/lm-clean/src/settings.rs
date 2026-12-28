//! What one run works with: the config, the options and the folders they name.

use std::{path::PathBuf, time::SystemTime};

use lm_core::{
    Ctx, Failure, Result, Size,
    config::{Clean, CleanTask, Decide, TaskRun},
};

use crate::{glob, guard::Protected};

/// The options of `lm clean`, `scan` and `run`.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Empty means every task.
    pub tasks: Vec<String>,
    pub deep: bool,
    pub days: Option<u32>,
    pub free: Option<Size>,
    pub permanent: bool,
    pub no_sudo: bool,
}

pub struct Settings {
    pub clean: Clean,
    pub options: Options,
    /// Everything in `clean.projectDirs`, one and two levels deep.
    pub projects: Vec<PathBuf>,
    pub keep: Vec<PathBuf>,
    pub protected: Protected,
    pub now: SystemTime,
    /// Whether there is a config to write answers to.
    pub connected: bool,
}

/// How a task is set for this run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub days: u32,
    pub decide: Decide,
    pub deep: bool,
}

/// Whether a task takes part in this run.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turn {
    Runs(Setting),
    NotNamed,
    Off,
    NeedsDeep,
}

impl Settings {
    pub fn load(ctx: &Ctx, options: Options) -> Result<Self> {
        let connected = ctx.opts.repo.is_some() || ctx.machine()?.is_some();
        let clean = if connected { ctx.config()?.clean } else { Clean::default() };
        for name in &options.tasks {
            let known =
                name.parse::<CleanTask>().is_ok() || clean.rules.iter().any(|rule| rule.name == *name);
            if !known {
                let mut all: Vec<_> = CleanTask::ALL.iter().map(|task| task.word()).collect();
                all.extend(clean.rules.iter().map(|rule| rule.name.clone()));
                return Err(Failure::usage(format!(
                    "there is no clean task named `{name}`; the tasks are: {}",
                    all.join(", ")
                )));
            }
        }
        let mut projects = vec![];
        for dir in &clean.project_dirs {
            let dir = glob::escape(&ctx.paths.expand(dir).display().to_string());
            for depth in ["*", "*/*"] {
                projects.extend(glob::expand(&format!("{dir}/{depth}"))?);
            }
        }
        projects.retain(|path| path.is_dir());
        projects.sort();
        projects.dedup();
        let keep = clean.keep.iter().map(|path| ctx.paths.expand(path)).collect();
        let protected = Protected::new(ctx, &clean);
        Ok(Self { clean, options, projects, keep, protected, now: SystemTime::now(), connected })
    }

    pub fn task(&self, id: CleanTask) -> Turn {
        let setting = self.clean.task(id);
        self.turn(&id.word(), setting.run, setting.stale_days, setting.decide)
    }

    /// `days` is the task's own age limit. `--days` replaces every limit.
    pub fn turn(&self, name: &str, run: TaskRun, days: Option<u32>, decide: Decide) -> Turn {
        if !self.options.tasks.is_empty() && !self.options.tasks.iter().any(|task| task == name) {
            return Turn::NotNamed;
        }
        match run {
            TaskRun::Off => Turn::Off,
            TaskRun::Deep if !self.options.deep => Turn::NeedsDeep,
            _ => Turn::Runs(Setting {
                days: self.options.days.or(days).unwrap_or(self.clean.stale_days),
                decide,
                deep: run == TaskRun::Deep,
            }),
        }
    }

    /// Age limit of what no task covers.
    pub fn stale_days(&self) -> u32 {
        self.options.days.unwrap_or(self.clean.stale_days)
    }
}
