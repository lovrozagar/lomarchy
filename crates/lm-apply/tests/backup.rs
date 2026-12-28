//! Backups: listing, restoring and pruning.

mod support;

use std::{fs, os::unix::fs::PermissionsExt};

use lm_core::testkit::Sandbox;
use support::{apply, backups, run, sandbox, typed};

const CONFIG: &str = r#"{ "version": 1, "apply": { "backupKeep": 2 },
  "files": { "track": ["a b", "d"] }, "system": { "track": ["/etc/x.conf", "/etc/systemd/system/x.service"] } }"#;

#[test]
fn child() {
    support::child();
}

fn replaced() -> (Sandbox, String) {
    let sandbox = sandbox(CONFIG);
    let file = sandbox.write("home/a b", "mine");
    fs::set_permissions(file, fs::Permissions::from_mode(0o700)).unwrap();
    sandbox.write("home/d/c", "mine");
    let system = sandbox.write("root/etc/x.conf", "mine");
    fs::set_permissions(system, fs::Permissions::from_mode(0o640)).unwrap();
    sandbox.write("root/etc/systemd/system/x.service", "mine");
    for path in ["home/a b", "home/d/c", "system/etc/x.conf", "system/etc/systemd/system/x.service"] {
        sandbox.write(&format!("repo/{path}"), "repo");
    }
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("root/etc/x.conf"), "repo");
    let id = backups(&sandbox).pop().unwrap();
    // As written by lm_secret::apply.
    let dir = format!("home/.local/state/lomarchy/backup/{id}");
    sandbox.write(&format!("{dir}/secrets/.keys/k"), "secret");
    (sandbox, id)
}

fn mode(sandbox: &Sandbox, path: &str) -> u32 {
    sandbox.dir().join(path).metadata().unwrap().permissions().mode() & 0o7777
}

#[test]
fn restores_everything_with_modes_and_backs_up_first() {
    let (sandbox, id) = replaced();
    let calls = sandbox.calls("systemctl").len();
    let run = run(&sandbox, &["backup", "restore", &id, "--yes"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    for path in ["home/a b", "home/d/c", "root/etc/x.conf", "root/etc/systemd/system/x.service"] {
        assert_eq!(sandbox.read(path), "mine");
    }
    assert_eq!(mode(&sandbox, "home/a b"), 0o700);
    assert_eq!(mode(&sandbox, "root/etc/x.conf"), 0o640);
    assert_eq!(sandbox.read("home/.keys/k"), "secret");
    assert_eq!((mode(&sandbox, "home/.keys/k"), mode(&sandbox, "home/.keys")), (0o600, 0o700));
    assert_eq!(sandbox.calls("systemctl")[calls..], ["daemon-reload"]);
    assert_eq!(backups(&sandbox).len(), 2);
    let own = backups(&sandbox).into_iter().find(|name| *name != id).unwrap();
    assert_eq!(sandbox.read(&format!("home/.local/state/lomarchy/backup/{own}/home/d/c")), "repo");

    // What was restored is a local change now, so apply leaves it alone.
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/d/c"), "mine");
}

#[test]
fn restores_one_path() {
    let (sandbox, id) = replaced();
    let absolute = sandbox.home().join("d").display().to_string();
    for (path, file) in
        [("~/a b", "home/a b"), (&absolute, "home/d/c"), ("/etc/x.conf", "root/etc/x.conf")]
    {
        assert_eq!(sandbox.read(file), "repo", "{file}");
        assert_eq!(run(&sandbox, &["backup", "restore", &id, path, "-y"]).code, 0);
        assert_eq!(sandbox.read(file), "mine", "{file}");
    }
    assert_eq!(sandbox.read("root/etc/systemd/system/x.service"), "repo");
    assert_eq!(run(&sandbox, &["backup", "restore", &id, "~/nope", "-y"]).code, 2);
    assert_eq!(run(&sandbox, &["backup", "restore", "../../x", "-y"]).code, 2);
}

#[test]
fn restore_asks_first() {
    let (sandbox, id) = replaced();
    assert_eq!(run(&sandbox, &["backup", "restore", &id]).code, 4);
    assert_eq!(run(&sandbox, &["backup", "restore", &id, "--dry-run"]).code, 0);
    let no = typed(&sandbox, &["backup", "restore", &id], "n\n");
    assert!(no.stdout.contains("~/a b") && no.stdout.contains("/etc/x.conf"), "{}", no.stdout);
    assert_eq!(sandbox.read("home/a b"), "repo");
    assert_eq!(backups(&sandbox).len(), 1);
}

#[test]
fn list_shows_files_and_json() {
    let (sandbox, id) = replaced();
    let text = run(&sandbox, &["backup", "list"]).stdout;
    assert!(text.contains(&id) && text.contains("~/a b") && text.contains("~/.keys/k"), "{text}");
    let json = run(&sandbox, &["backup", "list", "--json"]).stdout;
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value[0]["files"].as_array().unwrap().len(), 5);
}

#[test]
fn prune_keeps_the_newest_and_foreign_folders() {
    let (sandbox, id) = replaced();
    let dir = "home/.local/state/lomarchy/backup";
    for name in ["20200101-000000", "20200101-000001-10", "20200101-000001-2", "notes"] {
        sandbox.write(&format!("{dir}/{name}/home/x"), "1");
    }
    assert_eq!(run(&sandbox, &["backup", "prune"]).code, 4);
    assert_eq!(run(&sandbox, &["backup", "prune", "--dry-run"]).code, 0);
    assert_eq!(backups(&sandbox).len(), 5);
    assert_eq!(run(&sandbox, &["backup", "prune", "-y"]).code, 0);
    assert_eq!(backups(&sandbox), ["20200101-000001-10", &id, "notes"]);
}

#[test]
fn apply_prunes_and_can_go_without_backups() {
    let (sandbox, id) = replaced();
    for name in ["20200101-000000", "20200101-000001"] {
        sandbox.write(&format!("home/.local/state/lomarchy/backup/{name}/home/x"), "1");
    }
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(backups(&sandbox), ["20200101-000001", &id]);

    sandbox.config(&CONFIG.replace("\"backupKeep\": 2", "\"backup\": false"));
    sandbox.write("repo/home/d/c", "newer");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/d/c"), "newer");
    assert_eq!(backups(&sandbox).len(), 2);
}

#[test]
fn a_file_without_a_backup_is_not_replaced() {
    let sandbox = sandbox(
        r#"{ "version": 1, "apply": { "backupDir": "~/blocked" }, "files": { "track": ["d"] },
          "packages": { "removeLaunchers": ["Old"] } }"#,
    );
    let launcher = "home/.local/share/applications/Old.desktop";
    sandbox.write(launcher, "x");
    sandbox.write("home/blocked", "a file");
    sandbox.write("home/d/old", "mine");
    sandbox.write("repo/home/d/old", "repo");
    sandbox.write("repo/home/d/new", "repo");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("~/d/old: left alone"), "{}", run.stderr);
    assert_eq!(sandbox.read("home/d/old"), "mine");
    assert_eq!(sandbox.read("home/d/new"), "repo");
    assert!(sandbox.exists(launcher));
}
