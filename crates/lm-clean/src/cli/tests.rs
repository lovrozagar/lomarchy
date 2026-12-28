//! The commands as typed, with their exit codes and what they change.

use lm_core::testkit::Sandbox;
use serde_json::Value;

use crate::{
    commands,
    testing::{age, machine, old},
};

const RULES: &str = r#""rules": [
    { "name": "b", "paths": ["~/b/*"], "comesBack": "rebuild" },
    { "name": "mine", "paths": ["~/mine/*"] }
]"#;

fn lm(sandbox: &Sandbox, line: &str) -> u8 {
    sandbox.lm(&commands(), &line.split(' ').collect::<Vec<_>>())
}

fn sample() -> Sandbox {
    let sandbox = machine(RULES);
    old(&sandbox, &["b/x/file", "mine/letter"]);
    sandbox
}

#[test]
fn run_deletes_only_what_goes() {
    let sandbox = sample();
    assert_eq!(lm(&sandbox, "clean run b mine --yes"), 0);
    assert!(!sandbox.exists("home/b/x") && sandbox.exists("home/mine/letter"));
}

#[test]
fn run_needs_a_yes() {
    let sandbox = sample();
    assert_eq!(lm(&sandbox, "clean run b"), 4);
    assert!(sandbox.exists("home/b/x"));
    assert_eq!(lm(&sandbox, "clean run mine"), 0, "nothing goes, so there is nothing to confirm");
}

#[test]
fn a_dry_run_changes_nothing() {
    let sandbox = sample();
    for line in ["clean run b --yes --dry-run", "clean run b --dry-run", "clean scan --dry-run"] {
        assert_eq!(lm(&sandbox, line), 0, "{line}");
    }
    assert!(sandbox.exists("home/b/x"));
    assert!(!sandbox.exists("home/.local/state/lomarchy/clean-sizes.json"));
}

#[test]
fn run_stops_at_the_target() {
    let sandbox = machine(RULES);
    for (name, size) in [("small", 50_000), ("large", 200_000), ("medium", 100_000)] {
        sandbox.write(&format!("home/b/{name}"), &"x".repeat(size));
    }
    age(&sandbox.home(), 30);
    assert_eq!(lm(&sandbox, "clean run b --yes --free 150KB"), 0);
    assert!(!sandbox.exists("home/b/large"));
    assert!(sandbox.exists("home/b/medium") && sandbox.exists("home/b/small"));
}

#[test]
fn run_fails_when_something_could_not_be_deleted() {
    let sandbox = machine("");
    old(&sandbox, &[".npm/_cacache/x"]);
    sandbox.fake("npm", "exit 1");
    assert_eq!(lm(&sandbox, "clean run npm --yes"), 1);
}

#[test]
fn without_a_terminal_clean_only_reports() {
    let sandbox = sample();
    assert_eq!(lm(&sandbox, "clean --yes"), 0);
    assert!(sandbox.exists("home/b/x"));
    assert_eq!(lm(&sandbox, "clean explore"), 4);
    assert_eq!(lm(&sandbox, "clean explore missing"), 2);
}

#[test]
fn unknown_tasks_are_refused() {
    let sandbox = sample();
    for line in ["clean nope", "clean scan nope", "clean run nope --yes"] {
        assert_eq!(lm(&sandbox, line), 2, "{line}");
    }
}

#[test]
fn keep_writes_the_config_once() {
    let sandbox = sample();
    assert_eq!(lm(&sandbox, "clean keep ~/b/x"), 0);
    assert_eq!(lm(&sandbox, "clean keep ~/b/./x/"), 0);
    assert_eq!(sandbox.ctx().config().unwrap().clean.keep, ["~/b/x"]);
    assert_eq!(lm(&sandbox, "clean run b --yes"), 0);
    assert!(sandbox.exists("home/b/x/file"), "it is kept from now on");
    let before = sandbox.read("repo/lomarchy.jsonc");
    assert_eq!(lm(&sandbox, "clean keep ~/b/none"), 2);
    assert_eq!(lm(&sandbox, "clean keep ~/mine --dry-run"), 0);
    assert_eq!(lm(&sandbox, "clean keep"), 0);
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), before);
}

#[test]
fn keep_understands_paths_as_typed_in_a_folder() {
    let mut sandbox = sample();
    let folder = sandbox.home().join("mine").display().to_string();
    sandbox.set_env("PWD", &folder);
    assert_eq!(lm(&sandbox, "clean keep letter"), 0);
    assert_eq!(lm(&sandbox, "clean keep ../b/x"), 0);
    assert_eq!(sandbox.ctx().config().unwrap().clean.keep[0], "~/mine/letter");
    assert!(sandbox.ctx().config().unwrap().clean.keep[1].ends_with("b/x"));
}

#[test]
fn scans_are_remembered_for_grown() {
    let sandbox = sample();
    assert_eq!(lm(&sandbox, "clean grown"), 0, "nothing to compare is no error");
    assert_eq!(lm(&sandbox, "clean scan b"), 0);
    sandbox.write("home/b/x/more", &"x".repeat(100_000));
    assert_eq!(lm(&sandbox, "clean scan b"), 0);
    let text = sandbox.read("home/.local/state/lomarchy/clean-sizes.json");
    let all: Value = serde_json::from_str(&text).unwrap();
    let size = |index: usize| all[index]["tasks"]["b"]["b"].as_u64().unwrap();
    assert!(size(1) >= size(0) + 100_000);
    assert_eq!(lm(&sandbox, "clean grown --since 30"), 0);
}

#[test]
fn completions_know_the_tasks() {
    let command = super::build();
    for command in [&command, command.find_subcommand("scan").unwrap()] {
        let task = command.get_arguments().find(|arg| arg.get_id() == "task").unwrap();
        let words: Vec<_> =
            task.get_possible_values().iter().map(|value| value.get_name().to_owned()).collect();
        assert_eq!(task.get_value_names().unwrap(), ["task"], "usage must stay short");
        assert!(words.len() == 26 && words.contains(&"go-modules".to_owned()), "{words:?}");
    }
}

#[test]
fn everything_has_help() {
    let mut command = super::build();
    command.build();
    let mut all = vec![&command];
    all.extend(command.get_subcommands().filter(|command| command.get_name() != "help"));
    for command in all {
        let name = command.get_name();
        assert!(command.get_about().is_some() && command.get_after_help().is_some(), "{name}");
        for arg in command.get_arguments() {
            assert!(arg.get_help().is_some(), "{name} {}", arg.get_id());
        }
    }
}
