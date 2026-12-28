//! How a crate adds commands: it returns `Def`s, and `crates/lm` puts them into
//! one program with shared options, help and exit codes.

use anyhow::Result;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};

use crate::{
    ctx::{Ctx, Globals},
    failure::{PROBLEMS, USAGE, code},
};

/// Where a command is listed in `lm --help`, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Setup,
    Sync,
    Config,
    Tools,
}

/// How a command that did its job ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    Ok,
    /// A checking command found differences or problems: exit code 3.
    Problems,
    /// The exit code of a program run for the user.
    Code(u8),
}

/// One top-level command, such as `save`, or a group, such as `config`.
#[derive(Clone)]
pub struct Def {
    pub section: Section,
    /// The clap definition with its subcommands, a one-line `about` everywhere,
    /// and examples in `after_help`.
    pub build: fn() -> Command,
    pub run: fn(&Ctx, &ArgMatches) -> Result<Exit>,
}

impl Def {
    pub fn name(&self) -> String {
        (self.build)().get_name().to_owned()
    }
}

/// The program with every command and the global options.
pub fn app(defs: &[Def]) -> Command {
    let flag = |name: &'static str, help: &'static str| {
        Arg::new(name).long(name).global(true).action(ArgAction::SetTrue).help(help)
    };
    Command::new("lm")
        .about("Your Omarchy setup in one tool")
        .version(env!("CARGO_PKG_VERSION"))
        .subcommand_required(true)
        .arg_required_else_help(true)
        .arg(flag("json", "Print JSON, for scripts"))
        .arg(flag("yes", "Do not ask before changes").short('y'))
        .arg(flag("dry-run", "Show what would change and change nothing").short('n'))
        .arg(flag("quiet", "Print only results and warnings").short('q'))
        .arg(flag("no-color", "Print without colors"))
        .arg(
            Arg::new("repo")
                .long("repo")
                .global(true)
                .value_name("path")
                .value_parser(value_parser!(std::path::PathBuf))
                .help("Use this config repo instead of the connected one"),
        )
        .arg(
            Arg::new("host")
                .long("host")
                .global(true)
                .value_name("name")
                .help("Act as this host instead of this machine"),
        )
        .subcommands(defs.iter().map(|def| (def.build)()))
}

pub fn globals(matches: &ArgMatches) -> Globals {
    Globals {
        json: matches.get_flag("json"),
        yes: matches.get_flag("yes"),
        dry_run: matches.get_flag("dry-run"),
        quiet: matches.get_flag("quiet"),
        no_color: matches.get_flag("no-color"),
        repo: matches.get_one("repo").cloned(),
        host: matches.get_one("host").cloned(),
    }
}

/// Runs the matched command and turns its result into an exit code.
pub fn dispatch(ctx: &Ctx, defs: &[Def], matches: &ArgMatches) -> u8 {
    let Some((name, inner)) = matches.subcommand() else { return USAGE };
    let Some(def) = defs.iter().find(|def| def.name() == name) else { return USAGE };
    match (def.run)(ctx, inner) {
        Ok(Exit::Ok) => 0,
        Ok(Exit::Problems) => PROBLEMS,
        Ok(Exit::Code(code)) => code,
        Err(error) => {
            ctx.ui.error(format!("{error:#}"));
            code(&error)
        }
    }
}
