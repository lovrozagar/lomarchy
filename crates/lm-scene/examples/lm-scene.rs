//! Only this crate's commands, so its tests can check what they print.

use std::process::ExitCode;

use lm_core::{Ctx, cli};

fn main() -> ExitCode {
    let defs = lm_scene::commands();
    let matches = cli::app(&defs).get_matches();
    let ctx = Ctx::from_env(cli::globals(&matches)).expect("HOME is set");
    ExitCode::from(cli::dispatch(&ctx, &defs, &matches))
}
