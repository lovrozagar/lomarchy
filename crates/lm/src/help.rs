//! The help pages. All of them are made from `Group` and `Entry`, so built-in
//! and user commands look the same.

use lm_core::{Ctx, Def, Section, cli};

use crate::entry::{Entry, Group, Opt, Param, Source};

const EXIT_CODES: &str = "Exit codes:
  0  success
  1  failure
  2  wrong usage or invalid config
  3  differences or problems found
  4  confirmation needed but there is no terminal";

/// Two columns. A first cell wider than `most` does not push the others.
pub fn columns(rows: &[(String, String)], most: usize) -> String {
    let width = |text: &str| text.chars().count();
    let widest =
        rows.iter().map(|(left, _)| width(left)).filter(|width| *width <= most).max().unwrap_or(0);
    let lines =
        rows.iter().map(|(left, right)| format!("{left:<widest$}  {right}").trim_end().to_owned());
    lines.collect::<Vec<_>>().join("\n")
}

/// Prints a page. For `--json` it is one string.
pub fn show(ctx: &Ctx, page: &str) -> lm_core::Result<()> {
    ctx.ui.print(page);
    ctx.ui.json(&serde_json::json!({ "help": page }))
}

/// `lm --help`: every group on one line.
pub fn overview(groups: &[Group]) -> String {
    let widest = groups.iter().map(|group| group.name.len()).max().unwrap_or(0);
    let sections = [
        (Some(Section::Setup), "Setup"),
        (Some(Section::Sync), "Sync"),
        (Some(Section::Config), "Config"),
        (Some(Section::Tools), "Tools"),
        (None, "Your commands"),
    ];
    let mut blocks =
        vec!["Your Omarchy setup in one tool".to_owned(), "Usage: lm [options] <command>".to_owned()];
    for (section, title) in sections {
        let lines = groups.iter().filter(|group| group.section == section).map(|group| {
            let summary = [group.summary.clone(), group.children().join(", ")];
            let summary = summary.into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>();
            format!("  {:<widest$}  {}", group.name, summary.join(": "))
        });
        let lines: Vec<_> = lines.collect();
        if !lines.is_empty() {
            blocks.push(format!("{title}:\n{}", lines.join("\n")));
        }
    }
    blocks.push(format!("Options, before or after a built-in command:\n{}", options(&globals())));
    blocks.push(
        "Run `lm <group> --help` for the commands in a group, or `lm commands` for every command."
            .into(),
    );
    blocks.join("\n\n")
}

fn globals() -> Vec<Opt> {
    let app = cli::app(&[] as &[Def]);
    let mut options: Vec<_> = app.get_arguments().map(crate::entry::option).collect();
    let more = [("--help", "-h", "Print help"), ("--version", "-V", "Print the version")];
    options.extend(more.map(|(name, short, help)| Opt {
        name: name.into(),
        short: Some(short.into()),
        value: None,
        required: false,
        values: vec![],
        default: None,
        help: help.into(),
    }));
    options
}

/// The page for `words`, which name a group or a command in `groups`.
pub fn page(groups: &[Group], words: &[String]) -> String {
    let name = words.join(" ");
    let Some(group) = groups.iter().find(|group| words.first() == Some(&group.name)) else {
        return overview(groups);
    };
    let below = format!("{name} ");
    let inside: Vec<_> =
        group.entries.iter().filter(|entry| entry.command.starts_with(&below)).collect();
    let own = group.entries.iter().find(|entry| entry.command == name);

    let mut blocks = vec![];
    let summary = match own {
        Some(own) => &own.summary,
        None if words.len() == 1 => &group.summary,
        None => "",
    };
    if !summary.is_empty() {
        blocks.push(summary.to_owned());
    }
    let mut usage = vec![];
    usage.extend(own.map(Entry::line));
    if !inside.is_empty() {
        usage.push(format!("lm {name} <command>"));
    }
    blocks.push(format!("Usage: {}", usage.join("\n       ")));
    if let Some(own) = own {
        blocks.extend(details(own));
    }
    if !inside.is_empty() {
        let commands: Vec<_> = inside.iter().map(|entry| brief(entry)).collect();
        blocks.push(format!("Commands:\n{}", commands.join("\n\n")));
    }
    if own.is_none() && words.len() == 1 && !group.notes.is_empty() {
        blocks.push(group.notes.clone());
    }
    blocks.push(match own.and_then(|own| own.script.as_ref()) {
        Some(script) => format!("Runs {script} and ends with its exit code."),
        None if group.section.is_none() => format!("Run `lm {name} <command> --help` for one command."),
        None => format!("{EXIT_CODES}\n\nRun `lm --help` for the options every command accepts."),
    });
    blocks.join("\n\n")
}

fn details(entry: &Entry) -> Vec<String> {
    let mut blocks = vec![];
    // Yours have no text per argument, and the usage line already names them.
    if entry.source == Source::Builtin {
        if !entry.args.is_empty() {
            blocks.push(format!("Arguments:\n{}", params(&entry.args)));
        }
        if !entry.options.is_empty() {
            blocks.push(format!("Options:\n{}", options(&entry.options)));
        }
    }
    if !entry.notes.is_empty() {
        blocks.push(entry.notes.clone());
    }
    blocks
}

/// A command inside its group's page.
fn brief(entry: &Entry) -> String {
    let mut lines = vec![format!("  {}", entry.line()), format!("      {}", entry.summary)];
    if entry.source == Source::Builtin {
        let indent = |text: String| {
            text.lines().map(|line| format!("      {line}")).collect::<Vec<_>>().join("\n")
        };
        if !entry.args.is_empty() || !entry.options.is_empty() {
            let rows = [param_rows(&entry.args), option_rows(&entry.options)].concat();
            lines.push(indent(columns(&rows, 34)));
        }
    }
    lines.join("\n")
}

fn params(args: &[Param]) -> String {
    columns(&param_rows(args), 34)
}

fn options(options: &[Opt]) -> String {
    columns(&option_rows(options), 34)
}

fn param_rows(args: &[Param]) -> Vec<(String, String)> {
    args.iter()
        .map(|arg| (format!("  {}", arg.usage), describe(&arg.help, &arg.name, &arg.values, None)))
        .collect()
}

fn option_rows(options: &[Opt]) -> Vec<(String, String)> {
    let row = |option: &Opt| {
        let short = option.short.as_ref().map(|short| format!("{short}, ")).unwrap_or_default();
        let name = option.value.as_deref().unwrap_or_default();
        let help = describe(&option.help, name, &option.values, option.default.as_deref());
        (format!("  {short}{}", option.with_value()), help)
    };
    options.iter().map(row).collect()
}

/// The help text with the allowed values, unless the name shows them, and the default.
fn describe(help: &str, name: &str, values: &[String], default: Option<&str>) -> String {
    let mut text = help.to_owned();
    if !values.is_empty() && name != values.join("|") {
        text += &format!(" [{}]", values.join(", "));
    }
    if let Some(default) = default {
        text += &format!(" (default: {default})");
    }
    text.trim_start().to_owned()
}

#[cfg(test)]
mod tests {
    use clap::{Arg, ArgAction, Command, value_parser};
    use insta::assert_snapshot;
    use lm_core::{Exit, testkit::Sandbox};

    use super::*;
    use crate::{entry, user};

    fn limit() -> Arg {
        Arg::new("limit")
            .long("limit")
            .short('l')
            .value_name("n")
            .default_value("20")
            .help("Results shown")
    }

    fn defs() -> Vec<Def> {
        let run = |_: &Ctx, _: &clap::ArgMatches| Ok(Exit::Ok);
        vec![
            Def {
                section: Section::Tools,
                build: || {
                    Command::new("sweep")
                        .about("Free disk space")
                        .arg(Arg::new("task").action(ArgAction::Append).help("Only these tasks"))
                        .arg(
                            Arg::new("deep")
                                .long("deep")
                                .action(ArgAction::SetTrue)
                                .help("Also the slow ones"),
                        )
                        .after_help("Example:\n  lm sweep npm --deep")
                        .subcommand(Command::new("scan").about("Report only").arg(limit()))
                        .subcommand(Command::new("secret-one").about("Hidden").hide(true))
                },
                run,
            },
            Def {
                section: Section::Config,
                build: || {
                    Command::new("window")
                        .about("Building blocks for scenes")
                        .subcommand_required(true)
                        .after_help("Example:\n  lm window list")
                        .subcommand(Command::new("list").about("Open windows"))
                        .subcommand(
                            Command::new("open")
                                .about("Open an app and wait for its window")
                                .arg(Arg::new("app").required(true).help("App name"))
                                .arg(
                                    Arg::new("running")
                                        .long("running")
                                        .value_parser(["move", "new", "leave"])
                                        .default_value("move")
                                        .help("When it is already open"),
                                )
                                .arg(
                                    Arg::new("title")
                                        .long("title")
                                        .value_name("regex")
                                        .required(true)
                                        .help("Window title"),
                                )
                                .arg(
                                    Arg::new("kind")
                                        .long("kind")
                                        .value_name("kind")
                                        .value_parser(["a", "b"])
                                        .help("Kind"),
                                )
                                .arg(
                                    Arg::new("args")
                                        .last(true)
                                        .num_args(1..)
                                        .value_parser(value_parser!(std::ffi::OsString))
                                        .help("Passed to the app"),
                                )
                                .after_help("Example:\n  lm window open browser -- https://example.com"),
                        )
                },
                run,
            },
        ]
    }

    fn groups() -> Vec<Group> {
        let sandbox = Sandbox::new();
        sandbox.write(
            "home/.local/bin/my-lights",
            "#!/bin/bash\n\
             # lm: lights set | set | <room> <level> | Set the lights in a room\n\
             # lm: lights get | get | [room] | Show the lights\n",
        );
        sandbox.write(
            "home/.local/bin/net",
            "# lm: net vpn up | up | <name> | Connect\n\
             # lm: net vpn down | down | | Disconnect\n\
             # lm: lights off | off | | Turn all lights off\n\
             # lm: calc | | <expression...> | Work out a sum\n",
        );
        let ctx = sandbox.ctx();
        entry::groups(&ctx, &defs(), &user::find(&ctx, &[]).commands)
    }

    fn page_of(words: &str) -> String {
        page(&groups(), &words.split(' ').map(str::to_owned).collect::<Vec<_>>())
    }

    #[test]
    fn pages() {
        assert_snapshot!("overview", overview(&groups()));
        assert_snapshot!("group", page_of("window"));
        assert_snapshot!("command", page_of("window open"));
        assert_snapshot!("group_that_is_a_command", page_of("sweep"));
        assert_snapshot!("user_group", page_of("lights"));
        assert_snapshot!("user_command", page_of("lights set"));
        assert_snapshot!("user_single_command", page_of("calc"));
        assert_snapshot!("user_nested_group", page_of("net vpn"));
    }

    #[test]
    fn commands_as_json() {
        let groups = groups();
        let entries: Vec<_> = groups
            .iter()
            .flat_map(|group| &group.entries)
            .filter(|entry| ["window open", "lights set"].contains(&entry.command.as_str()))
            .collect();
        assert_snapshot!("json", serde_json::to_string_pretty(&entries).unwrap());
    }

    #[test]
    fn a_wrong_command_names_the_closest() {
        let error = |words: &str| {
            let words: Vec<_> = words.split(' ').map(str::to_owned).collect();
            let error = entry::resolve(&groups(), &words).unwrap_err();
            assert_eq!(lm_core::failure::code(&error), 2);
            error.to_string()
        };
        assert_eq!(
            error("windw"),
            "`lm windw` is not a command. Did you mean `lm window`?\n\
             Valid names: window, sweep, calc, lights, net"
        );
        assert_eq!(
            error("lights sett"),
            "`lm lights sett` is not a command. Did you mean `lm lights set`?\nValid names: set, get, off"
        );
        assert_eq!(error("net vpn zz"), "`lm net vpn zz` is not a command.\nValid names: up, down");
    }

    #[test]
    fn arguments_are_not_commands() {
        let depth = |words: &str| {
            entry::resolve(&groups(), &words.split(' ').map(str::to_owned).collect::<Vec<_>>()).unwrap()
        };
        assert_eq!(depth("lights set desk 40"), 2);
        assert_eq!(depth("net vpn up set"), 3);
        assert_eq!(depth("calc 1 + 1"), 1);
        assert_eq!(depth("lights"), 1);
    }
}
