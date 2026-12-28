//! `lm completions`

use std::collections::BTreeSet;

use clap::{Arg, ArgAction, ArgMatches, Command, builder::PossibleValuesParser, value_parser};
use clap_complete::{Generator, Shell, generate};
use lm_core::{Ctx, Def, Exit, Result, Section, cli};

use crate::{
    entry::{self, Entry, Source},
    program, user,
};

pub fn def() -> Def {
    Def {
        section: Section::Setup,
        build: || {
            Command::new("completions")
                .about("Print shell completions")
                .arg(
                    Arg::new("shell")
                        .required(true)
                        .value_parser(["bash", "fish", "zsh"])
                        .help("Your shell"),
                )
                .after_help(
                    "Example:\n  lm completions bash > ~/.local/share/bash-completion/completions/lm\n\n\
                     Your own commands are included. Run it again after adding one.",
                )
        },
        run,
    }
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let shell = match matches.get_one::<String>("shell").map(String::as_str) {
        Some("fish") => Shell::Fish,
        Some("zsh") => Shell::Zsh,
        _ => Shell::Bash,
    };
    let defs = crate::builtins();
    let found = user::find(ctx, &program::reserved(&defs));
    let users: Vec<_> = entry::groups(ctx, &defs, &found.commands)
        .into_iter()
        .flat_map(|group| group.entries)
        .filter(|entry| entry.source == Source::User)
        .collect();
    let script = completions(shell, &defs, &users);
    ctx.ui.print(script.trim_end());
    ctx.ui.json(&script)?;
    Ok(Exit::Ok)
}

fn completions(shell: impl Generator, defs: &[Def], users: &[Entry]) -> String {
    let users: Vec<_> = users.iter().collect();
    let mut app = cli::app(defs)
        .disable_help_subcommand(true)
        .subcommands(children(&users, 0))
        .subcommand(Command::new("help").about("Print help for a group or command"));
    let mut script = vec![];
    generate(shell, &mut app, "lm", &mut script);
    String::from_utf8_lossy(&script).into_owned()
}

/// The user's commands as clap commands, by their word at `depth`.
fn children(entries: &[&Entry], depth: usize) -> Vec<Command> {
    let names: BTreeSet<_> = entries.iter().filter_map(|entry| entry.words().nth(depth)).collect();
    let command = |name: &str| {
        let inside: Vec<_> =
            entries.iter().copied().filter(|entry| entry.words().nth(depth) == Some(name)).collect();
        let own = inside.iter().find(|entry| entry.words().count() == depth + 1);
        let command = Command::new(name.to_owned()).subcommands(children(&inside, depth + 1));
        match own {
            Some(entry) => command.about(entry.summary.clone()).args(arguments(entry)),
            None => command,
        }
    };
    names.into_iter().map(command).collect()
}

/// The arguments text can say anything, so whatever clap would refuse is left out.
fn arguments(entry: &Entry) -> Vec<Arg> {
    let globals = cli::app(&[]);
    let mut taken: BTreeSet<String> = ["--help".into(), "-h".into()].into();
    for arg in globals.get_arguments() {
        taken.extend(arg.get_long().map(|long| format!("--{long}")));
        taken.extend(arg.get_short().map(|short| format!("-{short}")));
    }
    let mut args = vec![];
    for option in entry.options.iter().filter(|option| taken.insert(option.name.clone())) {
        let arg = Arg::new(option.name.clone());
        let arg = match (option.name.strip_prefix("--"), option.name.strip_prefix('-')) {
            (Some(long), _) if !long.is_empty() => arg.long(long.to_owned()),
            (None, Some(short)) if short.chars().count() == 1 => arg.short(short.chars().next()),
            _ => continue,
        };
        args.push(match option.value {
            Some(_) => arg.action(ArgAction::Set).value_parser(parser(&option.values)),
            None => arg.action(ArgAction::SetTrue),
        });
    }
    for (index, param) in entry.args.iter().enumerate() {
        let last = index + 1 == entry.args.len();
        let action = if last && param.multiple { ArgAction::Append } else { ArgAction::Set };
        let arg = Arg::new(format!("{index} {}", param.name)).value_name(param.name.clone());
        args.push(arg.action(action).value_parser(parser(&param.values)));
    }
    args
}

fn parser(values: &[String]) -> clap::builder::ValueParser {
    match values {
        [] => value_parser!(String),
        _ => PossibleValuesParser::new(values.to_vec()).into(),
    }
}

#[cfg(test)]
mod tests {
    use lm_core::testkit::Sandbox;

    use super::*;

    fn script(sandbox: &Sandbox, shell: Shell) -> String {
        let found = user::find(&sandbox.ctx(), &[]);
        let groups = entry::groups(&sandbox.ctx(), &[], &found.commands);
        let users: Vec<_> = groups.into_iter().flat_map(|group| group.entries).collect();
        completions(shell, &[def()], &users)
    }

    #[test]
    fn odd_arguments_give_valid_completions() {
        let sandbox = Sandbox::new();
        sandbox.write(
            "home/.local/bin/odd",
            "# lm: odd | | [--json] [-n] [--x] [--x <a>] [-ab] [--] [-] [a...] <b> <b> [é] [-- <c>...] | It's \"odd\" [$(touch /x)] `y`: \\\n\
             # lm: odd two three | | <on|off> | Deep\n",
        );
        for shell in [Shell::Bash, Shell::Fish, Shell::Zsh] {
            let text = script(&sandbox, shell);
            assert!(text.contains("three"), "{shell}: {text}");
        }
        let bash = sandbox.write("completions", &script(&sandbox, Shell::Bash));
        assert!(sandbox.ctx().cmd("bash").arg("-n").arg(bash).ok());
    }

    #[test]
    fn bash_completes_a_user_command() {
        let sandbox = Sandbox::new();
        sandbox.write("home/.local/bin/x", "# lm: lights set | | <on|off> | Set the lights\n");
        let file = sandbox.write("completions", &script(&sandbox, Shell::Bash));
        let complete = |words: &[&str]| {
            let line = format!(
                "source {}; COMP_WORDS=({}); COMP_CWORD={}; _lm lm \"${{COMP_WORDS[-1]}}\" \"\"; echo \"${{COMPREPLY[@]}}\"",
                file.display(),
                words.join(" "),
                words.len() - 1
            );
            sandbox.ctx().shell(&line).text().unwrap()
        };
        assert_eq!(complete(&["lm", "li"]), "lights");
        assert_eq!(complete(&["lm", "lights", "s"]), "set");
        assert!(complete(&["lm", "lights", "set", "o"]).contains("on off"));
    }
}
