//! Finds what the command line asks for: a help page, a built-in command or a
//! script of the user.

use std::ffi::OsString;

use clap::{
    Arg, ArgAction, ArgMatches, ColorChoice, Command,
    error::{ContextKind, ContextValue, ErrorKind},
    value_parser,
};
use lm_core::{Ctx, Def, Result, cli, failure::USAGE};

use crate::{
    entry::{self, Group},
    help, user,
};

/// Names a user command cannot have.
pub fn reserved(defs: &[Def]) -> Vec<String> {
    defs.iter().map(Def::name).chain(["help".into()]).collect()
}

/// Runs the command line and returns the exit code. `args` starts with `lm`.
pub fn run(defs: &[Def], args: Vec<OsString>) -> Result<u8> {
    let front = match front().try_get_matches_from(&args) {
        Ok(front) => front,
        Err(error) => return finish(&error),
    };
    let mut ctx = Ctx::from_env(cli::globals(&front))?;
    let Some((name, inner)) = front.subcommand() else {
        return overview(&ctx, defs);
    };
    let rest: Vec<OsString> = inner.get_many("").into_iter().flatten().cloned().collect();
    let words: Vec<OsString> = std::iter::once(name.into()).chain(rest.iter().cloned()).collect();
    if name == "help" || front.get_flag("help") {
        let words = if name == "help" { rest } else { words };
        let words: Vec<_> = strings(&words).into_iter().filter(|word| !word.starts_with('-')).collect();
        return match words.is_empty() {
            true => overview(&ctx, defs),
            false => ended(&ctx, page(&ctx, defs, &words)),
        };
    }
    match defs.iter().find(|def| def.name() == name) {
        Some(def) => builtin(&ctx, def, &args),
        None => {
            let result = script(&mut ctx, defs, &words);
            ended(&ctx, result)
        }
    }
}

/// Reads only the options before the command. Everything from the command on is
/// left as it is.
fn front() -> Command {
    cli::app(&[])
        .subcommand_required(false)
        .arg_required_else_help(false)
        .disable_help_subcommand(true)
        .disable_help_flag(true)
        .arg(Arg::new("help").long("help").short('h').action(ArgAction::SetTrue))
        .allow_external_subcommands(true)
        .external_subcommand_value_parser(value_parser!(OsString))
}

fn strings(words: &[OsString]) -> Vec<String> {
    words.iter().map(|word| word.to_string_lossy().into_owned()).collect()
}

/// Prints an error the way commands do and gives its exit code.
fn ended(ctx: &Ctx, result: Result<u8>) -> Result<u8> {
    result.or_else(|error| {
        ctx.ui.error(format!("{error:#}"));
        Ok(lm_core::failure::code(&error))
    })
}

fn overview(ctx: &Ctx, defs: &[Def]) -> Result<u8> {
    let found = user::find(ctx, &reserved(defs));
    help::show(ctx, &help::overview(&entry::groups(ctx, defs, &found.commands)))?;
    Ok(0)
}

fn page(ctx: &Ctx, defs: &[Def], words: &[String]) -> Result<u8> {
    let found = user::find(ctx, &reserved(defs));
    let groups = entry::groups(ctx, defs, &found.commands);
    let depth = entry::resolve(&groups, words)?;
    help::show(ctx, &help::page(&groups, &words[..depth]))?;
    Ok(0)
}

fn builtin(ctx: &Ctx, def: &Def, args: &[OsString]) -> Result<u8> {
    match parse(ctx, def, args) {
        Ok(matches) => {
            // Its own context, because global options may also follow the command.
            let ctx = Ctx::from_env(cli::globals(&matches))?;
            Ok(cli::dispatch(&ctx, std::slice::from_ref(def), &matches))
        }
        Err(error) => match error.kind() {
            ErrorKind::DisplayHelp => {
                help::show(ctx, error.to_string().trim_end())?;
                Ok(0)
            }
            ErrorKind::InvalidSubcommand => ended(ctx, Err(wrong_command(ctx, def, &error))),
            _ => finish(&error),
        },
    }
}

/// Parses with this program's own pages in place of clap's.
fn parse(ctx: &Ctx, def: &Def, args: &[OsString]) -> Result<ArgMatches, clap::Error> {
    fn paged(command: Command, groups: &[Group], mut path: Vec<String>) -> Command {
        path.push(command.get_name().to_owned());
        let names: Vec<_> = command.get_subcommands().map(|child| child.get_name().to_owned()).collect();
        let command = command.disable_help_subcommand(true).override_help(help::page(groups, &path));
        names.into_iter().fold(command, |command, name| {
            command.mut_subcommand(name, |child| paged(child, groups, path.clone()))
        })
    }
    let groups = entry::groups(ctx, std::slice::from_ref(def), &[]);
    let color = if ctx.opts.no_color { ColorChoice::Never } else { ColorChoice::Auto };
    cli::app(std::slice::from_ref(def))
        .color(color)
        .disable_help_subcommand(true)
        .propagate_version(true)
        .mut_subcommand(def.name(), |command| paged(command, &groups, vec![]))
        .try_get_matches_from(args)
}

fn wrong_command(ctx: &Ctx, def: &Def, error: &clap::Error) -> anyhow::Error {
    let word = match error.get(ContextKind::InvalidSubcommand) {
        Some(ContextValue::String(word)) => word.as_str(),
        _ => "",
    };
    let groups = entry::groups(ctx, std::slice::from_ref(def), &[]);
    let names = groups.iter().flat_map(Group::children).collect::<Vec<_>>();
    entry::unknown(&def.name(), word, &names)
}

/// Runs the user command that `words` start with.
fn script(ctx: &mut Ctx, defs: &[Def], words: &[OsString]) -> Result<u8> {
    let found = user::find(ctx, &reserved(defs));
    let groups = entry::groups(ctx, defs, &found.commands);
    let text = strings(words);
    let depth = match entry::resolve(&groups, &text) {
        Ok(depth) => depth,
        Err(error) => return Err(found.config_error.unwrap_or(error)),
    };
    let rest = &text[depth..];
    let before_dashes = rest.iter().take_while(|word| *word != "--");
    if rest == ["-h"] || before_dashes.into_iter().any(|word| word == "--help") {
        help::show(ctx, &help::page(&groups, &text[..depth]))?;
        return Ok(0);
    }
    // The config names the folders with the scripts, so guessing could run the wrong one.
    if let Some(error) = found.config_error {
        return Err(error);
    }
    let Some(command) = found.commands.iter().find(|command| command.words == text[..depth]) else {
        eprintln!("{}", help::page(&groups, &text[..depth]));
        return Ok(USAGE);
    };
    // `--json` promises JSON from `lm`; what a script prints is its own.
    ctx.opts.json = false;
    user::run(ctx, command, &words[depth..])
}

/// Prints what clap has to say: a wrong option, a missing argument, the version.
fn finish(error: &clap::Error) -> Result<u8> {
    if error.kind() == ErrorKind::DisplayVersion {
        println!("lm {}", env!("CARGO_PKG_VERSION"));
        return Ok(0);
    }
    let _ = error.print();
    Ok(u8::try_from(error.exit_code()).unwrap_or(USAGE))
}
