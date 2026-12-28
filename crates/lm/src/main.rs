//! The `lm` program.

mod completions;
mod config;
mod doctor;
mod entry;
mod help;
mod list;
mod program;
mod user;

use std::process::ExitCode;

use lm_core::Def;

/// Every built-in command.
fn builtins() -> Vec<Def> {
    [
        lm_init::commands(),
        vec![doctor::def(), list::def(), completions::def()],
        lm_sync::commands(),
        vec![config::def()],
        lm_apply::commands(),
        lm_secret::commands(),
        lm_clean::commands(),
        lm_torrent::commands(),
        lm_scene::commands(),
    ]
    .concat()
}

fn main() -> ExitCode {
    // Also called `lomarchy`; messages always say `lm`.
    let args = std::iter::once("lm".into()).chain(std::env::args_os().skip(1)).collect();
    match program::run(&builtins(), args) {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("lm: {error:#}");
            ExitCode::from(lm_core::failure::code(&error))
        }
    }
}
