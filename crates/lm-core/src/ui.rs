//! Output and questions. Results go to stdout, warnings and questions elsewhere.
//! Questions use `/dev/tty`, because stdin may be a script.

use std::{
    collections::BTreeMap,
    fs::{File, OpenOptions},
    io::{BufRead, BufReader, IsTerminal, Write},
};

use anyhow::Result;
use serde::Serialize;

use crate::{ctx::Globals, failure::Failure};

#[derive(Clone, Debug)]
pub struct Ui {
    json: bool,
    quiet: bool,
    yes: bool,
    color: bool,
    color_err: bool,
    terminal: bool,
}

impl Ui {
    pub(crate) fn new(opts: &Globals, env: &BTreeMap<String, String>) -> Self {
        let plain = opts.no_color || env.get("NO_COLOR").is_some_and(|value| !value.is_empty());
        let terminal = env.get("LM_NO_TTY").is_none()
            && OpenOptions::new().read(true).write(true).open("/dev/tty").is_ok();
        Self {
            json: opts.json,
            quiet: opts.quiet,
            yes: opts.yes,
            color: !plain && std::io::stdout().is_terminal(),
            color_err: !plain && std::io::stderr().is_terminal(),
            terminal,
        }
    }

    /// Whether a person can answer questions.
    pub fn has_terminal(&self) -> bool {
        self.terminal
    }

    pub fn is_json(&self) -> bool {
        self.json
    }

    /// Whether stdout shows colors.
    pub fn has_color(&self) -> bool {
        self.color
    }

    fn paint(on: bool, code: &str, text: &str) -> String {
        if on { format!("\x1b[{code}m{text}\x1b[0m") } else { text.to_owned() }
    }

    pub fn bold(&self, text: &str) -> String {
        Self::paint(self.color, "1", text)
    }

    pub fn dim(&self, text: &str) -> String {
        Self::paint(self.color, "2", text)
    }

    /// Heading of a step.
    pub fn title(&self, text: impl AsRef<str>) {
        if !self.json && !self.quiet {
            line(&self.bold(text.as_ref()));
        }
    }

    /// Detail below a heading.
    pub fn info(&self, text: impl AsRef<str>) {
        if !self.json && !self.quiet {
            line(&format!("  {}", text.as_ref()));
        }
    }

    /// The answer of a command. Shown even with `--quiet`.
    pub fn print(&self, text: impl AsRef<str>) {
        if !self.json {
            line(text.as_ref());
        }
    }

    /// Something the user should look at. Goes to stderr.
    pub fn warn(&self, text: impl AsRef<str>) {
        eprintln!("{}", Self::paint(self.color_err, "33", &format!("  ! {}", text.as_ref())));
    }

    pub fn error(&self, text: impl AsRef<str>) {
        eprintln!("{}", Self::paint(self.color_err, "31", &format!("lm: {}", text.as_ref())));
    }

    /// The result for `--json`. Print exactly one per command.
    pub fn json(&self, value: &impl Serialize) -> Result<()> {
        if self.json {
            line(&serde_json::to_string_pretty(value)?);
        }
        Ok(())
    }

    /// Aligned columns.
    pub fn table(&self, rows: &[Vec<String>]) {
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let width = |column: usize| {
            rows.iter()
                .filter_map(|row| row.get(column))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        };
        let widths: Vec<_> = (0..columns).map(width).collect();
        for row in rows {
            let cells: Vec<_> =
                row.iter().zip(&widths).map(|(cell, width)| format!("{cell:<width$}")).collect();
            self.print(cells.join("  ").trim_end());
        }
    }

    /// Asks before a change. `--yes` agrees. Without a terminal it is an error
    /// with exit code 4. Enter means no.
    pub fn confirm(&self, question: &str) -> Result<bool> {
        if self.yes {
            return Ok(true);
        }
        let answer = self.prompt(&format!("{question} [y/N] "))?;
        Ok(matches!(answer.to_ascii_lowercase().as_str(), "y" | "yes"))
    }

    /// Asks for a line of text. `--yes` does not answer it.
    pub fn ask(&self, question: &str) -> Result<String> {
        self.prompt(&format!("{question} "))
    }

    /// Asks for one of `options` by number and returns its index.
    pub fn choose(&self, question: &str, options: &[&str]) -> Result<usize> {
        let mut tty = self.tty(question)?;
        writeln!(tty, "{question}")?;
        for (index, option) in options.iter().enumerate() {
            writeln!(tty, "  {}  {option}", index + 1)?;
        }
        loop {
            let answer = self.prompt(&format!("Number, 1 to {}: ", options.len()))?;
            match answer.parse::<usize>() {
                Ok(number) if (1..=options.len()).contains(&number) => return Ok(number - 1),
                _ => writeln!(tty, "Type a number from 1 to {}.", options.len())?,
            }
        }
    }

    /// Asks without showing what is typed.
    pub fn secret(&self, question: &str) -> Result<String> {
        drop(self.tty(question)?);
        Ok(rpassword::prompt_password(format!("{question} "))?)
    }

    /// Writes to the terminal even when stdout is redirected.
    pub fn tell(&self, text: &str) -> Result<()> {
        writeln!(self.tty(text)?, "{text}")?;
        Ok(())
    }

    fn tty(&self, question: &str) -> Result<File> {
        if !self.terminal {
            return Err(Failure::needs_terminal(format!(
                "a terminal is needed to answer: {}",
                question.trim()
            )));
        }
        Ok(OpenOptions::new().read(true).write(true).open("/dev/tty")?)
    }

    fn prompt(&self, text: &str) -> Result<String> {
        let mut tty = self.tty(text)?;
        write!(tty, "{text}")?;
        tty.flush()?;
        let mut answer = String::new();
        if BufReader::new(tty).read_line(&mut answer)? == 0 {
            return Err(Failure::needs_terminal("the terminal was closed before an answer"));
        }
        Ok(answer.trim().to_owned())
    }
}

/// Prints a line. A closed pipe, as in `lm commands | head`, ends the program
/// quietly.
fn line(text: &str) {
    if let Err(error) = writeln!(std::io::stdout().lock(), "{text}") {
        let closed = error.kind() == std::io::ErrorKind::BrokenPipe;
        std::process::exit(if closed { 0 } else { 1 });
    }
}
