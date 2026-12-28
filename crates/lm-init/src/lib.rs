//! First run, the config repo connection, sign-in and updates.

mod access;
mod create;
mod github;
mod init;
mod link;
mod login;
mod looks;
mod pick;
mod progress;
mod remote;
mod repo;
mod scan;
mod support;
#[cfg(test)]
mod tests;
mod text;
mod update;

use lm_core::{Def, Section};

pub fn commands() -> Vec<Def> {
    vec![
        Def { section: Section::Setup, build: init::command, run: init::run },
        Def { section: Section::Setup, build: update::command, run: update::run },
        Def { section: Section::Setup, build: repo::command, run: repo::run },
    ]
}
