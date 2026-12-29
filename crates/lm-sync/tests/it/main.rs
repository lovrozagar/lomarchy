//! Every command of this crate, run on a throwaway machine.

mod capture;
mod git;
mod help;
mod save;
mod scan;
mod status;
mod timer;
mod track;

use std::process::{Command, Stdio};

use lm_core::testkit::{Run, Sandbox};
use lm_sync::commands;

const CHILD: &str = "LM_TEST_CHILD";
const START: &str = "\u{2}start\n";

/// Runs a command in a child process, to see what it prints.
fn output(sandbox: &Sandbox, args: &[&str]) -> Run {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child", "--nocapture", "--test-threads=1"])
        .env_clear()
        .envs(sandbox.env())
        .env(CHILD, args.join("\u{1f}"))
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let (_, stdout) = stdout.split_once(START).expect("the child started");
    Run {
        code: output.status.code().unwrap() as u8,
        stdout: stdout.to_owned(),
        stderr: String::from_utf8(output.stderr).unwrap(),
    }
}

/// The child of `output`. As an ordinary test it does nothing.
#[test]
fn child() {
    let Ok(args) = std::env::var(CHILD) else { return };
    print!("{START}");
    let words = std::iter::once("lm").chain(args.split('\u{1f}'));
    let defs = commands();
    let matches = lm_core::cli::app(&defs).try_get_matches_from(words).unwrap_or_else(|e| e.exit());
    let ctx = lm_core::Ctx::from_env(lm_core::cli::globals(&matches)).unwrap();
    std::process::exit(lm_core::cli::dispatch(&ctx, &defs, &matches).into());
}

fn json(sandbox: &Sandbox, args: &[&str]) -> serde_json::Value {
    let run = output(sandbox, &[&["--json"], args].concat());
    serde_json::from_str(&run.stdout).unwrap_or_else(|_| panic!("{}\n{}", run.stdout, run.stderr))
}

fn lm(sandbox: &Sandbox, args: &[&str]) -> u8 {
    sandbox.lm(&commands(), args)
}

/// Saves without a server and expects it to work.
fn save(sandbox: &Sandbox) {
    let run = output(sandbox, &["save"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
}

fn track(sandbox: &Sandbox, paths: &str) {
    sandbox.config(&format!(r#"{{ "version": 1, "files": {{ "track": [{paths}] }} }}"#));
}

/// Names in the last commit.
fn committed(sandbox: &Sandbox) -> Vec<String> {
    let names = sandbox.git(&["-c", "core.quotePath=false", "ls-tree", "-r", "--name-only", "HEAD"]);
    names.lines().map(str::to_owned).collect()
}

fn remove(sandbox: &Sandbox, path: &str) {
    let path = sandbox.dir().join(path);
    if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }.unwrap();
}

/// A second machine's clone of the remote, which changes a file and pushes.
fn push_elsewhere(sandbox: &Sandbox, path: &str, text: &str) {
    let dir = sandbox.dir().join("elsewhere");
    let name = dir.display().to_string();
    if !dir.exists() {
        let remote = sandbox.dir().join("remote.git").display().to_string();
        sandbox.git(&["clone", "-q", &remote, &name]);
    }
    let run = |args: &[&str]| sandbox.ctx().git_at(&dir).text(args).unwrap();
    run(&["pull", "-q", "--rebase"]);
    sandbox.write(&format!("elsewhere/{path}"), text);
    run(&["add", "-A"]);
    run(&["commit", "-qm", "elsewhere"]);
    run(&["push", "-q"]);
}

/// A `pacman` with these packages, and Omarchy's own `base`.
fn packages(sandbox: &Sandbox, native: &str, foreign: &str) {
    sandbox.write("omarchy/install/omarchy-base.packages", "# Omarchy\nbase # comment\n\nshell\n");
    sandbox.fake(
        "pacman",
        &format!(
            r#"case "$1" in
  -Qqen) printf '%s\n' {native} ;;
  -Qqem) if [[ -z "{foreign}" ]]; then exit 1; fi; printf '%s\n' {foreign} ;;
  -T) shift; printf '%s\n' "$@" | grep -vxFf <(printf '%s\n' {native} {foreign}) && exit 127; exit 0 ;;
esac"#
        ),
    );
}
