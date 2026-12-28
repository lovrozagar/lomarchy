//! Shared by the tests: programs that remember what they did, and a way to run
//! a command in a process of its own, with or without a terminal.
#![allow(dead_code)]

use std::{
    io::Write,
    process::{Command, Stdio},
};

use lm_core::{
    Ctx, Side, cli,
    testkit::{Run, Sandbox},
    tracked,
};

/// pacman or an AUR helper that installs into a text file. A name in `broken`
/// fails the whole command. `needs/<name>` holds who depends on it.
const PACMAN: &str = r#"state="$LM_TEST_CALLS/.."; touch "$state/installed" "$state/broken"
has() { grep -qxF -- "$1" "$state/installed"; }
action=$1; shift
names=(); for word; do [[ $word == -* ]] || names+=("$word"); done
case $action in
  -T) code=0; for name in "${names[@]}"; do has "$name" || { echo "$name"; code=127; }; done; exit $code ;;
  -Qq) if ((${#names[@]})); then has "${names[0]}"; else cat "$state/installed"; fi ;;
  -Qi) for name in "${names[@]}"; do
      printf 'Name            : %s\nRequired By     : %s\nOptional For    : None\n\n' "$name" \
        "$(cat "$state/needs/$name" 2>/dev/null || echo None)"
    done ;;
  -Si) ! grep -qxF -- "${names[0]}" "$state/only-aur" 2>/dev/null ;;
  -S) for name in "${names[@]}"; do
      if grep -qxF -- "$name" "$state/broken"; then echo "error: target not found: $name" >&2; exit 1; fi
    done
    printf '%s\n' "${names[@]}" >>"$state/installed" ;;
  -Rns) for name in "${names[@]}"; do
      grep -vxF -- "$name" "$state/installed" >"$state/left"; mv "$state/left" "$state/installed"
    done ;;
esac"#;

const SYSTEMCTL: &str = r#"state="$LM_TEST_CALLS/.."; touch "$state/enabled" "$state/broken"
case $1 in
  is-enabled) if grep -qxF -- "$3" "$state/enabled"; then echo enabled; else echo disabled; exit 1; fi ;;
  enable) shift 3
    for unit; do grep -qxF -- "$unit" "$state/broken" && { echo "Unit $unit not found" >&2; exit 1; }; done
    printf '%s\n' "$@" >>"$state/enabled" ;;
esac"#;

pub fn sandbox(config: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.config(config);
    for name in ["pacman", "yay", "paru"] {
        sandbox.fake(name, PACMAN);
    }
    sandbox.fake("systemctl", SYSTEMCTL);
    sandbox
}

pub fn apply(sandbox: &Sandbox, args: &[&str]) -> u8 {
    let args: Vec<_> = ["apply", "--yes"].iter().chain(args).copied().collect();
    sandbox.lm(&lm_apply::commands(), &args)
}

/// Records both sides as synced now.
pub fn synced(sandbox: &Sandbox) {
    let ctx = sandbox.ctx();
    let mut record = ctx.record().unwrap();
    for entry in tracked::entries(&ctx, &ctx.config().unwrap(), &record).unwrap() {
        assert_eq!(entry.side, Side::Same, "{}", entry.key);
        record.settle(&entry.key, entry.here_print.as_ref(), entry.repo_print.as_ref());
    }
    record.write().unwrap();
}

/// Names of the backups made so far.
pub fn backups(sandbox: &Sandbox) -> Vec<String> {
    let dir = sandbox.home().join(".local/state/lomarchy/backup");
    let Ok(children) = std::fs::read_dir(dir) else { return vec![] };
    let mut names: Vec<_> =
        children.map(|child| child.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    names
}

const ARGS: &str = "LM_CHILD_ARGS";

/// The body of the test named `child` in each test file. It is the `lm` program
/// with only the commands of this crate, when `run` or `typed` starts it.
pub fn child() {
    let Ok(args) = std::env::var(ARGS) else { return };
    let defs = lm_apply::commands();
    let words = std::iter::once("lm").chain(args.split('\x1f'));
    let matches = cli::app(&defs).get_matches_from(words);
    println!("---");
    let ctx = Ctx::from_env(cli::globals(&matches)).unwrap();
    std::process::exit(cli::dispatch(&ctx, &defs, &matches).into());
}

fn command_line(args: &[&str]) -> Vec<String> {
    let program = std::env::current_exe().unwrap().display().to_string();
    let args = format!("{ARGS}={}", args.join("\x1f"));
    [&args, &program, "--exact", "child", "--nocapture"].map(String::from).into()
}

fn after_header(mut run: Run) -> Run {
    if let Some((_, rest)) = run.stdout.split_once("---\n") {
        run.stdout = rest.to_owned();
    }
    run
}

/// Runs a command without a terminal and returns its output.
pub fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    let line = command_line(args);
    after_header(sandbox.output("env", &line.iter().map(String::as_str).collect::<Vec<_>>()))
}

/// Runs a command on a terminal where someone types `input`. Everything shown
/// ends up in `stdout`.
pub fn typed(sandbox: &Sandbox, args: &[&str], input: &str) -> Run {
    let words: Vec<_> = command_line(args).iter().map(|word| format!("'{word}'")).collect();
    let line = format!("env -u LM_NO_TTY {}", words.join(" "));
    let mut child = Command::new("script")
        .args(["-qec", &line, "/dev/null"])
        .env_clear()
        .envs(sandbox.env())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    after_header(Run {
        code: output.status.code().unwrap_or(255) as u8,
        stdout: String::from_utf8_lossy(&output.stdout).replace('\r', ""),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}
