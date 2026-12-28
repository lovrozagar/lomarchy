//! Runs the commands of this crate the way a user does: in a process of their
//! own, with or without a terminal. `save`, `apply` and `capture` are fakes.

mod create;
mod existing;
mod install;
mod repo;
mod scan;
mod sign_in;
mod update;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::OpenOptions,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use lm_apply::{ApplyOptions, Report};
use lm_core::{
    Config, Ctx, Def, Exit, Result, Section, bail, cli, state::List, testkit::Run, testkit::Sandbox,
};
use lm_sync::SaveOptions;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::{init, repo as repo_command, scan::Lists, update as update_command};

const FAKES: init::Neighbors = init::Neighbors { save, apply, capture };

fn note(ctx: &Ctx, name: &str, text: &str) {
    let file = Path::new(ctx.env("LM_TEST_CALLS").unwrap()).join(name);
    let mut file = OpenOptions::new().create(true).append(true).open(file).unwrap();
    writeln!(file, "{text}").unwrap();
}

/// Commits what is there. `LM_TEST_STOP=save` makes it fail.
fn save(ctx: &Ctx, options: &SaveOptions) -> Result<()> {
    note(ctx, "save", &format!("no_push={}", options.no_push));
    if ctx.env("LM_TEST_STOP") == Some("save") {
        bail!("the save was stopped");
    }
    let git = ctx.git()?;
    git.text(&["add", "-A"])?;
    git.text(&["commit", "-q", "-m", options.message.as_deref().unwrap_or("save")]).map(drop)
}

/// Pretends to change `LM_TEST_CHANGES` things, 2 when not set.
fn apply(ctx: &Ctx, _: &ApplyOptions) -> Result<Report> {
    let (repo, host) = (ctx.repo()?, ctx.host()?);
    let kind = if ctx.opts.dry_run { "preview" } else { "apply" };
    note(ctx, "apply", &format!("{kind} yes={} {} as {host}", ctx.opts.yes, repo.display()));
    ctx.ui.print(if ctx.opts.dry_run { "PLAN" } else { "APPLIED" });
    if ctx.env("LM_TEST_STOP") == Some(kind) {
        bail!("the {kind} was stopped");
    }
    let changed = ctx.env("LM_TEST_CHANGES").map_or(2, |text| text.parse().unwrap());
    let failed = ctx.env("LM_TEST_FAILS").map(str::to_owned).into_iter().collect();
    Ok(Report { changed, failed })
}

fn capture(_: &Ctx, _: &Config) -> Result<Lists> {
    let set = |names: &[&str]| names.iter().map(ToString::to_string).collect::<BTreeSet<_>>();
    Ok(BTreeMap::from([(List::Packages, set(&["fd", "zellij"])), (List::Theme, set(&["nord"]))]))
}

fn commands() -> Vec<Def> {
    fn run_init(ctx: &Ctx, matches: &clap::ArgMatches) -> Result<Exit> {
        init::start(ctx, &FAKES, matches)
    }
    vec![
        Def { section: Section::Setup, build: init::command, run: run_init },
        Def { section: Section::Setup, build: update_command::command, run: update_command::run },
        Def { section: Section::Setup, build: repo_command::command, run: repo_command::run },
    ]
}

/// Not a test: `lm` with the commands above, started by `lm()` and `Terminal`.
#[test]
#[ignore = "started by the other tests"]
fn child() {
    let Ok(args) = std::env::var("LM_TEST_ARGS") else { return };
    let words = std::iter::once("lm").chain(args.split('\x1f'));
    let code = match cli::app(&commands()).try_get_matches_from(words) {
        Ok(matches) => {
            let ctx = Ctx::from_env(cli::globals(&matches)).unwrap();
            cli::dispatch(&ctx, &commands(), &matches)
        }
        Err(error) => {
            eprintln!("{error}");
            2
        }
    };
    std::process::exit(code.into());
}

const CHILD: &[&str] = &["--exact", "tests::child", "--ignored", "--nocapture"];

fn program() -> PathBuf {
    std::env::current_exe().unwrap()
}

/// Runs `lm` without a terminal.
fn lm(sandbox: &mut Sandbox, args: &[&str]) -> Run {
    sandbox.set_env("LM_TEST_ARGS", &args.join("\x1f"));
    let mut run = sandbox.output(program().to_str().unwrap(), CHILD);
    // The first lines come from the test runner.
    run.stdout = run.stdout.trim_start().trim_start_matches("running 1 test\n").to_owned();
    run
}

fn json(run: &Run) -> serde_json::Value {
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}{}", run.stdout, run.stderr))
}

/// A machine that was never connected.
fn new_machine() -> Sandbox {
    let sandbox = Sandbox::new();
    std::fs::remove_dir_all(sandbox.home().join(".config")).unwrap();
    std::fs::remove_dir_all(sandbox.repo()).unwrap();
    std::fs::create_dir(sandbox.repo()).unwrap();
    sandbox
}

const DEFAULT: &str = "home/.local/share/lomarchy/config";
const MACHINE: &str = "home/.config/lomarchy/machine.json";
const CONFIG: &str = "{ \"version\": 1 }\n";

/// The real git, whatever `fake_server` does.
fn git(sandbox: &Sandbox, dir: &str, args: &[&str]) -> String {
    sandbox.ctx().cmd("/usr/bin/git").arg("-C").arg(sandbox.dir().join(dir)).args(args).text().unwrap()
}

/// A bare repo with these files in one commit, or without commits.
fn server_repo(sandbox: &Sandbox, name: &str, files: &[(&str, &str)]) -> String {
    let path = sandbox.dir().join(name);
    let text = path.display().to_string();
    git(sandbox, "", &["init", "-q", "--bare", "-b", "main", &text]);
    if !files.is_empty() {
        let work = format!("{name}-work");
        git(sandbox, "", &["clone", "-q", &text, &work]);
        push(sandbox, &work, files);
    }
    text
}

/// Another machine's commit.
fn push(sandbox: &Sandbox, work: &str, files: &[(&str, &str)]) {
    for (file, content) in files {
        sandbox.write(&format!("{work}/{file}"), content);
    }
    git(sandbox, work, &["add", "-A"]);
    git(sandbox, work, &["commit", "-q", "-m", "change"]);
    git(sandbox, work, &["push", "-q", "origin", "HEAD:main"]);
}

/// Makes git reach `prefix` in the folder `server/` of the sandbox, as long as
/// the bash condition `open` holds. Otherwise it fails with `message`.
fn fake_server(sandbox: &Sandbox, prefix: &str, open: &str, message: &str) {
    let folder = sandbox.dir().join("server");
    std::fs::create_dir_all(&folder).unwrap();
    let script = format!(
        r#"for word in "$@"; do
  case $word in ls-remote | clone | fetch | pull | push)
    if ! {{ {open}; }}; then echo "{message}" >&2; exit 128; fi
    export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0="url.{}/.insteadOf" GIT_CONFIG_VALUE_0="{prefix}"
    break ;;
  esac
done
exec /usr/bin/git "$@""#,
        folder.display()
    );
    sandbox.fake("git", &script);
}

/// `lm` in a terminal of its own.
struct Terminal {
    screen: Arc<Mutex<String>>,
    /// Up to here the output was already waited for.
    seen: usize,
    keys: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    _pty: Box<dyn MasterPty + Send>,
}

impl Terminal {
    fn start(sandbox: &Sandbox, args: &[&str]) -> Self {
        let size = PtySize { rows: 40, cols: 160, pixel_width: 0, pixel_height: 0 };
        let pair = native_pty_system().openpty(size).unwrap();
        let mut command = CommandBuilder::new(program());
        command.args(CHILD);
        command.env_clear();
        for (key, value) in sandbox.env() {
            if key != "LM_NO_TTY" {
                command.env(key, value);
            }
        }
        command.env("LM_TEST_ARGS", args.join("\x1f"));
        command.env("TERM", "xterm-256color");
        let child = pair.slave.spawn_command(command).unwrap();
        let screen = Arc::new(Mutex::new(String::new()));
        let mut output = pair.master.try_clone_reader().unwrap();
        let shared = screen.clone();
        std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            while let Ok(count @ 1..) = output.read(&mut bytes) {
                shared.lock().unwrap().push_str(&String::from_utf8_lossy(&bytes[..count]));
            }
        });
        let keys = pair.master.take_writer().unwrap();
        Self { screen, seen: 0, keys, child, _pty: pair.master }
    }

    fn text(&self) -> String {
        self.screen.lock().unwrap().replace('\r', "")
    }

    /// Waits until `text` appears after what was waited for before.
    fn expect(&mut self, text: &str) -> &mut Self {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            let screen = self.text();
            if let Some(at) = screen[self.seen..].find(text) {
                self.seen += at + text.len();
                return self;
            }
            assert!(Instant::now() < end, "never saw {text:?} in:\n{screen}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, keys: &str) -> &mut Self {
        self.keys.write_all(keys.as_bytes()).unwrap();
        self.keys.flush().unwrap();
        self
    }

    /// Waits for the end. Returns the exit code and everything shown.
    fn finish(mut self) -> (u32, String) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                std::thread::sleep(Duration::from_millis(50));
                return (status.exit_code(), self.text());
            }
            if Instant::now() > end {
                self.child.kill().unwrap();
                panic!("did not end:\n{}", self.text());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
