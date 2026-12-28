//! Running other programs.

use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};

use crate::ctx::Ctx;

#[must_use = "nothing runs until capture, text, lines, ok or run is called"]
pub struct Cmd<'a> {
    ctx: &'a Ctx,
    program: String,
    args: Vec<OsString>,
    envs: Vec<(String, String)>,
    cwd: Option<PathBuf>,
    input: Option<Vec<u8>>,
    change: bool,
}

#[derive(Clone, Debug)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.code == 0
    }
}

impl<'a> Cmd<'a> {
    pub(crate) fn new(ctx: &'a Ctx, program: &str) -> Self {
        Self {
            ctx,
            program: program.into(),
            args: vec![],
            envs: vec![],
            cwd: None,
            input: None,
            change: false,
        }
    }

    pub fn arg(mut self, arg: impl AsRef<OsStr>) -> Self {
        self.args.push(arg.as_ref().to_owned());
        self
    }

    pub fn args<S: AsRef<OsStr>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args.extend(args.into_iter().map(|arg| arg.as_ref().to_owned()));
        self
    }

    pub fn env(mut self, key: &str, value: &str) -> Self {
        self.envs.push((key.into(), value.into()));
        self
    }

    pub fn cwd(mut self, dir: &Path) -> Self {
        self.cwd = Some(dir.to_owned());
        self
    }

    pub fn input(mut self, bytes: impl Into<Vec<u8>>) -> Self {
        self.input = Some(bytes.into());
        self
    }

    /// Marks a command that changes something, so `--dry-run` only prints it.
    pub fn change(mut self) -> Self {
        self.change = true;
        self
    }

    /// The command line as you would type it.
    pub fn line(&self) -> String {
        std::iter::once(self.program.clone())
            .chain(self.args.iter().map(|arg| arg.to_string_lossy().into_owned()))
            .map(|word| {
                let plain = |c: char| c.is_ascii_alphanumeric() || "-_./:=@,+~".contains(c);
                if !word.is_empty() && word.chars().all(plain) {
                    word
                } else {
                    format!("'{}'", word.replace('\'', r"'\''"))
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn command(&self) -> Result<Command> {
        let path = self
            .ctx
            .which(&self.program)
            .with_context(|| format!("{} is not installed", self.program))?;
        let mut command = Command::new(path);
        command.args(&self.args).env_clear().envs(self.ctx.environment());
        command.envs(self.envs.iter().map(|(key, value)| (key, value)));
        if let Some(dir) = &self.cwd {
            command.current_dir(dir);
        }
        Ok(command)
    }

    /// Prints the line instead of running it, when this is a dry run.
    fn skipped(&self) -> bool {
        if self.change && self.ctx.opts.dry_run {
            self.ctx.ui.info(format!("would run: {}", self.line()));
            return true;
        }
        false
    }

    /// Runs quietly and returns the output. A missing program is an error; a
    /// failing one is not. Without `input` it reads nothing.
    pub fn capture(self) -> Result<Output> {
        if self.skipped() {
            return Ok(Output { code: 0, stdout: String::new(), stderr: String::new() });
        }
        let mut command = self.command()?;
        command.stdin(if self.input.is_some() { Stdio::piped() } else { Stdio::null() });
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().with_context(|| format!("cannot run {}", self.program))?;
        let writer = self.input.clone().zip(child.stdin.take()).map(|(bytes, mut stdin)| {
            std::thread::spawn(move || {
                let _ = stdin.write_all(&bytes);
            })
        });
        let output = child.wait_with_output()?;
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        Ok(Output {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// Like `capture`, but a failing program is an error with its message.
    pub fn text(self) -> Result<String> {
        let line = self.line();
        let output = self.capture()?;
        if !output.ok() {
            bail!("{line} failed: {}", output.stderr.trim());
        }
        Ok(output.stdout.trim_end().to_owned())
    }

    /// Non-empty output lines.
    pub fn lines(self) -> Result<Vec<String>> {
        let text = self.text()?;
        Ok(text.lines().filter(|line| !line.trim().is_empty()).map(str::to_owned).collect())
    }

    /// Whether it runs and succeeds.
    pub fn ok(self) -> bool {
        self.capture().is_ok_and(|output| output.ok())
    }

    /// Runs with the terminal attached, so the user sees it and can answer.
    /// Returns the exit code.
    pub fn status(self) -> Result<i32> {
        if self.skipped() {
            return Ok(0);
        }
        let mut command = self.command()?;
        // Under `curl | bash`, stdin is the script, so children read the terminal.
        let terminal = || self.ctx.ui.has_terminal().then(|| File::open("/dev/tty").ok()).flatten();
        if self.input.is_some() {
            command.stdin(Stdio::piped());
        } else if !std::io::stdin().is_terminal() {
            command.stdin(terminal().map_or_else(Stdio::null, Stdio::from));
        }
        if self.ctx.opts.json {
            // Keep stdout for the JSON result.
            command.stdout(std::io::stderr());
        }
        let mut child = command.spawn().with_context(|| format!("cannot run {}", self.program))?;
        if let (Some(bytes), Some(mut stdin)) = (&self.input, child.stdin.take()) {
            let _ = stdin.write_all(bytes);
        }
        Ok(child.wait()?.code().unwrap_or(-1))
    }

    /// Like `status`, but a failure is an error.
    pub fn run(self) -> Result<()> {
        let line = self.line();
        match self.status()? {
            0 => Ok(()),
            code => bail!("{line} failed with exit code {code}"),
        }
    }
}
