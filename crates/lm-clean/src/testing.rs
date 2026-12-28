//! Helpers for tests.

use std::{
    path::Path,
    process::Command,
    time::{Duration, SystemTime},
};

use lm_core::{
    config::{ComesBack, Decide},
    testkit::Sandbox,
};

use crate::{
    decide::{Check, Facts, Group, Why},
    item::{Bytes, Found, Item},
    scan::{Scan, scan},
    settings::{Options, Setting, Settings},
    walk::Walker,
};

/// Makes everything below `path` look untouched for this many days.
pub fn age(path: &Path, days: u32) {
    let date = format!("{days} days ago");
    let args = ["-depth", "-exec", "touch", "-h", "-d", &date, "{}", "+"];
    assert!(Command::new("find").arg(path).args(args).status().unwrap().success());
}

/// Writes files in the home folder that nobody used for 30 days.
pub fn old(sandbox: &Sandbox, files: &[&str]) {
    files.iter().for_each(|file| drop(sandbox.write(&format!("home/{file}"), "x")));
    age(&sandbox.home(), 30);
}

/// Adds a running program that has `open` open.
pub fn runs(sandbox: &Sandbox, pid: u32, name: &str, open: Option<&Path>) {
    let base = format!("root/proc/{pid}");
    sandbox.write(&format!("{base}/comm"), name);
    sandbox.write(&format!("{base}/maps"), "");
    let files = sandbox.dir().join(base).join("fd");
    std::fs::create_dir(&files).unwrap();
    if let Some(open) = open {
        std::os::unix::fs::symlink(open, files.join("3")).unwrap();
    }
}

/// A sandbox with one harmless program running, so nothing is in use, and with
/// every tool a scan asks, none with much to say. `config` is what `clean` holds.
pub fn machine(config: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    runs(&sandbox, 1, "init", None);
    for program in ["npm", "pnpm", "uv", "go"] {
        sandbox.fake(program, "");
    }
    sandbox.fake("journalctl", "echo 'Archived and active journals take up 1M in the file system.'");
    sandbox.fake("snapper", r#"echo '{"root":[]}'"#);
    sandbox.config(&format!(r#"{{ "version": 1, "clean": {{ {config} }} }}"#));
    sandbox
}

pub fn only(tasks: &[&str]) -> Options {
    Options { tasks: tasks.iter().map(ToString::to_string).collect(), ..Options::default() }
}

pub fn look(sandbox: &Sandbox, options: Options) -> Scan {
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, options).unwrap();
    scan(&ctx, &settings, &Walker::new(&ctx), &|_| {}).unwrap()
}

/// What a deep scan of one task finds, one line each: name, group, reason.
pub fn found(sandbox: &Sandbox, task: &str) -> Vec<String> {
    let scan = look(sandbox, Options { deep: true, ..only(&[task]) });
    let mut lines: Vec<_> = scan.items.iter().map(line).collect();
    lines.sort();
    lines
}

pub fn line(item: &Item) -> String {
    format!("{} | {} | {}", item.name, item.group().title(), item.why.text())
}

/// When the items made by `item` were scanned.
pub fn at() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(20_000 * 86_400)
}

/// An item as a scan would make it, for what needs no files.
pub fn item(task: &str, title: &str, path: &str, cost: ComesBack, mib: u64, why: Why) -> Item {
    let setting = Setting { days: 14, decide: Decide::Auto, deep: false };
    Item {
        found: Found::new(task, title, cost, setting).path(path),
        name: path.into(),
        facts: Facts {
            kept: None,
            in_use: Check::No,
            work: Check::No,
            last_use: Ok(at() - Duration::from_secs(143 * 86_400)),
            unclear: None,
        },
        bytes: Bytes { frees: mib << 20, shared: 0, exact: true },
        ids: vec![],
        would_go: why.group() != Group::Stays,
        why,
        is_dir: Some(false),
        worktree_of: vec![],
    }
}
