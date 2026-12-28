//! The `lm` program.

use std::process::ExitCode;

use lm_core::{Ctx, Def, cli};

fn commands() -> Vec<Def> {
    [
        lm_init::commands(),
        lm_sync::commands(),
        lm_apply::commands(),
        lm_secret::commands(),
        lm_clean::commands(),
        lm_torrent::commands(),
        lm_scene::commands(),
    ]
    .concat()
}

fn main() -> ExitCode {
    let defs = commands();
    let matches = cli::app(&defs).get_matches();
    match Ctx::from_env(cli::globals(&matches)) {
        Ok(ctx) => ExitCode::from(cli::dispatch(&ctx, &defs, &matches)),
        Err(error) => {
            eprintln!("lm: {error:#}");
            ExitCode::FAILURE
        }
    }
}
