//! The real questions, answered in a pseudo-terminal made by `script`. The test
//! binary starts itself again as the program.

use std::{
    io::{Read, Write},
    os::unix::process::ExitStatusExt,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

use lm_core::{Ctx, Def, Exit, Section, cli, testkit::Sandbox};

const OLD: &str = "correct horse battery";
const NEW: &str = "another long one";

/// The commands of this crate, and `apply` as a caller would run it.
fn commands() -> Vec<Def> {
    let mut defs = lm_secret::commands();
    defs.push(Def {
        section: Section::Sync,
        build: || clap::Command::new("apply"),
        run: |ctx, _| {
            let mut record = ctx.record()?;
            let applied = lm_secret::apply(ctx, &ctx.config()?, &mut record, &[], None)?;
            println!("{}", serde_json::to_string(&applied)?);
            Ok(Exit::Ok)
        },
    });
    defs
}

#[test]
#[ignore = "started by the other tests"]
fn program() {
    let args = std::env::var("LM_TEST_ARGS").unwrap();
    let defs = commands();
    let matches = cli::app(&defs).get_matches_from(args.split(' '));
    let ctx = Ctx::from_env(cli::globals(&matches)).unwrap();
    std::process::exit(cli::dispatch(&ctx, &defs, &matches).into());
}

struct Terminal {
    child: Child,
    shown: Arc<Mutex<Vec<u8>>>,
    seen: usize,
}

impl Terminal {
    fn start(sandbox: &Sandbox, args: &str) -> Self {
        let program = std::env::current_exe().unwrap();
        let line = format!("'{}' --ignored --exact program --nocapture", program.display());
        let mut child = Command::new("script")
            .args(["-qec", &line, "/dev/null"])
            .env_clear()
            .envs(sandbox.env().iter().filter(|(key, _)| *key != "LM_NO_TTY"))
            .env("LM_TEST_ARGS", format!("lm {args}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let shown = Arc::new(Mutex::new(vec![]));
        let (mut output, copy) = (child.stdout.take().unwrap(), shown.clone());
        thread::spawn(move || {
            let mut buffer = [0; 1024];
            while let Ok(count @ 1..) = output.read(&mut buffer) {
                copy.lock().unwrap().extend(&buffer[..count]);
            }
        });
        Self { child, shown, seen: 0 }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.shown.lock().unwrap()).into_owned()
    }

    /// Waits for `question`, then types `answer`.
    fn answer(&mut self, question: &str, answer: &str) {
        let start = Instant::now();
        while !self.text()[self.seen..].contains(question) {
            assert!(start.elapsed() < Duration::from_secs(60), "no `{question}` in:\n{}", self.text());
            thread::sleep(Duration::from_millis(20));
        }
        self.seen += self.text()[self.seen..].find(question).unwrap() + question.len();
        // The question is printed just before the terminal stops echoing.
        thread::sleep(Duration::from_millis(300));
        writeln!(self.child.stdin.as_mut().unwrap(), "{answer}").unwrap();
    }

    /// Waits for the end and returns the exit code and everything shown.
    fn end(mut self) -> (i32, String) {
        let status = self.child.wait().unwrap();
        thread::sleep(Duration::from_millis(100));
        (status.code().unwrap_or_else(|| -status.signal().unwrap_or(0)), self.text())
    }
}

fn sandbox() -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "secrets": { "track": [".ssh/id_test", "elsewhere"] } }"#);
    sandbox.write("home/.ssh/id_test", "private");
    sandbox
}

fn init(sandbox: &Sandbox) {
    let mut terminal = Terminal::start(sandbox, "secret init");
    terminal.answer("Number, 1 to 2", "1");
    terminal.answer("New secrets passphrase:", "too short");
    terminal.answer("New secrets passphrase:", OLD);
    terminal.answer("The same again:", "something else entirely");
    terminal.answer("New secrets passphrase:", OLD);
    terminal.answer("The same again:", OLD);
    let (code, text) = terminal.end();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("at least 12 characters") && text.contains("not the same"), "{text}");
    assert!(text.contains("~/elsewhere is not on this machine"), "{text}");
    for typed in ["too short", OLD, "something else"] {
        assert!(!text.contains(typed), "typed text is shown:\n{text}");
    }
    let key = std::fs::read(sandbox.repo().join("secrets/key.age")).unwrap();
    let header = String::from_utf8_lossy(&key).lines().nth(1).unwrap().to_owned();
    assert!(header.starts_with("-> scrypt ") && header.ends_with(" 18"), "{header}");
    // For checking by hand with the `age` tool.
    if let Some(dir) = std::env::var_os("LM_TEST_KEEP") {
        for (from, to) in [("key.age", "key.age"), ("files/.ssh/id_test.age", "id_test.age")] {
            std::fs::copy(
                sandbox.repo().join("secrets").join(from),
                std::path::Path::new(&dir).join(to),
            )
            .unwrap();
        }
    }
}

fn apply(sandbox: &Sandbox, answers: &[&str]) -> String {
    std::fs::remove_file(sandbox.home().join(".ssh/id_test")).unwrap();
    std::fs::remove_file(sandbox.ctx().paths.state().join("sync.json")).unwrap();
    let mut terminal = Terminal::start(sandbox, "apply");
    for answer in answers {
        terminal.answer("Secrets passphrase (Enter to skip):", answer);
    }
    let (code, text) = terminal.end();
    assert_eq!(code, 0, "{text}");
    text
}

#[test]
fn a_typed_passphrase_from_init_to_rotate() {
    let sandbox = sandbox();
    init(&sandbox);
    let text = apply(&sandbox, &["a wrong one", OLD]);
    assert!(
        text.contains("Wrong passphrase.") && text.contains(r#""restored":[".ssh/id_test"]"#),
        "{text}"
    );
    assert_eq!(sandbox.read("home/.ssh/id_test"), "private");

    let mut terminal = Terminal::start(&sandbox, "secret passphrase");
    for _ in 0..3 {
        terminal.answer("Current secrets passphrase:", "a wrong one");
    }
    let (code, text) = terminal.end();
    assert!(code == 1 && text.contains("nothing was changed"), "{code} {text}");

    let mut terminal = Terminal::start(&sandbox, "secret passphrase");
    terminal.answer("Current secrets passphrase:", OLD);
    terminal.answer("Number, 1 to 2", "1");
    terminal.answer("New secrets passphrase:", NEW);
    terminal.answer("The same again:", NEW);
    let (code, text) = terminal.end();
    assert!(code == 0 && text.contains("history"), "{code} {text}");

    let mut terminal = Terminal::start(&sandbox, "secret rotate");
    terminal.answer("Replace the key? [y/N]", "y");
    terminal.answer("Current secrets passphrase:", NEW);
    terminal.answer("Number, 1 to 2", "1");
    terminal.answer("New secrets passphrase:", OLD);
    terminal.answer("The same again:", OLD);
    let (code, text) = terminal.end();
    assert!(code == 0 && text.contains("Git history keeps the old copies"), "{code} {text}");
    assert!(apply(&sandbox, &[OLD]).contains(r#""restored":[".ssh/id_test"]"#));
}

#[test]
fn six_suggested_words_open_the_key() {
    let sandbox = sandbox();
    let mut terminal = Terminal::start(&sandbox, "--json secret init");
    terminal.answer("Number, 1 to 2", "2");
    terminal.answer("Type them to confirm:", "something else");
    let text = terminal.text();
    let after = text.split("password manager:").nth(1).unwrap();
    let words = after.lines().map(str::trim).find(|line| !line.is_empty()).unwrap().to_owned();
    assert_eq!(words.split(' ').count(), 6, "{text}");
    terminal.answer("Type them to confirm:", &words);
    let (code, text) = terminal.end();
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.matches(&words).count(), 1, "shown once, never echoed");
    let json = &text[text.find("{\r\n").unwrap()..=text.rfind('}').unwrap()];
    let value: serde_json::Value = serde_json::from_str(json).unwrap();
    assert_eq!(value["encrypted"], serde_json::json!([".ssh/id_test"]));
    assert!(apply(&sandbox, &[&words]).contains(r#""restored":[".ssh/id_test"]"#));
}
