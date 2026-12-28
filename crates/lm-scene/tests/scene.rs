mod common;

use std::{fs, os::unix::fs::PermissionsExt};

use common::{Desktop, program, run, window, with};
use lm_core::testkit::Sandbox;
use serde_json::{Value, json};

const CONFIG: &str = r#"{
  "version": 1,
  // My scenes.
  "scenes": {
    "work": { "description": "Desk setup", "script": "scenes/work" } // keep
  }
}"#;

fn sandbox(script: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    sandbox.config(CONFIG);
    let path = sandbox.write("repo/scenes/work", script);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox
}

#[test]
fn lists_and_shows() {
    let sandbox = sandbox("#!/bin/bash\necho hi\n");
    assert_eq!(run(&sandbox, &["scene", "list"]).stdout, "work  Desk setup\n");
    let list: Value = serde_json::from_str(&run(&sandbox, &["--json", "scene", "list"]).stdout).unwrap();
    assert_eq!(list, json!([{ "name": "work", "description": "Desk setup", "script": "scenes/work" }]));
    let shown = run(&sandbox, &["scene", "show", "work"]).stdout;
    assert!(shown.contains("Desk setup") && shown.contains("scenes/work") && shown.contains("echo hi"));
    let shown: Value =
        serde_json::from_str(&run(&sandbox, &["--json", "scene", "show", "work"]).stdout).unwrap();
    assert_eq!(shown["text"], "#!/bin/bash\necho hi\n");
    sandbox.config(r#"{ "version": 1 }"#);
    assert_eq!(run(&sandbox, &["--json", "scene", "list"]).stdout, "[]\n");
    assert!(run(&sandbox, &["scene", "list"]).stdout.contains("lm scene add"));
}

#[test]
fn start_and_stop_run_the_script() {
    let sandbox = sandbox("#!/bin/bash\necho \"$1|$#|$PWD|${PATH%%:*}\"\n");
    let own = std::path::Path::new(&program()).parent().unwrap().canonicalize().unwrap();
    for word in ["start", "stop"] {
        let run = run(&sandbox, &["--quiet", "scene", word, "work"]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(run.stdout, format!("{word}|1|{}|{}\n", sandbox.repo().display(), own.display()));
    }
    let run = run(&sandbox, &["--json", "scene", "start", "work"]);
    let value: Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(value, json!({ "scene": "work", "action": "start" }));
}

#[test]
fn a_failure_is_passed_on() {
    let sandbox = sandbox("#!/bin/bash\nexit 7\n");
    let run = run(&sandbox, &["scene", "start", "work"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("work") && run.stderr.contains("exit code 7"), "{}", run.stderr);
}

#[test]
fn a_dry_run_does_not_start_it() {
    let sandbox = sandbox("#!/bin/bash\ntouch ran\n");
    let run = run(&sandbox, &["--dry-run", "scene", "start", "work"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("would run"), "{}", run.stdout);
    assert!(!sandbox.exists("repo/ran"));
}

#[test]
fn a_script_that_cannot_run_is_explained() {
    let sandbox = sandbox("#!/bin/bash\n");
    let path = sandbox.repo().join("scenes/work");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let error = run(&sandbox, &["scene", "start", "work"]);
    assert_eq!(error.code, 1);
    assert!(error.stderr.contains(&format!("chmod +x {}", path.display())), "{}", error.stderr);
    fs::remove_file(&path).unwrap();
    for word in ["start", "show", "edit"] {
        let error = run(&sandbox, &["scene", word, "work"]);
        assert_eq!(error.code, 1);
        assert!(error.stderr.contains("does not exist"), "{}", error.stderr);
        assert!(error.stderr.contains("lm scene remove work"), "{}", error.stderr);
    }
}

#[test]
fn an_unknown_scene_is_wrong_usage() {
    let sandbox = sandbox("#!/bin/bash\n");
    for word in ["start", "stop", "show", "edit", "remove"] {
        let error = run(&sandbox, &["scene", word, "wrk"]);
        assert_eq!(error.code, 2);
        assert!(error.stderr.contains("work"), "{}", error.stderr);
    }
}

#[test]
fn add_writes_a_working_script() {
    let sandbox = sandbox("#!/bin/bash\n");
    let added = run(&sandbox, &["scene", "add", "movie-night"]);
    assert_eq!(added.code, 0, "{}", added.stderr);
    let config = sandbox.read("repo/lomarchy.jsonc");
    assert!(config.contains("// My scenes.") && config.contains("// keep"), "{config}");
    let scene = &sandbox.ctx().config().unwrap().scenes["movie-night"];
    assert_eq!(scene.script, "scenes/movie-night");
    let script = sandbox.repo().join("scenes/movie-night");
    assert_eq!(script.metadata().unwrap().permissions().mode() & 0o777, 0o755);
    for word in ["start", "stop"] {
        assert_eq!(run(&sandbox, &["scene", word, "movie-night"]).code, 0);
    }
    assert_eq!(sandbox.output(&script.display().to_string(), &["other"]).code, 2);
    let hint = sandbox.read("repo/scenes/movie-night");
    assert!(hint.contains("# lm window open"), "shows how: {hint}");
}

#[test]
fn add_overwrites_nothing() {
    let sandbox = sandbox("mine");
    assert_eq!(run(&sandbox, &["scene", "add", "work"]).code, 2);
    sandbox.write("repo/scenes/loose", "mine too");
    let error = run(&sandbox, &["scene", "add", "loose"]);
    assert_eq!(error.code, 2);
    assert!(error.stderr.contains("lm config set scenes.loose.script scenes/loose"), "{}", error.stderr);
    assert_eq!(sandbox.read("repo/scenes/work"), "mine");
    assert_eq!(sandbox.read("repo/scenes/loose"), "mine too");
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), CONFIG);
}

#[test]
fn add_checks_the_name_and_respects_a_dry_run() {
    let sandbox = sandbox("#!/bin/bash\n");
    for bad in ["", "../x", "a/b", "a.b", ".x", "a b", "a;b", "é"] {
        assert_eq!(run(&sandbox, &["scene", "add", bad]).code, 2, "{bad:?}");
    }
    let dry = run(&sandbox, &["--dry-run", "scene", "add", "new"]);
    assert_eq!(dry.code, 0);
    assert!(dry.stdout.contains("scenes/new"));
    assert!(!sandbox.exists("repo/scenes/new"));
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), CONFIG);
}

#[test]
fn from_desktop_records_the_open_windows() {
    let mut at_right = window("0x2", "editor", "b", 1, 0);
    at_right["at"] = json!([900, 0]);
    let special = json!({ "id": -98, "name": "special:notes" });
    let desktop = Desktop::new(&[
        window("0x5", "mystery", "Who", 3, 9),
        at_right,
        with(window("0x4", "x", "Notes", 0, 3), "workspace", special),
        window("0x1", "it's", "a", 1, 1),
        window("0x3", "editor", "c", 2, 2),
    ]);
    desktop.desktop_entry("it's", "Name=It's $HOME\nExec=its");
    let dry = desktop.run(&["--dry-run", "scene", "add", "desk", "--from-desktop"]);
    assert!(dry.stdout.contains("lm window open Editor --workspace 1"), "{}", dry.stdout);
    let added = desktop.run(&["scene", "add", "desk", "--from-desktop"]);
    assert_eq!(added.code, 0, "{}", added.stderr);
    assert!(added.stderr.contains("mystery") && added.stderr.contains("Who"), "{}", added.stderr);
    let script = desktop.sandbox.read("repo/scenes/desk");
    let lines: Vec<_> =
        script.lines().map(str::trim).filter(|line| line.starts_with("lm window")).collect();
    assert_eq!(
        lines,
        [
            r"lm window open Notes --workspace special:notes",
            r"lm window open 'It'\''s $HOME' --workspace 1",
            r"lm window open Editor --workspace 1",
            r"lm window open Editor --workspace 2 --running new",
        ]
    );
    let check = desktop.sandbox.repo().join("scenes/desk").display().to_string();
    assert_eq!(desktop.sandbox.output("bash", &["-n", &check]).code, 0);
}

#[test]
fn edit_opens_the_editor() {
    let mut sandbox = sandbox("#!/bin/bash\n");
    sandbox.fake("example-editor", "chmod -x \"$2\"");
    sandbox.set_env("EDITOR", "example-editor --wait");
    let edited = run(&sandbox, &["scene", "edit", "work"]);
    assert_eq!(edited.code, 0);
    let path = sandbox.repo().join("scenes/work").display().to_string();
    assert_eq!(sandbox.calls("example-editor"), [format!("--wait {path}")]);
    assert!(edited.stderr.contains("chmod +x"), "{}", edited.stderr);
    sandbox.fake("example-editor", "exit 3");
    assert_eq!(run(&sandbox, &["scene", "edit", "work"]).code, 1);
}

#[test]
fn remove_asks_and_deletes() {
    let sandbox = sandbox("#!/bin/bash\n");
    let asked = run(&sandbox, &["scene", "remove", "work"]);
    assert_eq!(asked.code, 4);
    assert!(asked.stdout.contains("scenes/work"), "shows what goes: {}", asked.stdout);
    assert_eq!(run(&sandbox, &["--dry-run", "scene", "remove", "work"]).code, 0);
    assert!(sandbox.exists("repo/scenes/work"));

    let typed = |answer: &str| {
        let line = format!(
            "echo {answer} | env -u LM_NO_TTY script -qec '{} scene remove work' /dev/null",
            program()
        );
        sandbox.output("bash", &["-c", &line])
    };
    assert_eq!(typed("n").code, 0);
    assert!(sandbox.exists("repo/scenes/work"));
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), CONFIG);

    assert_eq!(typed("y").code, 0);
    assert!(!sandbox.exists("repo/scenes/work"));
    assert!(sandbox.ctx().config().unwrap().scenes.is_empty());
    assert!(sandbox.read("repo/lomarchy.jsonc").contains("// My scenes."));
}

#[test]
fn remove_keeps_scripts_that_are_outside_shared_or_gone() {
    let sandbox = sandbox("#!/bin/bash\n");
    let outside = sandbox.write("elsewhere/script", "keep");
    std::os::unix::fs::symlink(outside.parent().unwrap(), sandbox.repo().join("linked")).unwrap();
    std::os::unix::fs::symlink(&outside, sandbox.repo().join("link")).unwrap();
    sandbox.config(
        r#"{ "version": 1, "scenes": {
          "a": { "script": "scenes/work" }, "b": { "script": "scenes/work" },
          "out": { "script": "linked/script" }, "link": { "script": "link" },
          "gone": { "script": "scenes/gone" }, "dir": { "script": "scenes" }
        } }"#,
    );
    let remove = |name: &str| run(&sandbox, &["--yes", "scene", "remove", name]);
    assert_eq!(remove("a").code, 0);
    assert!(sandbox.exists("repo/scenes/work"), "b still uses it");
    assert_eq!(remove("dir").code, 0);
    assert_eq!(remove("b").code, 0);
    assert!(!sandbox.exists("repo/scenes/work"));
    assert_eq!(remove("out").code, 0);
    assert_eq!(remove("link").code, 0);
    assert!(!sandbox.exists("repo/link"), "the link itself is in the repo");
    assert_eq!(sandbox.read("elsewhere/script"), "keep");
    assert_eq!(remove("gone").code, 0);
    assert!(sandbox.ctx().config().unwrap().scenes.is_empty());
}

#[test]
fn a_name_the_config_editor_cannot_reach_is_explained() {
    let sandbox = sandbox("#!/bin/bash\n");
    sandbox.config(r#"{ "version": 1, "scenes": { "a.b": { "script": "scenes/work" } } }"#);
    let error = run(&sandbox, &["--yes", "scene", "remove", "a.b"]);
    assert_eq!(error.code, 1);
    assert!(error.stderr.contains("lomarchy.jsonc"), "{}", error.stderr);
    assert!(sandbox.exists("repo/scenes/work"));
}

/// The way a real scene uses the commands: `lm` is found on `PATH`.
#[test]
fn a_scene_can_call_lm() {
    let desktop = Desktop::new(&[window("0x1", "editor", "a", 2, 0)]);
    let name = std::path::Path::new(&program()).file_name().unwrap().to_str().unwrap().to_owned();
    let script = format!("#!/bin/bash\nset -euo pipefail\n{name} window open Editor --workspace 3\n");
    let path = desktop.sandbox.write("repo/scenes/work", &script);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    let config = r#"{ "version": 1, "windows": { "appsFile": ".config/apps.json" },
      "scenes": { "work": { "script": "scenes/work" } } }"#;
    desktop.sandbox.config(config);
    let run = desktop.run(&["scene", "start", "work"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(desktop.dispatched(), [common::moved("0x1", "3")]);
}

#[test]
fn every_command_is_described() {
    fn check(command: &clap::Command) {
        assert!(command.get_about().is_some(), "{}", command.get_name());
        for arg in command.get_arguments() {
            assert!(arg.get_help().is_some(), "{} {}", command.get_name(), arg.get_id());
        }
        if !command.has_subcommands() {
            assert!(command.get_after_help().is_some(), "{}", command.get_name());
        }
        command.get_subcommands().for_each(check);
    }
    let defs = lm_scene::commands();
    assert_eq!(defs.iter().map(|def| def.name()).collect::<Vec<_>>(), ["scene", "window"]);
    for def in defs {
        (def.build)().debug_assert();
        check(&(def.build)());
    }
}
