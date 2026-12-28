//! `lm commands`

use clap::{ArgMatches, Command};
use lm_core::{Ctx, Def, Exit, Result, Section};

use crate::{entry, help, program, user};

pub fn def() -> Def {
    Def {
        section: Section::Setup,
        build: || {
            Command::new("commands").about("List every command, built-in and yours").after_help(
                "Examples:\n  lm commands\n  lm commands --json   for scripts: arguments, options and source",
            )
        },
        run,
    }
}

fn run(ctx: &Ctx, _: &ArgMatches) -> Result<Exit> {
    let defs = crate::builtins();
    let found = user::find(ctx, &program::reserved(&defs));
    let groups = entry::groups(ctx, &defs, &found.commands);
    let entries: Vec<_> = groups.iter().flat_map(|group| &group.entries).collect();
    let rows: Vec<_> = entries.iter().map(|entry| (entry.line(), entry.summary.clone())).collect();
    ctx.ui.print(help::columns(&rows, 44));
    ctx.ui.json(&entries)?;
    Ok(Exit::Ok)
}
