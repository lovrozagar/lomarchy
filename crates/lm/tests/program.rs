//! The real program with user commands.

use std::os::unix::fs::PermissionsExt;

use lm_core::testkit::{Run, Sandbox};

fn lm(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.output(env!("CARGO_BIN_EXE_lm"), args)
}

/// Writes an executable script to `~/.local/bin`.
fn script(sandbox: &Sandbox, name: &str, text: &str) {
    let path = sandbox.write(&format!("home/.local/bin/{name}"), text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A script that prints each argument in brackets and ends with 7.
fn lights(sandbox: &Sandbox) {
    let text = "#!/bin/bash\n\
                # lm: lights set | set --now | <room> <level> | Set the lights in a room\n\
                # lm: lights | | [room] | Show the lights\n\
                touch ~/ran\nprintf '[%s]' \"$@\"\nexit 7\n";
    script(sandbox, "my-lights", text);
}

#[test]
fn arguments_and_exit_code_pass_through() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    let run = lm(&sandbox, &["lights", "set", "a b", "--json", "-n", "--repo", "--", "--help", ""]);
    assert_eq!(run.stdout, "[set][--now][a b][--json][-n][--repo][--][--help][]");
    assert_eq!((run.code, run.stderr.as_str()), (7, ""));
    let run = lm(&sandbox, &["lights", "desk", "-y"]);
    assert_eq!(run.stdout, "[desk][-y]");
}

#[test]
fn options_before_the_command_belong_to_lm() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    let run = lm(&sandbox, &["--dry-run", "lights", "set", "x"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("would run: ") && run.stdout.contains("my-lights set --now x"));
    assert!(!sandbox.exists("home/ran"));
    let run = lm(&sandbox, &["--json", "lights", "set", "x"]);
    assert_eq!(run.stdout, "[set][--now][x]", "the script's output stays on stdout");
    let run = lm(&sandbox, &["--host", "other", "config", "path", "--json"]);
    assert_eq!((run.code, run.stdout.trim()), (0, format!("{:?}", sandbox.repo()).as_str()));
}

#[test]
fn help_never_runs_a_script() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    let page = lm(&sandbox, &["help", "lights", "set"]);
    assert!(
        page.stdout.starts_with("Set the lights in a room\n\nUsage: lm lights set <room> <level>\n")
    );
    for args in [
        &["lights", "set", "--help"][..],
        &["lights", "set", "-h"],
        &["lights", "set", "desk", "--help"],
        &["--help", "lights", "set"],
        &["help", "lights", "set", "desk"],
    ] {
        let run = lm(&sandbox, args);
        assert_eq!((run.code, &run.stdout), (0, &page.stdout), "{args:?}");
    }
    assert_eq!(lm(&sandbox, &["lights", "--help"]).stdout, lm(&sandbox, &["help", "lights"]).stdout);
    assert!(!sandbox.exists("home/ran"));
}

#[test]
fn every_way_to_the_overview() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    let overview = lm(&sandbox, &[]);
    assert_eq!(overview.code, 0);
    assert!(overview.stdout.contains("\nYour commands:\n  lights "));
    let last = overview.stdout.trim_end().lines().last().unwrap();
    assert!(last.contains("lm <group> --help") && last.contains("lm commands"));
    for args in [&["--help"][..], &["-h"], &["help"], &["--no-color"]] {
        assert_eq!(lm(&sandbox, args).stdout, overview.stdout, "{args:?}");
    }
    let json: serde_json::Value = serde_json::from_str(&lm(&sandbox, &["--json"]).stdout).unwrap();
    assert_eq!(json["help"], overview.stdout.trim_end());
}

#[test]
fn built_in_help_works_every_way() {
    let sandbox = Sandbox::new();
    let page = lm(&sandbox, &["config", "set", "--help"]);
    assert_eq!(page.code, 0);
    insta::assert_snapshot!("config_set", page.stdout);
    for args in
        [&["help", "config", "set"][..], &["config", "set", "-h"], &["config", "set", "a", "--help"]]
    {
        assert_eq!(lm(&sandbox, args).stdout, page.stdout, "{args:?}");
    }
    let group = lm(&sandbox, &["config", "--help"]);
    insta::assert_snapshot!("config", group.stdout);
    let bare = lm(&sandbox, &["config"]);
    assert_eq!((bare.code, bare.stderr.trim()), (2, group.stdout.trim()));
}

#[test]
fn help_survives_a_broken_machine() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    sandbox.config("{ nonsense");
    for args in [&["--help"][..], &["config", "--help"], &["lights", "--help"], &["commands"]] {
        let run = lm(&sandbox, args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stderr);
    }
    // Scripts wait until the config is fixed.
    let run = lm(&sandbox, &["lights", "set", "x"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("lomarchy.jsonc:1:"), "{}", run.stderr);
    sandbox.write("home/.config/lomarchy/machine.json", "broken");
    assert_eq!(lm(&sandbox, &["--help"]).code, 0);
    std::fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
    assert_eq!(lm(&sandbox, &["--help"]).code, 0);
    assert_eq!(lm(&sandbox, &["lights", "x"]).code, 7, "a machine without a repo has commands too");
}

#[test]
fn wrong_commands_exit_with_2() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    script(&sandbox, "net", "# lm: net up | | | Connect\n");
    for (args, hint) in [
        (&["cofnig"][..], "Did you mean `lm config`?"),
        (&["config", "sett", "a"], "Did you mean `lm config set`?"),
        (&["config", "--quiet", "lst"], "Did you mean `lm config list`?"),
        (&["config", "zzz"], "Valid names: list, get, set, edit, check, schema, path"),
        (&["help", "cofnig"], "Did you mean `lm config`?"),
        (&["net", "upp"], "Did you mean `lm net up`?"),
        (&["net", "upp", "--help"], "Did you mean `lm net up`?"),
        (&["net"], "Usage: lm net <command>"),
        (&["config", "get"], "<key>"),
        (&["--bogus"], "--bogus"),
        (&["config", "path", "--bogus"], "--bogus"),
        (&["completions", "tcsh"], "bash, fish, zsh"),
    ] {
        let run = lm(&sandbox, args);
        assert_eq!(run.code, 2, "{args:?}");
        assert!(run.stderr.contains(hint), "{args:?}: {}", run.stderr);
        assert_eq!(run.stdout, "", "{args:?}");
    }
}

#[test]
fn built_in_names_win() {
    let sandbox = Sandbox::new();
    script(
        &sandbox,
        "x",
        "#!/bin/bash\n# lm: config path | | | Mine\n# lm: help | | | Mine\necho mine\n",
    );
    assert_eq!(lm(&sandbox, &["config", "path"]).stdout.trim(), sandbox.repo().display().to_string());
    assert!(!lm(&sandbox, &["commands"]).stdout.contains("Mine"));
    assert!(!lm(&sandbox, &["help"]).stdout.contains("mine"));
}

#[test]
fn a_script_that_cannot_run_says_why() {
    let sandbox = Sandbox::new();
    sandbox.write("home/.local/bin/x", "#!/bin/bash\n# lm: x | | | Mine\n");
    let run = lm(&sandbox, &["x"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("chmod +x ~/.local/bin/x"), "{}", run.stderr);
}

#[test]
fn version() {
    let sandbox = Sandbox::new();
    let version = format!("lm {}\n", env!("CARGO_PKG_VERSION"));
    for args in [&["--version"][..], &["-V"], &["config", "--version"]] {
        let run = lm(&sandbox, args);
        assert_eq!((run.code, &run.stdout), (0, &version), "{args:?}");
    }
}

#[test]
fn commands_lists_everything() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    let text = lm(&sandbox, &["commands"]).stdout;
    assert!(text.lines().any(|line| line.starts_with("lm config set <key> <value>  ")), "{text}");
    assert!(text.lines().any(|line| line.starts_with("lm lights set <room> <level>  ")));
    let json: Vec<serde_json::Value> =
        serde_json::from_str(&lm(&sandbox, &["commands", "--json"]).stdout).unwrap();
    assert_eq!(json.len(), text.lines().count());
    let user = json.iter().find(|entry| entry["command"] == "lights set").unwrap();
    assert_eq!((&user["source"], &user["script"]), (&"user".into(), &"~/.local/bin/my-lights".into()));
    assert_eq!(user["args"][0]["name"], "room");
    assert!(json.iter().any(|entry| entry["source"] == "builtin" && entry["script"].is_null()));
}

#[test]
fn completions_do_not_run_scripts() {
    let sandbox = Sandbox::new();
    lights(&sandbox);
    for shell in ["bash", "fish", "zsh"] {
        let run = lm(&sandbox, &["completions", shell]);
        assert_eq!(run.code, 0);
        assert!(run.stdout.contains("lights") && run.stdout.contains("schema"), "{shell}");
    }
    assert!(!sandbox.exists("home/ran"));
}
