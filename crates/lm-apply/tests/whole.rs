//! Every part in one apply.

mod support;

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use lm_core::{fsx, testkit::Sandbox};
use support::{backups, run, sandbox, synced};

#[test]
fn child() {
    support::child();
}

const GIT: &str =
    r#"if [[ $1 == clone ]]; then mkdir -p "${@: -1}/.git"; else PATH=/usr/bin git "$@"; fi"#;

const OMARCHY: &str = r#"dir="$HOME/.local/state/omarchy/current"; mkdir -p "$dir"
case "$1 $2" in
  "theme set") echo "$3" >"$dir/theme.name" ;;
  "theme bg") ln -sfn "$4" "$dir/background" ;;
esac"#;

/// A machine where every part has something to do.
fn everything() -> Sandbox {
    let sandbox = sandbox(
        r#"{ "version": 1,
          "files": { "track": [".app", "wall.png"] },
          "system": { "track": ["/etc/udev/rules.d/a b.rules"], "patches": ["fix"] },
          "packages": { "remove": [{ "name": "old" }], "removeLaunchers": ["Old"] },
          "clones": [{ "path": "tool", "url": "https://example.com/tool", "setup": "touch ready" }],
          "installers": [{ "name": "thing", "check": "test -e thing", "run": "thing.sh" }],
          "reminders": ["Sign in to the example"] }"#,
    );
    for side in ["home", "repo/home"] {
        sandbox.write(&format!("{side}/.app/a"), "old");
        sandbox.write(&format!("{side}/.app/gone"), "1");
    }
    synced(&sandbox);
    sandbox.write("repo/home/.app/a", "new");
    fs::remove_file(sandbox.repo().join("home/.app/gone")).unwrap();
    sandbox.write("repo/home/wall.png", "x");
    sandbox.write("home/.local/share/applications/Old.desktop", "x");
    sandbox.write("repo/system/etc/udev/rules.d/a b.rules", "1");
    let script =
        sandbox.write("repo/system/usr/local/bin/fix", "#!/bin/bash\ntouch \"$LM_ROOT/fixed\"\n");
    fs::set_permissions(script, fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.write("repo/system/etc/pacman.d/hooks/fix.hook", "x");
    sandbox.write("repo/state/units.txt", "u.service\n");
    sandbox.write("repo/state/packages.txt", "p\n");
    sandbox.write("repo/state/aur.txt", "q\n");
    sandbox.write("repo/state/services.txt", "s.service\n");
    sandbox.write("repo/state/theme.txt", "Blue\n");
    sandbox.write("repo/state/background.txt", "~/wall.png\n");
    sandbox.write("repo/thing.sh", "echo noise; touch thing");
    sandbox.write("installed", "old\n");
    sandbox.write("broken", "");
    sandbox.write("enabled", "");
    sandbox.fake("git", GIT);
    sandbox.fake("omarchy", OMARCHY);
    sandbox
}

/// Every file below a folder with its content, apart from the call logs.
fn tree(dir: &Path) -> BTreeMap<String, Option<String>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        for child in fs::read_dir(&folder).unwrap() {
            let path = child.unwrap().path();
            if path.ends_with("calls") || path.ends_with(".git") {
                continue;
            }
            found.insert(path.display().to_string(), fsx::fingerprint(&path).unwrap_or_default());
            if path.is_dir() && !path.is_symlink() {
                folders.push(path);
            }
        }
    }
    found
}

#[test]
fn a_dry_run_shows_everything_and_changes_nothing() {
    let sandbox = everything();
    let before = tree(sandbox.dir());
    let run = run(&sandbox, &["apply", "--dry-run"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(tree(sandbox.dir()), before);
    assert!(sandbox.calls("sudo").is_empty() && sandbox.calls("omarchy").is_empty());
    let groups = [
        "Add files (1)",
        "Replace files (1)",
        "Delete files the repo no longer has (1)",
        "Install system files (3)",
        "Reload (1)",
        "Turn on your units (1)",
        "Run patches (1)",
        "Remove launchers (1)",
        "Remove packages (1)",
        "Install packages (1)",
        "Install packages from the AUR (1)",
        "Turn on services (1)",
        "Clone repos (2)",
        "Run installers (1)",
        "Set theme (1)",
        "Set wallpaper (1)",
    ];
    let mut rest = run.stdout.as_str();
    for group in groups {
        rest = rest.split_once(group).unwrap_or_else(|| panic!("no {group} here: {rest}")).1;
    }
}

#[test]
fn a_second_apply_does_nothing() {
    let sandbox = everything();
    let first = run(&sandbox, &["apply", "--yes", "--json"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    serde_json::from_str::<serde_json::Value>(&first.stdout).expect("no script output in the JSON");
    let (sudo, before) = (sandbox.calls("sudo"), tree(sandbox.dir()));
    let second = run(&sandbox, &["apply"]);
    assert_eq!(second.code, 0, "{}", second.stderr);
    assert!(second.stdout.contains("Nothing to apply"), "{}", second.stdout);
    assert!(second.stdout.contains("- Sign in to the example"), "{}", second.stdout);
    assert_eq!(sandbox.calls("sudo"), sudo);
    assert_eq!(tree(sandbox.dir()), before);
}

#[test]
fn an_apply_that_was_killed_is_finished_by_the_next() {
    let sandbox = everything();
    sandbox.write("repo/thing.sh", "kill -9 $PPID; sleep 0.2");
    assert_ne!(run(&sandbox, &["apply", "--yes"]).code, 0);
    assert!(!sandbox.exists("home/.local/state/omarchy/current/theme.name"));
    let first = backups(&sandbox);
    assert_eq!(first.len(), 1);

    sandbox.write("repo/thing.sh", "touch thing");
    let next = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(next.code, 0, "{}", next.stderr);
    assert_eq!(sandbox.read("home/.local/state/omarchy/current/theme.name"), "Blue\n");
    assert_eq!(sandbox.calls("udevadm").len(), 4, "the first reload may not have finished");
    assert_eq!(backups(&sandbox), first, "nothing was replaced, so there is no new backup");
    assert_eq!(run(&sandbox, &["apply"]).code, 0);

    let restored = run(&sandbox, &["backup", "restore", &first[0], "--yes"]);
    assert_eq!(restored.code, 0, "{}", restored.stderr);
    assert_eq!(sandbox.read("home/.app/a"), "old");
    assert!(sandbox.exists("home/.app/gone"));
    assert!(sandbox.exists("home/.local/share/applications/Old.desktop"));
}

#[test]
fn a_replaced_system_link_can_be_restored() {
    let sandbox = sandbox(r#"{ "version": 1, "system": { "track": ["/etc/link"] } }"#);
    for side in ["root", "repo/system"] {
        let folder = sandbox.dir().join(side).join("etc");
        fs::create_dir_all(&folder).unwrap();
        symlink("old place", folder.join("link")).unwrap();
    }
    synced(&sandbox);
    fs::remove_file(sandbox.repo().join("system/etc/link")).unwrap();
    sandbox.write("repo/system/etc/link", "a file now");
    assert_eq!(run(&sandbox, &["apply", "--yes"]).code, 0);
    let link = sandbox.root().join("etc/link");
    assert!(link.is_file() && !link.is_symlink());
    let id = &backups(&sandbox)[0];
    assert_eq!(run(&sandbox, &["backup", "restore", id, "/etc/link", "--yes"]).code, 0);
    assert_eq!(fs::read_link(link).unwrap(), Path::new("old place"));
}
