//! Commands from the `# lm:` lines of the user's own scripts:
//! `# lm: <command> | <what the script receives> | <arguments> | <summary>`

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

use lm_core::{Ctx, Failure, fsx};

/// Lines read from each script.
const LINES: usize = 80;
/// Bytes read from each script, for files without line breaks.
const BYTES: u64 = 64 << 10;

#[derive(Clone, Debug, PartialEq)]
pub struct UserCommand {
    /// `["lights", "set"]`
    pub words: Vec<String>,
    /// Put before the user's arguments.
    pub receives: Vec<String>,
    /// As written, for help.
    pub args: String,
    pub summary: String,
    pub script: PathBuf,
}

#[derive(Default)]
pub struct Found {
    pub commands: Vec<UserCommand>,
    /// Lines that do not give a command, and why.
    pub problems: Vec<String>,
    /// Why `lomarchy.jsonc` could not be read. The default folders were used.
    pub config_error: Option<anyhow::Error>,
}

/// Finds the commands. `reserved` names are never replaced.
pub fn find(ctx: &Ctx, reserved: &[String]) -> Found {
    let (dirs, config_error) = match folders(ctx) {
        Ok(dirs) => (dirs, None),
        Err(error) => (default_folders(), Some(error)),
    };
    Found { config_error, ..scan(ctx, &dirs, reserved) }
}

pub fn default_folders() -> Vec<String> {
    lm_core::config::Commands::default().paths
}

fn folders(ctx: &Ctx) -> lm_core::Result<Vec<String>> {
    if ctx.opts.repo.is_none() && ctx.machine()?.is_none() {
        return Ok(default_folders());
    }
    Ok(ctx.config()?.commands.paths)
}

fn scan(ctx: &Ctx, dirs: &[String], reserved: &[String]) -> Found {
    let mut found = Found::default();
    let mut owners = BTreeMap::<Vec<String>, String>::new();
    for script in scripts(ctx, dirs) {
        let shown = ctx.paths.tilde(&script);
        for (number, parsed) in read(&script) {
            let place = format!("{shown}:{number}");
            let command = match parsed {
                Ok(command) => command,
                Err(problem) => {
                    found.problems.push(format!("{place}: {problem}"));
                    continue;
                }
            };
            let name = command.words.join(" ");
            if reserved.contains(&command.words[0]) {
                let builtin = &command.words[0];
                found.problems.push(format!("{place}: `{name}` is ignored; `{builtin}` is built in"));
            } else if let Some(owner) = owners.get(&command.words) {
                found.problems.push(format!("{place}: `{name}` is ignored; {owner} already has it"));
            } else {
                owners.insert(command.words.clone(), place);
                found.commands.push(command);
            }
        }
    }
    found.commands.sort_by(|a, b| a.words[0].cmp(&b.words[0]));
    found
}

/// Regular files in the folders, each once: a link to a script that was already
/// found is left out.
fn scripts(ctx: &Ctx, dirs: &[String]) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut scripts = vec![];
    for dir in dirs {
        let Ok(children) = fs::read_dir(ctx.paths.expand(dir)) else { continue };
        let mut files: Vec<_> = children
            .flatten()
            .map(|child| child.path())
            .filter(|path| path.is_file())
            .map(|path| (path.is_symlink(), path))
            .collect();
        files.sort();
        for (_, path) in files {
            if path.canonicalize().is_ok_and(|real| seen.insert(real)) {
                scripts.push(path);
            }
        }
    }
    scripts
}

/// The `# lm:` lines of one file with their line numbers. Binary and unreadable
/// files have none.
fn read(script: &Path) -> Vec<(usize, Result<UserCommand, String>)> {
    let mut found = vec![];
    let Ok(file) = File::open(script) else { return found };
    let mut reader = BufReader::new(file.take(BYTES));
    if !reader.fill_buf().is_ok_and(|start| !start.contains(&0)) {
        return found;
    }
    let mut line = vec![];
    for number in 1..=LINES {
        line.clear();
        if !reader.read_until(b'\n', &mut line).is_ok_and(|length| length > 0) {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        if let Some(definition) = text.trim().strip_prefix("# lm:") {
            found.push((number, parse(definition, script)));
        }
    }
    found
}

fn parse(definition: &str, script: &Path) -> Result<UserCommand, String> {
    let fields = fields(definition);
    let [command, receives, args, summary] = fields[..] else {
        return Err("needs four parts: command | what the script receives | arguments | summary".into());
    };
    let words: Vec<_> = command.split_whitespace().map(str::to_owned).collect();
    if words.is_empty() {
        return Err("the command has no name".into());
    }
    let plain = |word: &String| {
        !word.starts_with('-') && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c))
    };
    if let Some(word) = words.iter().find(|word| !plain(word)) {
        return Err(format!("`{word}` is not a valid command name; use letters, digits, `-` and `_`"));
    }
    if summary.is_empty() {
        return Err(format!("`{}` has no summary", words.join(" ")));
    }
    Ok(UserCommand {
        words,
        receives: receives.split_whitespace().map(str::to_owned).collect(),
        args: args.to_owned(),
        summary: summary.to_owned(),
        script: script.to_owned(),
    })
}

/// Splits at the first three `|` that stand alone. One inside `<on|off>` or
/// `[a | b]` belongs to the arguments.
fn fields(definition: &str) -> Vec<&str> {
    let mut fields = vec![];
    let (mut start, mut depth) = (0, 0_usize);
    let mut before = ' ';
    for (at, c) in definition.char_indices() {
        let after = definition[at + c.len_utf8()..].chars().next().unwrap_or(' ');
        match c {
            '<' | '[' => depth += 1,
            '>' | ']' => depth = depth.saturating_sub(1),
            '|' if depth == 0 && before.is_whitespace() && after.is_whitespace() && fields.len() < 3 => {
                fields.push(definition[start..at].trim());
                start = at + 1;
            }
            _ => {}
        }
        before = c;
    }
    fields.push(definition[start..].trim());
    fields
}

/// Runs the script with everything after the command untouched.
pub fn run(ctx: &Ctx, command: &UserCommand, args: &[std::ffi::OsString]) -> lm_core::Result<u8> {
    if !fsx::is_executable(&command.script) {
        let script = ctx.paths.tilde(&command.script);
        return Err(Failure {
            code: 1,
            message: format!("{script} is not executable; run chmod +x {script}"),
        }
        .into());
    }
    let code = ctx
        .cmd(&command.script.to_string_lossy())
        .args(&command.receives)
        .args(args)
        .keep_stdin()
        .change()
        .status()?;
    Ok(u8::try_from(code).unwrap_or(1))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use lm_core::testkit::Sandbox;

    use super::*;

    fn names(found: &Found) -> Vec<String> {
        found.commands.iter().map(|command| command.words.join(" ")).collect()
    }

    #[test]
    fn a_line_has_four_parts() {
        let script = Path::new("/x");
        let command = parse(" lights set | set --now | <room> <on|off> | Set | dim ", script).unwrap();
        assert_eq!(command.words, ["lights", "set"]);
        assert_eq!(command.receives, ["set", "--now"]);
        assert_eq!(command.args, "<room> <on|off>");
        assert_eq!(command.summary, "Set | dim");
        let calc = parse(" calc | | [a | b] | Work it out", script).unwrap();
        assert_eq!((calc.receives.len(), calc.args.as_str()), (0, "[a | b]"));
        assert_eq!(parse("calc | | | Sum", script).unwrap().args, "");
    }

    #[test]
    fn a_wrong_line_says_why() {
        for (line, reason) in [
            ("calc", "four parts"),
            ("calc | x | y", "four parts"),
            (" | x | y | z", "no name"),
            ("a/b | x | y | z", "`a/b` is not a valid"),
            ("--all | x | y | z", "`--all` is not a valid"),
            ("calc | x | y | ", "no summary"),
        ] {
            let error = parse(line, Path::new("/x")).unwrap_err();
            assert!(error.contains(reason), "{line}: {error}");
        }
    }

    #[test]
    fn finds_lines_in_the_first_80_lines_only() {
        let sandbox = Sandbox::new();
        let filler = |lines: usize| "#\n".repeat(lines);
        let line = |name: &str| format!("# lm: {name} | | | Does {name}\n");
        sandbox.write("home/.local/bin/a", &(filler(79) + &line("last") + &line("late")));
        sandbox.write("home/.local/bin/b", &format!("#!/bin/bash\n{}  {}", line("one"), line("two")));
        sandbox.write("home/.local/bin/binary", &format!("\0\n{}", line("binary")));
        sandbox.write("home/.local/bin/sub/c", &line("nested"));
        let found = find(&sandbox.ctx(), &[]);
        assert_eq!(names(&found), ["last", "one", "two"]);
        assert!(found.problems.is_empty());
    }

    #[test]
    fn odd_files_are_skipped() {
        let sandbox = Sandbox::new();
        let locked = sandbox.write("home/.local/bin/locked", "# lm: locked | | | x\n");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        symlink("nowhere", sandbox.home().join(".local/bin/broken")).unwrap();
        let pipe = sandbox.home().join(".local/bin/pipe");
        assert!(sandbox.ctx().cmd("mkfifo").arg(&pipe).ok());
        fs::write(sandbox.home().join(".local/bin/bytes"), b"\xff\xfe\n# lm: ok | | | x\n").unwrap();
        assert_eq!(names(&find(&sandbox.ctx(), &[])), ["ok"]);
    }

    #[test]
    fn names_belong_to_the_first_owner() {
        let sandbox = Sandbox::new();
        sandbox
            .config(r#"{ "version": 1, "commands": { "paths": ["~/one", "two", "~/one", "~/none"] } }"#);
        let first =
            sandbox.write("home/one/first", "# lm: save | | | x\n# lm: a b | | | x\n# lm: a | | | x\n");
        sandbox.write("home/two/second", "# lm: a b | | | x\n# lm: a c | | | x\n# lm: nothing\n");
        symlink(first, sandbox.home().join("two/alias")).unwrap();
        let found = find(&sandbox.ctx(), &["save".into()]);
        assert_eq!(names(&found), ["a b", "a", "a c"]);
        assert_eq!(
            found.problems,
            [
                "~/one/first:1: `save` is ignored; `save` is built in",
                "~/two/second:1: `a b` is ignored; ~/one/first:2 already has it",
                "~/two/second:3: needs four parts: command | what the script receives | arguments | summary",
            ]
        );
    }

    #[test]
    fn a_missing_or_broken_config_uses_the_default_folder() {
        let sandbox = Sandbox::new();
        sandbox.write("home/.local/bin/x", "# lm: x | | | x\n");
        sandbox.config("{ broken");
        let found = find(&sandbox.ctx(), &[]);
        assert_eq!(names(&found), ["x"]);
        assert!(found.config_error.unwrap().to_string().starts_with("lomarchy.jsonc:1:"));
        fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
        let found = find(&sandbox.ctx(), &[]);
        assert_eq!(names(&found), ["x"]);
        assert!(found.config_error.is_none(), "an unconnected machine is not an error");
    }
}
