//! Deletions, only ever inside a sandbox.

use std::os::unix::fs::symlink;

use lm_core::testkit::Sandbox;

use super::*;
use crate::{
    settings::Options,
    testing::{age, look, machine, old, only, runs},
};

const RULE: &str = r#""rules": [{ "name": "b", "paths": ["~/b/*"], "comesBack": "rebuild" }]"#;
const MINE: &str = r#""rules": [{ "name": "b", "paths": ["~/b/*"] }]"#;

/// Scans, lets `between` change something, and then deletes all that was found.
fn after(sandbox: &Sandbox, options: Options, between: impl FnOnce()) -> Vec<Done> {
    let mut items = look(sandbox, options.clone()).items;
    between();
    order(&mut items);
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, options).unwrap();
    let mut walker = Walker::new(&ctx);
    let mut deleter = Deleter::new(&ctx, &settings, &mut walker);
    let done = items.iter().map(|item| deleter.delete(item)).collect();
    deleter.finish();
    done
}

fn reason(done: &Done) -> &str {
    match &done.outcome {
        Outcome::LeftAlone(reason) => reason,
        other => panic!("{other:?}"),
    }
}

#[test]
fn deletes_and_counts_what_it_freed() {
    let sandbox = machine(RULE);
    sandbox.write("home/b/x/file", &"x".repeat(100_000));
    old(&sandbox, &["b/x/other"]);
    let done = after(&sandbox, only(&["b"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    assert!(done[0].freed >= 100_000, "{}", done[0].freed);
    assert!(!sandbox.exists("home/b/x") && sandbox.exists("home/b"));
}

#[test]
fn siblings_do_not_count_as_use_of_each_other() {
    let sandbox = machine(r#""projectDirs": ["~/code"], "scratchDirs": ["{project}/.tmp"]"#);
    old(&sandbox, &["code/a/.tmp/one", "code/a/.tmp/two", "code/a/.tmp/three"]);
    let done = after(&sandbox, only(&["scratch"]), || {});
    assert_eq!(done.len(), 3);
    assert!(done.iter().all(|done| done.outcome == Outcome::Deleted), "{done:?}");
}

#[test]
fn what_changed_since_the_scan_is_left_alone() {
    let sandbox = machine(RULE);
    let home = sandbox.home();
    old(&sandbox, &["b/busy/x", "b/gone/x", "b/linked/x", "b/new/x", "b/swapped/x", "precious/x"]);
    let done = after(&sandbox, only(&["b"]), || {
        runs(&sandbox, 9, "player", Some(&home.join("b/busy/x")));
        fs::remove_dir_all(home.join("b/gone")).unwrap();
        fs::remove_dir_all(home.join("b/linked")).unwrap();
        symlink(home.join("precious"), home.join("b/linked")).unwrap();
        age(&home.join("b/linked"), 30);
        sandbox.write("home/b/new/y", "just now");
        fs::rename(home.join("b/swapped"), home.join("moved")).unwrap();
        sandbox.write("home/b/swapped/x", "other");
        age(&home.join("b/swapped"), 30);
    });
    let reasons: Vec<_> = done.iter().map(|done| (done.name.as_str(), reason(done))).collect();
    assert_eq!(
        reasons,
        [
            ("~/b/busy", "In use by player"),
            ("~/b/gone", "it is already gone"),
            ("~/b/linked", "it was replaced since the scan"),
            ("~/b/new", "Used in the last day"),
            ("~/b/swapped", "it was replaced since the scan"),
        ]
    );
    for path in ["precious/x", "b/busy/x", "b/new/x", "b/swapped/x"] {
        assert!(home.join(path).exists(), "{path}");
    }
}

#[test]
fn a_yes_does_not_cover_what_is_in_use_by_now() {
    let sandbox = machine(MINE);
    old(&sandbox, &["b/x/file"]);
    let open = sandbox.home().join("b/x/file");
    let done = after(&sandbox, only(&["b"]), || runs(&sandbox, 9, "player", Some(&open)));
    assert_eq!(reason(&done[0]), "In use by player");
    assert!(open.exists());
}

#[test]
fn programs_are_looked_at_again_while_deleting() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x/file"]);
    let items = look(&sandbox, only(&["b"])).items;
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, only(&["b"])).unwrap();
    let mut walker = Walker::new(&ctx);
    let mut deleter = Deleter::new(&ctx, &settings, &mut walker);
    runs(&sandbox, 9, "player", Some(&sandbox.home().join("b/x/file")));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(reason(&deleter.delete(&items[0])), "In use by player");
}

#[test]
fn a_folder_above_that_became_a_link_leads_nowhere() {
    let sandbox = machine(RULE);
    let home = sandbox.home();
    old(&sandbox, &["b/x/file", "precious/x/file"]);
    let done = after(&sandbox, only(&["b"]), || {
        fs::rename(home.join("b"), home.join("old-b")).unwrap();
        symlink(home.join("precious"), home.join("b")).unwrap();
    });
    assert_eq!(reason(&done[0]), "it was replaced since the scan");
    assert!(home.join("precious/x/file").exists() && home.join("old-b/x/file").exists());
}

#[test]
fn links_inside_are_deleted_and_not_followed() {
    let sandbox = machine(RULE);
    let home = sandbox.home();
    old(&sandbox, &["b/x/file", "precious/file"]);
    symlink(home.join("precious"), home.join("b/x/folder")).unwrap();
    symlink(home.join("precious/file"), home.join("b/link")).unwrap();
    symlink(home.join("nowhere"), home.join("b/dangling")).unwrap();
    age(&home.join("b"), 30);
    let done = after(&sandbox, only(&["b"]), || {});
    assert!(done.iter().all(|done| done.outcome == Outcome::Deleted), "{done:?}");
    assert!(home.join("b/dangling").symlink_metadata().is_err());
    assert!(!sandbox.exists("home/b/link") && !sandbox.exists("home/b/x"));
    assert_eq!(sandbox.read("home/precious/file"), "x");
}

#[test]
fn write_protected_folders_go_too() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x/deep/file"]);
    for dir in ["b/x/deep", "b/x"] {
        fs::set_permissions(sandbox.home().join(dir), fs::Permissions::from_mode(0o555)).unwrap();
    }
    let done = after(&sandbox, only(&["b"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    assert!(!sandbox.exists("home/b/x"));
}

#[test]
fn what_does_not_come_back_goes_to_the_trash_and_frees_nothing() {
    let sandbox = machine(MINE);
    old(&sandbox, &["b/x/file"]);
    let done = after(&sandbox, only(&["b"]), || {});
    assert_eq!((&done[0].outcome, done[0].freed), (&Outcome::Trashed, 0));
    assert_eq!(sandbox.read("home/.local/share/Trash/files/x/file"), "x");
    assert!(sandbox.exists("home/.local/share/Trash/info/x.trashinfo"));
}

#[test]
fn permanent_skips_the_trash() {
    let sandbox = machine(MINE);
    old(&sandbox, &["b/x/file"]);
    let done = after(&sandbox, Options { permanent: true, ..only(&["b"]) }, || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    assert!(done[0].freed > 0 && !sandbox.exists("home/.local/share/Trash"));
}

#[test]
fn emptying_the_trash_is_permanent() {
    let sandbox = machine("");
    let trash = "home/.local/share/Trash";
    sandbox.write(&format!("{trash}/files/a/x"), "x");
    sandbox.write(&format!("{trash}/info/a.trashinfo"), "DeletionDate=2020-01-02T03:04:05\n");
    let done = after(&sandbox, only(&["trash"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    assert!(done[0].freed > 0);
    assert!(!sandbox.exists(&format!("{trash}/files/a")));
    assert!(!sandbox.exists(&format!("{trash}/info/a.trashinfo")));
    assert!(sandbox.exists(&format!("{trash}/files")));
}

#[test]
fn a_tool_that_fails_is_reported_and_counts_nothing() {
    let sandbox = machine("");
    old(&sandbox, &[".npm/_cacache/x"]);
    sandbox.fake("npm", "echo 'no space' >&2; exit 1");
    let done = after(&sandbox, only(&["npm"]), || {});
    let Outcome::Failed(reason) = &done[0].outcome else { panic!("{done:?}") };
    assert!(reason.contains("npm cache clean --force failed: no space"), "{reason}");
    assert_eq!(done[0].freed, 0);
}

#[test]
fn a_tool_frees_what_is_gone_afterwards() {
    let sandbox = machine("");
    sandbox.write("home/.cache/uv/used", &"x".repeat(100_000));
    sandbox.write("home/.cache/uv/unused", &"x".repeat(50_000));
    age(&sandbox.home(), 30);
    sandbox.fake("uv", "rm ~/.cache/uv/unused");
    let done = after(&sandbox, only(&["uv"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    assert!((50_000..90_000).contains(&done[0].freed), "{}", done[0].freed);
}

#[test]
fn a_rule_with_a_command_runs_it_in_the_home_folder() {
    let rule = r#""rules": [{ "name": "b", "paths": ["~/b/*"], "comesBack": "itself",
                  "command": "rm -r b/x && pwd > where" }]"#;
    let sandbox = machine(rule);
    old(&sandbox, &["b/x/file"]);
    let done = after(&sandbox, only(&["b"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted);
    let place = fs::canonicalize(sandbox.home()).unwrap();
    assert_eq!(sandbox.read("home/where").trim(), place.display().to_string());
}

#[test]
fn root_items_go_first_and_only_when_sudo_works() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x/file"]);
    let file = sandbox.write("root/cache/a-1.pkg", "12345");
    let lists = format!("[[ $1 == --nocolor ]] && echo {}; exit 0", file.display());
    sandbox.fake("paccache", &lists);
    let done = after(&sandbox, only(&["b", "pacman"]), || {});
    assert_eq!(done[0].name, "1 package file in the pacman cache");
    assert_eq!((&done[0].outcome, done[0].freed), (&Outcome::Deleted, 5));
    let ran: Vec<_> = sandbox.calls("sudo");
    assert_eq!(ran, ["paccache -rk2", "paccache -ruk0"]);

    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, only(&["pacman"])).unwrap();
    let items = look(&sandbox, only(&["pacman"])).items;
    let mut walker = Walker::new(&ctx);
    let mut deleter = Deleter::new(&ctx, &settings, &mut walker);
    deleter.root_works = false;
    assert_eq!(deleter.delete(&items[0]).outcome, Outcome::Failed("sudo was not allowed".into()));
    assert_eq!(sandbox.calls("sudo").len(), 2, "nothing more ran");
    sandbox.fake("sudo", "exit 1");
    assert!(!password(&ctx));
}

#[test]
fn a_tool_is_asked_again_before_it_deletes() {
    let sandbox = machine("");
    let file = sandbox.write("root/cache/a-1.pkg", "12345");
    let lists = format!("[[ $1 == --nocolor ]] && echo {}; exit 0", file.display());
    sandbox.fake("paccache", &lists);
    let done = after(&sandbox, only(&["pacman"]), || {
        sandbox.write("root/var/lib/pacman/db.lck", "");
    });
    assert_eq!(reason(&done[0]), "In use by pacman");
    assert!(sandbox.calls("sudo").is_empty());
}

#[test]
fn git_forgets_a_deleted_worktree() {
    let sandbox = machine(RULE);
    sandbox.add_remote();
    fs::create_dir(sandbox.home().join("b")).unwrap();
    let tree = sandbox.home().join("b/tree").display().to_string();
    sandbox.git(&["worktree", "add", "-q", "-b", "side", &tree]);
    age(&sandbox.home(), 30);
    let done = after(&sandbox, only(&["b"]), || {});
    assert_eq!(done[0].outcome, Outcome::Deleted, "{done:?}");
    assert!(!sandbox.git(&["worktree", "list"]).contains("tree"));
}

#[test]
fn a_protected_folder_cannot_be_deleted_by_any_means() {
    let sandbox = machine(RULE);
    old(&sandbox, &["b/x", "Documents/x", ".ssh/key"]);
    let ctx = sandbox.ctx();
    let mut settings = Settings::load(&ctx, only(&["b"])).unwrap();
    settings.options.permanent = true;
    let item = look(&sandbox, only(&["b"])).items.remove(0);
    let mut walker = Walker::new(&ctx);
    let mut deleter = Deleter::new(&ctx, &settings, &mut walker);
    for name in ["", "Documents", ".ssh", ".ssh/key", ".config", "b/../Documents"] {
        let mut forged = item.clone();
        let path = sandbox.home().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        forged.ids = path.symlink_metadata().ok().map(|_| item.ids[0]).into_iter().collect();
        forged.found.paths = vec![path];
        assert!(matches!(deleter.delete(&forged).outcome, Outcome::LeftAlone(_)), "{name}");
    }
    assert!(sandbox.exists("home/Documents/x") && sandbox.exists("home/.ssh/key"));
}
