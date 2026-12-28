//! Disk cleaning that knows what is safe and asks about the rest.

mod answers;
mod checkout;
mod cli;
mod decide;
mod delete;
mod draw;
mod explore;
mod find;
mod glob;
mod guard;
mod health;
mod in_use;
mod item;
mod plan;
mod report;
mod review;
mod run;
mod scan;
mod settings;
mod sizes;
#[cfg(test)]
mod testing;
mod trash;
mod tui;
mod walk;

use lm_core::{Def, Section};

pub fn commands() -> Vec<Def> {
    vec![Def { section: Section::Tools, build: cli::build, run: cli::run }]
}
