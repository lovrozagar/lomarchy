//! System files, reloads, units and patches.

mod support;

use std::{fs, os::unix::fs::PermissionsExt};

use lm_apply::PatchState;
use lm_core::testkit::Sandbox;
use support::{apply, run, sandbox, synced, typed};

#[test]
fn child() {
    support::child();
}

fn executable(sandbox: &Sandbox, path: &str, text: &str) {
    let path = sandbox.write(path, text);
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn only_the_needed_reloads_run() {
    let all = [
        "/etc/systemd/system/x.service",
        "/etc/udev/rules.d/1.rules",
        "/etc/sysctl.d/x.conf",
        "/etc/modules-load.d/m.conf",
    ];
    let expected: [&[(&str, &str)]; 4] = [
        &[("systemctl", "daemon-reload")],
        &[("udevadm", "control --reload"), ("udevadm", "trigger")],
        &[("sysctl", "--quiet --system")],
        &[("modprobe", "-a one two")],
    ];
    for (path, expected) in all.iter().zip(expected) {
        let sandbox = sandbox(&format!(
            r#"{{ "version": 1, "system": {{ "track": ["{path}", "/etc/plain"] }} }}"#
        ));
        sandbox.write("repo/system/etc/plain", "1");
        assert_eq!(apply(&sandbox, &[]), 0);
        sandbox.write(&format!("repo/system{path}"), "# comment\n; other\n\none\ntwo\n");
        assert_eq!(apply(&sandbox, &[]), 0);
        let mut found = vec![];
        for program in ["systemctl", "udevadm", "sysctl", "modprobe"] {
            found.extend(sandbox.calls(program).into_iter().map(|call| (program, call)));
        }
        found.retain(|(_, call)| !call.contains("is-enabled"));
        let found: Vec<_> = found.iter().map(|(program, call)| (*program, call.as_str())).collect();
        assert_eq!(found, expected);
        assert_eq!(run(&sandbox, &["apply"]).code, 0, "the second apply asks nothing");
    }
}

#[test]
fn installs_links_deletes_and_modes() {
    let sandbox = sandbox(
        r#"{ "version": 1, "system": { "track": ["/etc/a b", "/etc/link", "/usr/local/bin/tool", "/etc/gone"] } }"#,
    );
    let old = sandbox.write("root/etc/a b", "old");
    fs::set_permissions(&old, fs::Permissions::from_mode(0o440)).unwrap();
    sandbox.write("root/etc/gone", "1");
    sandbox.write("repo/system/etc/gone", "1");
    sandbox.write("repo/system/etc/a b", "old");
    synced(&sandbox);
    fs::remove_file(sandbox.repo().join("system/etc/gone")).unwrap();
    sandbox.write("repo/system/etc/a b", "new");
    std::os::unix::fs::symlink("a b", sandbox.repo().join("system/etc/link")).unwrap();
    executable(&sandbox, "repo/system/usr/local/bin/tool", "x");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("root/etc/a b"), "new");
    assert_eq!(old.metadata().unwrap().permissions().mode() & 0o777, 0o440);
    assert!(sandbox.root().join("etc/link").is_symlink() && !sandbox.exists("root/etc/gone"));
    let tool = sandbox.root().join("usr/local/bin/tool");
    assert_eq!(tool.metadata().unwrap().permissions().mode() & 0o777, 0o755);
    assert!(sandbox.calls("sudo").iter().all(|call| {
        ["install", "ln", "rm", "mkdir"].iter().any(|program| call.starts_with(program))
    }));
}

#[test]
fn sudo_is_explained_before_it_is_used() {
    let sandbox = sandbox(r#"{ "version": 1, "system": { "track": ["/etc/a"] } }"#);
    sandbox.write("repo/system/etc/a", "1");
    sandbox.fake("sudo", "echo SUDO; shift 0; \"$@\"");
    let run = run(&sandbox, &["apply", "--yes"]);
    let (why, sudo) = (run.stdout.find("sudo is used to install system files"), run.stdout.find("SUDO"));
    assert!(why.is_some() && why < sudo, "{}", run.stdout);
}

#[test]
fn a_failed_reload_is_tried_again() {
    let sandbox = sandbox(r#"{ "version": 1, "system": { "track": ["/etc/udev/rules.d/1.rules"] } }"#);
    sandbox.write("repo/system/etc/udev/rules.d/1.rules", "1");
    sandbox.fake("udevadm", "exit 1");
    assert_eq!(apply(&sandbox, &[]), 1);
    sandbox.fake("udevadm", "");
    let calls = sandbox.calls("udevadm").len();
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.calls("udevadm").len(), calls + 2);
}

#[test]
fn own_units_are_enabled_and_one_bad_unit_costs_only_itself() {
    let sandbox = sandbox(r#"{ "version": 1 }"#);
    sandbox.write("repo/state/units.txt", "a.timer\nbad.service\nz.timer\n");
    sandbox.write("broken", "bad.service\n");
    let first = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(first.code, 1);
    assert_eq!(sandbox.read("enabled"), "a.timer\nz.timer\n");
    assert!(
        first.stderr.contains("not turned on: bad.service (Unit bad.service not found)"),
        "{}",
        first.stderr
    );
    sandbox.config(r#"{ "version": 1, "capture": { "units": false } }"#);
    assert_eq!(run(&sandbox, &["apply"]).code, 0, "a list turned off is not applied");
}

const CHECKED: &str = "#!/bin/bash\nmark=\"$LM_ROOT/patched\"\n\
    if [[ $1 == --check ]]; then [[ -e $mark ]]; exit; fi\necho run >>\"$mark\"\n";
const UNCHECKED: &str = "#!/bin/bash\n# has no --check\necho run >>\"$LM_ROOT/ran\"\n";

fn patches() -> Sandbox {
    let sandbox = sandbox(r#"{ "version": 1, "system": { "patches": ["checked", "plain"] } }"#);
    for (name, text) in [("checked", CHECKED), ("plain", UNCHECKED)] {
        executable(&sandbox, &format!("repo/system/usr/local/bin/{name}"), text);
        sandbox.write(&format!("repo/system/etc/pacman.d/hooks/{name}.hook"), "x");
    }
    sandbox
}

fn states(sandbox: &Sandbox) -> Vec<PatchState> {
    let ctx = sandbox.ctx();
    let found = lm_apply::patches(&ctx, &ctx.config().unwrap()).unwrap();
    found.iter().map(|patch| patch.state).collect()
}

#[test]
fn patches_run_once_on_apply() {
    let sandbox = patches();
    assert_eq!(states(&sandbox), [PatchState::Missing, PatchState::Missing]);
    assert_eq!(run(&sandbox, &["patch", "check"]).code, 3);
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(
        (sandbox.read("root/patched"), sandbox.read("root/ran")),
        ("run\n".into(), "run\n".into())
    );
    assert_eq!(states(&sandbox), [PatchState::Applied, PatchState::CannotCheck]);
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
    assert_eq!(sandbox.read("root/ran"), "run\n", "never run to check it");
    assert_eq!(run(&sandbox, &["patch", "check"]).code, 0);

    fs::remove_file(sandbox.root().join("patched")).unwrap();
    assert_eq!(states(&sandbox), [PatchState::Broken, PatchState::CannotCheck]);
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(
        (sandbox.read("root/patched"), sandbox.read("root/ran")),
        ("run\n".into(), "run\n".into())
    );
}

#[test]
fn a_patch_that_failed_or_was_interrupted_runs_again() {
    let sandbox = patches();
    executable(&sandbox, "repo/system/usr/local/bin/plain", "#!/bin/bash\n[[ -e $LM_ROOT/fixed ]]");
    assert_eq!(apply(&sandbox, &[]), 1);
    assert_eq!(apply(&sandbox, &[]), 1);
    sandbox.write("root/fixed", "");
    let sudo = sandbox.calls("sudo").len();
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.calls("sudo").len(), sudo + 1);
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
}

#[test]
fn patch_commands() {
    let sandbox = patches();
    assert_eq!(apply(&sandbox, &[]), 0);
    let list = run(&sandbox, &["patch", "list"]).stdout;
    assert!(list.contains("checked  ok") && list.contains("plain    cannot check"), "{list}");
    let json = run(&sandbox, &["patch", "check", "plain", "--json"]).stdout;
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value, serde_json::json!([{ "name": "plain", "state": "cannot-check" }]));
    assert_eq!(run(&sandbox, &["patch", "apply", "nope"]).code, 2);
    assert_eq!(run(&sandbox, &["patch", "apply", "plain"]).code, 4);
    assert_eq!(run(&sandbox, &["patch", "apply", "plain", "--dry-run"]).code, 0);
    assert_eq!(sandbox.read("root/ran"), "run\n");
    let applied = typed(&sandbox, &["patch", "apply", "plain"], "y\n");
    assert_eq!((applied.code, sandbox.read("root/ran")), (0, "run\nrun\n".into()), "{}", applied.stdout);
    executable(&sandbox, "root/usr/local/bin/plain", "#!/bin/bash\nexit 1");
    assert_eq!(run(&sandbox, &["patch", "apply", "-y"]).code, 1);
}
