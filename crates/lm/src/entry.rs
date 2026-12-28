//! One shape for every command, built in or yours, so help, `lm commands` and
//! completions treat them alike.

use clap::{Arg, ArgAction, Command};
use lm_core::{Ctx, Def, Failure, Section};
use serde::Serialize;

use crate::user::UserCommand;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Builtin,
    User,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Param {
    pub name: String,
    pub required: bool,
    pub multiple: bool,
    pub values: Vec<String>,
    pub help: String,
    /// As in a usage line: `<key>` or `[task...]`.
    #[serde(skip)]
    pub usage: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Opt {
    /// `--limit`, or `-s` when it has only a short form.
    pub name: String,
    pub short: Option<String>,
    /// Name of its value, or null for a switch.
    pub value: Option<String>,
    pub required: bool,
    pub values: Vec<String>,
    pub default: Option<String>,
    pub help: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub command: String,
    pub summary: String,
    pub args: Vec<Param>,
    pub options: Vec<Opt>,
    pub source: Source,
    pub script: Option<String>,
    /// Everything after the command in a usage line.
    #[serde(skip)]
    pub usage: String,
    /// Examples and notes below the options.
    #[serde(skip)]
    pub notes: String,
}

impl Entry {
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.command.split(' ')
    }

    /// `lm config set <key> <value>`
    pub fn line(&self) -> String {
        format!("lm {} {}", self.command, self.usage).trim_end().to_owned()
    }
}

/// A top-level name with its summary and commands.
pub struct Group {
    pub name: String,
    pub summary: String,
    /// None for the user's own.
    pub section: Option<Section>,
    pub notes: String,
    pub entries: Vec<Entry>,
}

impl Group {
    /// The command the bare name runs, such as `lm clean`.
    pub fn own(&self) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.command == self.name)
    }

    /// The names after the group name, each once.
    pub fn children(&self) -> Vec<&str> {
        let mut names = vec![];
        for name in self.entries.iter().filter_map(|entry| entry.words().nth(1)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        names
    }
}

/// Built-in groups in section order, then the user's.
pub fn groups(ctx: &Ctx, defs: &[Def], users: &[UserCommand]) -> Vec<Group> {
    let mut groups: Vec<_> = defs.iter().map(builtin).collect();
    groups.sort_by_key(|group| group.section);
    for command in users {
        let entry = user(ctx, command);
        match groups.iter_mut().find(|group| group.section.is_none() && group.name == command.words[0]) {
            Some(group) => group.entries.push(entry),
            None => groups.push(Group {
                name: command.words[0].clone(),
                summary: String::new(),
                section: None,
                notes: String::new(),
                entries: vec![entry],
            }),
        }
    }
    for group in groups.iter_mut().filter(|group| group.section.is_none()) {
        group.summary = group.own().map(|entry| entry.summary.clone()).unwrap_or_default();
    }
    groups
}

fn builtin(def: &Def) -> Group {
    let mut command = (def.build)().disable_help_flag(true).disable_help_subcommand(true);
    command.build();
    let mut entries = vec![];
    walk(&command, command.get_name().to_owned(), &mut entries);
    Group {
        name: command.get_name().to_owned(),
        summary: about(&command),
        section: Some(def.section),
        notes: notes(&command),
        entries,
    }
}

fn walk(command: &Command, name: String, entries: &mut Vec<Entry>) {
    let children: Vec<_> = command.get_subcommands().filter(|child| !child.is_hide_set()).collect();
    let group_only = command.is_subcommand_required_set()
        || (command.is_arg_required_else_help_set() && command.get_positionals().next().is_none());
    if children.is_empty() || !group_only {
        entries.push(entry(command, name.clone()));
    }
    for child in children {
        walk(child, format!("{name} {}", child.get_name()), entries);
    }
}

fn about(command: &Command) -> String {
    command.get_about().map(ToString::to_string).unwrap_or_default()
}

fn notes(command: &Command) -> String {
    command.get_after_help().map(|notes| notes.to_string().trim_end().to_owned()).unwrap_or_default()
}

fn entry(command: &Command, name: String) -> Entry {
    let shown = || command.get_arguments().filter(|arg| !arg.is_hide_set());
    let args: Vec<_> = shown().filter(|arg| arg.is_positional()).map(param).collect();
    let options: Vec<_> = shown().filter(|arg| !arg.is_positional()).map(option).collect();
    // `[-- <args...>]` ends the line, after the options.
    let (last, first): (Vec<_>, Vec<_>) =
        args.iter().map(|arg| arg.usage.clone()).partition(|usage| usage.starts_with("[-- "));
    let parts = [first, options.iter().map(Opt::usage).collect(), last].concat();
    Entry {
        command: name,
        summary: about(command),
        usage: parts.join(" "),
        notes: notes(command),
        args,
        options,
        source: Source::Builtin,
        script: None,
    }
}

fn values(arg: &Arg) -> Vec<String> {
    let all = arg.get_possible_values();
    all.iter().filter(|value| !value.is_hide_set()).map(|value| value.get_name().to_owned()).collect()
}

fn help(arg: &Arg) -> String {
    arg.get_help().map(ToString::to_string).unwrap_or_default()
}

/// The name shown in `<...>`: the one the command gives, or its allowed values.
fn value_name(arg: &Arg, values: &[String]) -> String {
    match arg.get_value_names() {
        Some(names) => names.iter().map(ToString::to_string).collect::<Vec<_>>().join(" "),
        None if !values.is_empty() => values.join("|"),
        None => arg.get_id().to_string(),
    }
}

fn param(arg: &Arg) -> Param {
    let values = values(arg);
    let name = value_name(arg, &values);
    let multiple = matches!(arg.get_action(), ArgAction::Append)
        || arg.get_num_args().is_some_and(|count| count.max_values() > 1);
    let required = arg.is_required_set();
    let dots = if multiple { "..." } else { "" };
    let usage = match (arg.is_last_set(), required) {
        (true, _) => format!("[-- <{name}{dots}>]"),
        (false, true) => format!("<{name}{dots}>"),
        (false, false) => format!("[{name}{dots}]"),
    };
    Param { name, required, multiple, values, help: help(arg), usage }
}

pub fn option(arg: &Arg) -> Opt {
    let values = values(arg);
    let short = arg.get_short().map(|short| format!("-{short}"));
    let long = arg.get_long().map(|long| format!("--{long}"));
    let defaults = arg.get_default_values().iter().map(|value| value.to_string_lossy());
    let default = defaults.collect::<Vec<_>>().join(",");
    let takes_value = arg.get_action().takes_values();
    Opt {
        name: long.clone().or_else(|| short.clone()).unwrap_or_default(),
        short: long.and(short),
        value: takes_value.then(|| value_name(arg, &values)),
        required: arg.is_required_set(),
        values,
        default: Some(default).filter(|text| takes_value && !text.is_empty()),
        help: help(arg),
    }
}

impl Opt {
    /// `--limit <n>`
    pub fn with_value(&self) -> String {
        match &self.value {
            Some(value) => format!("{} <{value}>", self.name),
            None => self.name.clone(),
        }
    }

    fn usage(&self) -> String {
        let text = self.with_value();
        if self.required { text } else { format!("[{text}]") }
    }
}

fn user(ctx: &Ctx, command: &UserCommand) -> Entry {
    let (mut args, mut options) = (vec![], vec![]);
    for word in split(&command.args).into_iter().filter(|word| *word != "--") {
        match described(word) {
            Described::Param(param) => args.push(param),
            Described::Opt(option) => options.push(option),
        }
    }
    Entry {
        command: command.words.join(" "),
        summary: command.summary.clone(),
        usage: command.args.clone(),
        notes: String::new(),
        args,
        options,
        source: Source::User,
        script: Some(ctx.paths.tilde(&command.script)),
    }
}

/// Words at the top level: `[-s <size>]` is one.
fn split(text: &str) -> Vec<&str> {
    let mut depth = 0_usize;
    let words = text.split(|c: char| {
        match c {
            '<' | '[' => depth += 1,
            '>' | ']' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && c.is_whitespace()
    });
    words.filter(|word| !word.is_empty()).collect()
}

enum Described {
    Param(Param),
    Opt(Opt),
}

/// Reads one word of the arguments text: `<room>`, `[on|off]`, `<file...>`,
/// `[--size <n>]`, `--all` or `[-- <command>]`.
fn described(word: &str) -> Described {
    let bare = word.trim_end_matches("...");
    let optional = bare.starts_with('[') && bare.ends_with(']');
    let inner = if optional { bare[1..bare.len() - 1].trim() } else { bare };
    if inner.starts_with('-') && inner != "--" && !inner.starts_with("-- ") {
        let mut parts = inner.splitn(2, [' ', '=']);
        let mut names = parts.next().unwrap_or_default().split([',', '|']);
        let name = names.next().unwrap_or_default().to_owned();
        let value = parts.next().map(|value| strip(value.trim()).to_owned());
        let values = value.as_deref().map(choices).unwrap_or_default();
        return Described::Opt(Opt {
            name,
            short: None,
            value,
            required: !optional,
            values,
            default: None,
            help: String::new(),
        });
    }
    let text = inner.trim_start_matches("-- ");
    let name = strip(text.trim_end_matches("...")).trim_end_matches("...").to_owned();
    let multiple = [word, text, strip(text)].iter().any(|text| text.ends_with("..."));
    let required = !optional;
    Described::Param(Param {
        values: choices(&name),
        name,
        required,
        multiple,
        help: String::new(),
        usage: word.to_owned(),
    })
}

fn strip(text: &str) -> &str {
    text.strip_prefix('<').and_then(|text| text.strip_suffix('>')).unwrap_or(text)
}

/// `on|off` as two words; anything else has no fixed choices.
fn choices(name: &str) -> Vec<String> {
    let words: Vec<_> = name.split('|').collect();
    let plain = |word: &&str| {
        !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if words.len() < 2 || !words.iter().all(|word| plain(word) && !word.starts_with('-')) {
        return vec![];
    }
    words.into_iter().map(str::to_owned).collect()
}

/// How many of `words` name a command or group. The rest are its arguments. A
/// word that fits nothing is an error naming the closest match.
pub fn resolve(groups: &[Group], words: &[String]) -> lm_core::Result<usize> {
    let commands = || groups.iter().flat_map(|group| &group.entries);
    for (depth, word) in words.iter().enumerate() {
        let below = |entry: &&Entry| entry.words().zip(words).take(depth).all(|(a, b)| a == b);
        let inside = |entry: &&Entry| entry.words().count() > depth && below(entry);
        if commands().filter(inside).any(|entry| entry.words().nth(depth) == Some(word)) {
            continue;
        }
        if depth > 0
            && commands().any(|entry| entry.words().eq(words[..depth].iter().map(String::as_str)))
        {
            return Ok(depth);
        }
        let mut names: Vec<&str> = vec![];
        for name in commands().filter(inside).filter_map(|entry| entry.words().nth(depth)) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        return Err(unknown(&words[..depth].join(" "), word, &names));
    }
    Ok(words.len())
}

/// The error for a wrong command: exit code 2, the closest match and all names.
pub fn unknown(parent: &str, word: &str, names: &[&str]) -> anyhow::Error {
    let shown = format!("lm {parent} {word}").replace("  ", " ");
    let mut message = format!("`{shown}` is not a command.");
    if let Some(name) = closest(word, names) {
        message += &format!(" Did you mean `{}`?", format!("lm {parent} {name}").replace("  ", " "));
    }
    Failure::usage(format!("{message}\nValid names: {}", names.join(", ")))
}

pub fn closest<'a>(word: &str, names: &[&'a str]) -> Option<&'a str> {
    let score = |name: &str| strsim::jaro_winkler(&word.to_lowercase(), &name.to_lowercase());
    let best = names.iter().copied().max_by(|a, b| score(a).total_cmp(&score(b)))?;
    (score(best) >= 0.7).then_some(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> (Vec<Param>, Vec<Opt>) {
        let (mut args, mut options) = (vec![], vec![]);
        for word in split(text) {
            match described(word) {
                Described::Param(param) => args.push(param),
                Described::Opt(option) => options.push(option),
            }
        }
        (args, options)
    }

    #[test]
    fn reads_the_arguments_text() {
        let (args, options) =
            read("[-s <WxH>] [--fast] --all <room> [on|off] <file...> [-- <command>...]");
        let args: Vec<_> =
            args.iter().map(|arg| (arg.name.as_str(), arg.required, arg.multiple)).collect();
        assert_eq!(
            args,
            [
                ("room", true, false),
                ("on|off", false, false),
                ("file", true, true),
                ("command", false, true)
            ]
        );
        let options: Vec<_> = options
            .iter()
            .map(|option| (option.name.as_str(), option.value.as_deref(), option.required))
            .collect();
        assert_eq!(
            options,
            [("-s", Some("WxH"), false), ("--fast", None, false), ("--all", None, true)]
        );
    }

    #[test]
    fn only_plain_words_are_choices() {
        assert_eq!(choices("on|off"), ["on", "off"]);
        assert!(choices("+N|-N").is_empty() && choices("room").is_empty());
    }

    #[test]
    fn odd_arguments_do_not_panic() {
        for text in
            ["[", "]", "<>", "[]", "...", "--", "-", "[--]", "[-]", "< a", "[é", "|", "<a|>", "[-- ]"]
        {
            read(text);
        }
    }

    #[test]
    fn closest_needs_some_likeness() {
        assert_eq!(closest("cofnig", &["clean", "config"]), Some("config"));
        assert_eq!(closest("SAVE", &["save"]), Some("save"));
        assert_eq!(closest("xyz", &["clean", "config"]), None);
        assert_eq!(closest("x", &[]), None);
    }
}
