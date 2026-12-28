//! `lm doctor`

use std::os::unix::fs::{PermissionsExt, symlink};

use lm_core::testkit::{Run, Sandbox};
use serde_json::Value;

fn lm(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.output(env!("CARGO_BIN_EXE_lm"), args)
}

/// A machine with nothing wrong: `lm` installed, on PATH, and pushed.
fn healthy() -> Sandbox {
    let mut sandbox = Sandbox::new();
    install(&sandbox, "home/.local/bin/lm", "#!/bin/bash\n");
    let path = format!("{}:{}", sandbox.home().join(".local/bin").display(), sandbox.env()["PATH"]);
    sandbox.set_env("PATH", &path);
    sandbox.add_remote();
    sandbox
}

fn install(sandbox: &Sandbox, path: &str, text: &str) {
    let path = sandbox.write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The check named `name`, after making sure text, JSON and exit code agree.
fn check(sandbox: &Sandbox, name: &str) -> Value {
    let run = lm(sandbox, &["doctor", "--json"]);
    let value: Value = serde_json::from_str(&run.stdout).unwrap_or_else(|_| panic!("{}", run.stderr));
    let checks = value["checks"].as_array().unwrap();
    let bad = checks.iter().filter(|check| check["ok"] == false).count();
    assert_eq!(run.code, if bad > 0 { 3 } else { 0 });
    let text = lm(sandbox, &["doctor"]);
    assert_eq!(text.code, run.code);
    assert_eq!(text.stdout.lines().filter(|line| line.contains("Fix: ")).count(), bad);
    assert_eq!(text.stdout.lines().count(), checks.len() + bad, "one line per check:\n{}", text.stdout);
    checks.iter().find(|check| check["name"] == name).unwrap_or_else(|| panic!("no {name}")).clone()
}

#[track_caller]
fn problem(sandbox: &Sandbox, name: &str, detail: &str, fix: &str) {
    let check = check(sandbox, name);
    assert_eq!(check["ok"], false, "{check}");
    assert!(check["detail"].as_str().unwrap().contains(detail), "{check}");
    assert!(check["fix"].as_str().unwrap().contains(fix), "{check}");
}

#[test]
fn a_healthy_machine() {
    let sandbox = healthy();
    let run = lm(&sandbox, &["doctor"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    insta::assert_snapshot!(
        "healthy",
        run.stdout.replace(&sandbox.dir().display().to_string(), "<dir>")
    );
}

#[test]
fn missing_programs_and_only_the_ones_in_use() {
    let sandbox = healthy();
    for name in ["omarchy", "yay", "flatpak"] {
        sandbox.without(name);
    }
    let mut sandbox = sandbox;
    // Only the fakes, bash, git and what the check itself runs.
    for name in ["bash", "git", "timeout"] {
        symlink(format!("/usr/bin/{name}"), sandbox.dir().join("bin").join(name)).unwrap();
    }
    let path = format!(
        "{}:{}",
        sandbox.home().join(".local/bin").display(),
        sandbox.dir().join("bin").display()
    );
    sandbox.set_env("PATH", &path);
    let found = check(&sandbox, "programs");
    assert_eq!(found["detail"], "not installed: omarchy");
    sandbox.write("repo/state/aur.txt", "x\n");
    sandbox.write("repo/state/flatpaks.txt", "x\n");
    problem(&sandbox, "programs", "omarchy, yay, flatpak", "omarchy pkg add omarchy yay flatpak");
    sandbox.config(
        r#"{ "version": 1, "capture": { "flatpaks": false }, "packages": { "aurHelper": "paru" } }"#,
    );
    assert_eq!(check(&sandbox, "programs")["detail"], "not installed: omarchy");
}

#[test]
fn the_binary_must_be_the_one_on_path() {
    let sandbox = healthy();
    std::fs::remove_file(sandbox.home().join(".local/bin/lm")).unwrap();
    problem(&sandbox, "lm", "missing", "install line");
    install(&sandbox, "home/.local/bin/lm", "");
    let mut sandbox = sandbox;
    let path = sandbox.env()["PATH"].clone();
    install(&sandbox, "early/lm", "");
    sandbox.set_env("PATH", &format!("{}:{path}", sandbox.dir().join("early").display()));
    problem(&sandbox, "lm", "early/lm runs instead", "first on PATH");
    sandbox.set_env("PATH", &format!("{}:/usr/bin", sandbox.dir().join("bin").display()));
    problem(&sandbox, "lm", "not on PATH", "add ~/.local/bin");
}

#[test]
fn the_config_must_be_valid_and_connected() {
    let sandbox = healthy();
    sandbox.config("{\n  \"version\": 1,\n  \"nope\": 2\n}");
    problem(&sandbox, "config", "lomarchy.jsonc:3:", "lm config edit");
    sandbox.config(r#"{ "version": 1, "files": { "track": [".a", ".b", ".c", ".d", ".e"] } }"#);
    problem(&sandbox, "config", "and 2 more", "lm config check");
    std::fs::remove_file(sandbox.repo().join("lomarchy.jsonc")).unwrap();
    problem(&sandbox, "config", "cannot read", "lm config edit");
    std::fs::remove_dir_all(sandbox.repo()).unwrap();
    problem(&sandbox, "config", "does not exist", "lm init");
    std::fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
    problem(&sandbox, "config", "no config repo is connected", "lm init");
    sandbox.write("home/.config/lomarchy/machine.json", "broken");
    problem(&sandbox, "config", "machine.json is damaged", "lm init");
}

#[test]
fn the_upstream_must_answer() {
    let sandbox = Sandbox::new();
    assert_eq!(check(&sandbox, "repo")["detail"], "no upstream; saves stay on this machine");
    let bare = sandbox.add_remote();
    assert_eq!(check(&sandbox, "repo")["detail"], "the upstream answers");
    std::fs::remove_dir_all(bare).unwrap();
    problem(&sandbox, "repo", "cannot reach the upstream: fatal:", "lm repo show");
    std::fs::remove_dir_all(sandbox.repo().join(".git")).unwrap();
    problem(&sandbox, "repo", "is not a git repo", "lm init");
}

#[test]
fn a_silent_server_does_not_hold_it() {
    let sandbox = Sandbox::new();
    sandbox.add_remote();
    sandbox.git(&["remote", "set-url", "origin", "ssh://example.com/x.git"]);
    sandbox.fake("ssh", "exec sleep 60");
    sandbox.fake("timeout", "[[ $1 == 20 ]] && shift && exec /usr/bin/timeout 1 \"$@\"");
    let start = std::time::Instant::now();
    problem(&sandbox, "repo", "does not answer", "network");
    assert!(start.elapsed().as_secs() < 20);
    assert!(sandbox.calls("ssh")[0].contains("BatchMode=yes"));
}

#[test]
fn broken_links_among_tracked_files() {
    let sandbox = healthy();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": [".config/app", ".link"], "ignore": ["*.lock"] } }"#,
    );
    sandbox.write("home/.config/app/file", "");
    let link = |to: &str, at: &str| symlink(to, sandbox.home().join(at)).unwrap();
    link("file", ".config/app/good");
    link("gone", ".config/app/x.lock");
    link("file", ".link-untracked");
    link(".config/app/file", ".link");
    assert_eq!(check(&sandbox, "links")["ok"], true);
    link("gone", ".config/app/bad");
    problem(&sandbox, "links", "broken: ~/.config/app/bad", "remove");
}

#[test]
fn clashing_and_wrong_user_commands() {
    let sandbox = healthy();
    install(&sandbox, "home/.local/bin/a", "# lm: tool | | | One\n");
    assert_eq!(check(&sandbox, "commands")["detail"], "1 of your own");
    install(&sandbox, "home/.local/bin/b", "# lm: tool | | | Two\n");
    problem(&sandbox, "commands", "~/.local/bin/a:1 already has it", "rename");
    install(&sandbox, "home/.local/bin/b", "# lm: config list | | | Two\n");
    problem(&sandbox, "commands", "`config` is built in", "rename");
    install(&sandbox, "home/.local/bin/b", "# lm: other\n");
    problem(&sandbox, "commands", "four parts", "correct the line");
    std::fs::remove_file(sandbox.home().join(".local/bin/b")).unwrap();
    sandbox.write("home/.local/bin/c", "# lm: c | | | Three\n# lm: d | | | Four\n");
    problem(&sandbox, "commands", "~/.local/bin/c is not executable", "chmod +x");
    assert_eq!(check(&sandbox, "commands")["fix"], "run chmod +x on the script", "only what helps");
    sandbox.config(r#"{ "version": 1, "commands": { "paths": ["~/.local/bin", "~/nowhere"] } }"#);
    problem(&sandbox, "commands", "~/nowhere is not a folder", "commands.paths");
}
