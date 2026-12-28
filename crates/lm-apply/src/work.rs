//! What every step of an apply shares.

use std::{collections::BTreeSet, path::PathBuf};

use lm_core::{Config, Ctx, Record, Result, exec::Cmd};

use crate::Report;

pub struct Work<'a> {
    pub ctx: &'a Ctx,
    pub config: Config,
    pub repo: PathBuf,
    pub record: Record,
    pub report: Report,
    /// System paths whose reload or patch failed. They are not settled, so the
    /// next apply tries again.
    pub held: BTreeSet<String>,
}

impl Work<'_> {
    pub fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.ctx.ui.warn(&message);
        self.report.failed.push(message);
    }

    /// Runs one step. Its error is noted and the next step still runs.
    pub fn step(&mut self, what: &str, step: impl FnOnce(&mut Self) -> Result<()>) {
        if let Err(error) = step(self) {
            self.fail(format!("{what}: {error:#}"));
        }
    }

    /// Counts a change that worked, or notes why it did not.
    pub fn done(&mut self, what: &str, result: Result<()>) -> bool {
        let worked = result.is_ok();
        match result {
            Ok(()) => self.report.changed += 1,
            Err(error) => self.fail(format!("{what}: {error:#}")),
        }
        worked
    }

    /// Runs `all` for every name at once. One bad name fails the whole command,
    /// so then each name left is tried alone and costs only itself.
    pub fn together<'c>(
        &mut self,
        failure: &str,
        names: &[String],
        all: impl Fn(&[String]) -> Cmd<'c>,
        settled: impl Fn(&str) -> bool,
    ) {
        if names.is_empty() {
            return;
        }
        self.ctx.ui.info(names.join(" "));
        match all(names).status() {
            Ok(0) => {
                self.report.changed += names.len();
                return;
            }
            Ok(_) if names.len() > 1 => {}
            Ok(code) => return self.fail(format!("{failure}: {} (exit code {code})", names[0])),
            Err(error) => return self.fail(format!("{failure}: {}: {error:#}", names.join(" "))),
        }
        self.ctx.ui.warn("trying one at a time to get past the failure");
        for name in names {
            if settled(name) {
                self.report.changed += 1;
                continue;
            }
            self.ctx.ui.info(name);
            match all(std::slice::from_ref(name)).capture() {
                Ok(output) if output.ok() => self.report.changed += 1,
                Ok(output) => {
                    let reason = output.stderr.lines().rfind(|line| !line.trim().is_empty());
                    let reason = reason.map_or(format!("exit code {}", output.code), str::to_owned);
                    self.fail(format!("{failure}: {name} ({})", reason.trim()));
                }
                Err(error) => self.fail(format!("{failure}: {name}: {error:#}")),
            }
        }
    }
}
