//! Whole scans of a made-up home folder.

use std::{fs, os::unix::fs::symlink, path::Path, sync::atomic::Ordering};

use lm_core::{failure, testkit::Sandbox};

use super::*;
use crate::{
    settings::Options,
    testing::{age, found, line, look, machine, old, only, runs},
};

const RULE: &str = r#""rules": [{ "name": "b", "paths": ["~/b/*"], "comesBack": "rebuild" }]"#;
const GOES: &str = "Goes | Untouched for 30 days, can be made again";

fn git(sandbox: &Sandbox, dir: &Path, args: &[&str]) {
    // Maintenance in the background would touch files after they were aged.
    let quiet = ["-c", "maintenance.auto=false"];
    sandbox.ctx().git_at(dir).text(&[&quiet, args].concat()).unwrap();
}

#[test]
fn keep_protects_a_path_what_is_in_it_and_what_holds_it() {
    let sandbox = machine(&format!(r#"{RULE}, "keep": ["~/b/exact", "~/b/holds/deep", "~/link"]"#));
    old(&sandbox, &["b/exact/x", "b/holds/deep/x", "b/linked/x", "b/plain/x"]);
    symlink(sandbox.home().join("b/linked"), sandbox.home().join("link")).unwrap();
    assert_eq!(
        found(&sandbox, "b"),
        [
            "~/b/exact | Stays | Named in clean.keep".into(),
            "~/b/holds | Stays | Named in clean.keep".into(),
            "~/b/linked | Stays | Named in clean.keep".into(),
            format!("~/b/plain | {GOES}"),
        ]
    );
}

#[test]
fn an_open_file_keeps_its_folder() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/open/deep/x", "b/openly/x"]);
    runs(&sandbox, 7, "editor", Some(&sandbox.home().join("b/open/deep/x")));
    assert_eq!(
        found(&sandbox, "b"),
        ["~/b/open | Stays | In use by editor".into(), format!("~/b/openly | {GOES}")]
    );
}

#[test]
fn a_check_that_fails_asks_and_never_deletes() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x/y"]);
    fs::remove_dir_all(sandbox.root().join("proc")).unwrap();
    let lines = found(&sandbox, "b");
    assert!(lines[0].starts_with("~/b/x | Your call | Not certain: cannot see"), "{lines:?}");
    // Not even when the user said it may go.
    let told = RULE.replace(r#""rebuild""#, r#""rebuild", "decide": "go""#);
    sandbox.config(&format!(r#"{{ "version": 1, "clean": {{ {told} }} }}"#));
    assert!(found(&sandbox, "b")[0].contains("| Your call |"));
}

#[test]
fn what_is_reached_through_a_link_is_asked_about() {
    let sandbox = machine(RULE);
    old(&sandbox, &["elsewhere/x/y"]);
    symlink(sandbox.home().join("elsewhere"), sandbox.home().join("b")).unwrap();
    assert_eq!(found(&sandbox, "b"), ["~/b/x | Your call | Not certain: it is reached through a link"]);
}

#[test]
fn a_link_is_only_a_link() {
    let sandbox = machine(RULE);
    sandbox.write("home/precious/x", &"x".repeat(100_000));
    old(&sandbox, &["b/other"]);
    symlink(sandbox.home().join("precious"), sandbox.home().join("b/link")).unwrap();
    age(&sandbox.home().join("b/link"), 30);
    let scan = look(&sandbox, only(&["b"]));
    assert_eq!(line(&scan.items[0]), format!("~/b/link | {GOES}"));
    assert!(scan.items[0].bytes.frees < 10_000, "what it points to does not count");
}

#[test]
fn unsaved_work_stays_and_pushed_work_goes() {
    let sandbox = machine(RULE);
    let remote = sandbox.add_remote().display().to_string();
    let home = sandbox.home();
    fs::create_dir(home.join("b")).unwrap();
    for name in ["dirty", "pushed", "unpushed"] {
        git(&sandbox, &home, &["clone", "-q", &remote, &format!("b/{name}")]);
    }
    sandbox.write("home/b/dirty/new", "x");
    git(&sandbox, &home.join("b/unpushed"), &["commit", "-qm", "x", "--allow-empty"]);
    age(&home, 30);
    assert_eq!(
        found(&sandbox, "b"),
        [
            "~/b/dirty | Stays | ~/b/dirty has uncommitted changes".into(),
            format!("~/b/pushed | {GOES}"),
            "~/b/unpushed | Stays | ~/b/unpushed has 1 unpushed commit".into(),
        ]
    );
}

#[test]
fn a_folder_that_holds_something_that_stays_also_stays() {
    let sandbox = machine(
        r#""rules": [
            { "name": "outer", "paths": ["~/b/*"], "comesBack": "rebuild" },
            { "name": "inner", "paths": ["~/b/one/in", "~/b/three/in"], "comesBack": "rebuild",
              "staleDays": 90 },
            { "name": "asks", "paths": ["~/b/two/in"], "comesBack": "rebuild", "decide": "ask" },
            { "name": "same", "paths": ["~/b/four/in"], "comesBack": "rebuild" }
        ]"#,
    );
    old(&sandbox, &["b/one/in/x", "b/two/in/x", "b/three/x", "b/four/in/x"]);
    let scan = look(&sandbox, Options::default());
    let mut lines: Vec<_> =
        scan.items.iter().filter(|item| item.name.starts_with("~/b")).map(line).collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            // What is inside goes with it, so it is not listed twice.
            format!("~/b/four | {GOES}"),
            "~/b/one | Stays | Holds ~/b/one/in, which stays".into(),
            "~/b/one/in | Stays | Used 30 days ago".into(),
            format!("~/b/three | {GOES}"),
            "~/b/two | Your call | Not certain: it holds ~/b/two/in, which is your call".into(),
        ]
    );
}

#[test]
fn days_replaces_every_age_limit() {
    let sandbox = machine(&RULE.replace(r#""rebuild""#, r#""rebuild", "staleDays": 5"#));
    old(&sandbox, &["b/x"]);
    let days = |days| line(&look(&sandbox, Options { days: Some(days), ..only(&["b"]) }).items[0]);
    assert_eq!(days(30), format!("~/b/x | {GOES}"));
    assert_eq!(days(31), "~/b/x | Stays | Used 30 days ago");
}

#[test]
fn a_named_task_that_cannot_run_says_why() {
    let sandbox = machine(r#""tasks": { "npm": "off" }"#);
    let scan = look(&sandbox, only(&["npm", "go-modules"]));
    assert_eq!(scan.items.len(), 0);
    assert_eq!(scan.notes, ["npm is off in your config", "go-modules only runs with --deep"]);
}

#[test]
fn unknown_tasks_are_refused_with_the_list() {
    let sandbox = machine(RULE);
    let error = Settings::load(&sandbox.ctx(), only(&["nope"])).err().unwrap();
    assert_eq!(failure::code(&error), 2);
    assert!(error.to_string().contains("scratch, npm") && error.to_string().ends_with(", b"));
}

#[test]
fn a_stopped_scan_ends_early() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x", "b/y"]);
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, only(&["b"])).unwrap();
    let walker = Walker::new(&ctx);
    walker.stop.store(true, Ordering::Relaxed);
    assert_eq!(scan(&ctx, &settings, &walker, &|_| {}).unwrap().items.len(), 0);
}

#[test]
fn progress_names_what_is_looked_at() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x", "b/y"]);
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, only(&["b"])).unwrap();
    let seen = Mutex::new(vec![]);
    scan(&ctx, &settings, &Walker::new(&ctx), &|now| seen.lock().unwrap().push(now)).unwrap();
    let mut seen = seen.into_inner().unwrap();
    seen.sort_by_key(|progress| (progress.all, progress.done));
    let names: Vec<_> = seen.iter().map(|progress| (progress.now.as_str(), progress.all)).collect();
    assert_eq!(names, [("Looking for b", 0), ("~/b/x", 2), ("~/b/y", 2)]);
}

#[test]
fn a_scan_changes_nothing() {
    let sandbox = machine(r#""projectDirs": ["~/code"]"#);
    old(&sandbox, &[".cache/yay/a/x", ".npm/_cacache/x", ".cache/uv/x"]);
    let look = look(&sandbox, Options { deep: true, ..Options::default() });
    assert!(look.items.len() >= 3);
    for file in [".cache/yay/a/x", ".npm/_cacache/x", ".cache/uv/x"] {
        assert!(sandbox.home().join(file).exists());
    }
    assert!(sandbox.calls("npm").is_empty() && sandbox.calls("uv").is_empty());
}
