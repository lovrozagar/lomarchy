use std::collections::{BTreeMap, BTreeSet};

use lm_core::state::List;

use super::*;

fn capture(sandbox: &Sandbox) -> BTreeMap<List, BTreeSet<String>> {
    let ctx = sandbox.ctx();
    lm_sync::capture(&ctx, &ctx.config().unwrap()).unwrap()
}

fn set(words: &str) -> BTreeSet<String> {
    words.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn all_nine_lists() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1,
          "packages": { "ignore": ["skipped"] },
          "system": { "track": ["/etc/systemd/system/own.timer", "/etc/systemd/system/off.service", "/etc/x"] },
          "hosts": { "testhost": { "packages": ["driver"] }, "other": { "packages": ["theirs"] } } }"#,
    );
    sandbox.write("omarchy/install/omarchy-base.packages", "base\n");
    sandbox.write("omarchy/install/omarchy-other.packages", "shell # note\n");
    sandbox.fake(
        "pacman",
        r#"case "$1" in
  -Qqen) printf '%s\n' base shell docker skipped driver theirs ;;
  -Qqem) echo editor-bin ;;
  -Qlq) printf '%s\n' /usr/bin/docker /usr/lib/systemd/system/docker.service \
    /usr/lib/systemd/system/docker.socket /usr/lib/systemd/system/x@.service ;;
esac"#,
    );
    sandbox.write("root/etc/systemd/system/own.timer", "x");
    sandbox.write("root/etc/systemd/system/off.service", "x");
    sandbox.fake(
        "systemctl",
        r#"case "$*" in *docker.service|*own.timer) echo enabled ;; *) echo disabled; exit 1 ;; esac"#,
    );
    sandbox
        .fake("id", r#"case "$1" in -gn) echo tester ;; -nG) echo tester wheel docker input ;; esac"#);
    sandbox.fake("code", "echo local.mine; echo vendor.tool");
    sandbox.fake("flatpak", "echo org.example.App");
    sandbox.write("home/.local/state/omarchy/current/theme.name", "nord\n");
    std::os::unix::fs::symlink(
        sandbox.home().join("Pictures/my wall.png"),
        sandbox.home().join(".local/state/omarchy/current/background"),
    )
    .unwrap();

    let found = capture(&sandbox);
    let expected = BTreeMap::from([
        (List::Packages, set("docker")),
        (List::Aur, set("editor-bin")),
        (List::Services, set("docker.service")),
        (List::Units, set("own.timer")),
        (List::Groups, set("docker input")),
        (List::Flatpaks, set("org.example.App")),
        (List::VscodeExtensions, set("vendor.tool")),
        (List::Theme, set("nord")),
        (List::Background, BTreeSet::from(["~/Pictures/my wall.png".to_owned()])),
    ]);
    assert_eq!(found, expected);
}

#[test]
fn a_disabled_list_is_not_captured() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine", "");
    sandbox.config(
        r#"{ "version": 1, "capture": { "packages": false, "groups": false, "flatpaks": false } }"#,
    );
    let found = capture(&sandbox);
    for list in [List::Packages, List::Groups, List::Flatpaks] {
        assert!(!found.contains_key(&list));
    }
    assert!(sandbox.calls("flatpak").is_empty());
}

#[test]
fn a_failing_program_is_not_an_empty_list() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine", "theirs");
    sandbox.fake("id", r#"case "$1" in -gn) echo tester ;; *) echo tester docker ;; esac"#);
    sandbox.fake("flatpak", "echo org.example.App");
    sandbox.fake("code", "echo vendor.tool");
    save(&sandbox);
    for name in ["pacman", "id", "flatpak", "code"] {
        sandbox.fake(name, "echo 'error: database is locked' >&2; exit 1");
    }
    let found = capture(&sandbox);
    assert!(found.keys().all(|list| matches!(list, List::Units)), "{found:?}");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("database is locked"), "{}", run.stderr);
    for (file, item) in [
        ("packages", "mine"),
        ("aur", "theirs"),
        ("groups", "docker"),
        ("flatpaks", "org.example.App"),
        ("vscode-extensions", "vendor.tool"),
    ] {
        assert_eq!(sandbox.read(&format!("repo/state/{file}.txt")), format!("{item}\n"));
    }
}

#[test]
fn no_aur_packages_is_an_empty_list() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine", "");
    assert_eq!(capture(&sandbox)[&List::Aur], BTreeSet::new());
}

#[test]
fn without_omarchys_lists_its_packages_are_not_taken_for_yours() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine", "theirs");
    remove(&sandbox, "omarchy/install");
    let found = capture(&sandbox);
    assert!(!found.contains_key(&List::Packages) && !found.contains_key(&List::Aur));
}

#[test]
fn saving_merges_with_the_repo() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine", "");
    // A laptop that never applied: nothing in the repo is removed.
    sandbox.write("repo/state/packages.txt", "a\nb\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "a\nb\nmine\n");
    packages(&sandbox, "base", "");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "a\nb\n");
}

#[test]
fn a_package_removed_on_another_machine_does_not_come_back() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base one two", "");
    save(&sandbox);
    sandbox.write("repo/state/packages.txt", "two\n");
    save(&sandbox);
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "two\n");
}

#[test]
fn packages_of_one_host_leave_the_shared_list() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base mine driver theirs ignored", "");
    save(&sandbox);
    sandbox.config(
        r#"{ "version": 1, "packages": { "ignore": ["ignored"] },
          "hosts": { "testhost": { "packages": ["driver"] }, "other": { "packages": ["theirs", "far"] } } }"#,
    );
    sandbox.write("repo/state/packages.txt", "driver\nfar\nignored\nmine\ntheirs\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "mine\n");
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn the_side_that_changed_the_theme_wins() {
    let sandbox = Sandbox::new();
    let theme = "home/.local/state/omarchy/current/theme.name";
    sandbox.write(theme, "nord\n");
    save(&sandbox);
    sandbox.write(theme, "gruvbox\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/theme.txt"), "gruvbox\n");
    sandbox.write("repo/state/theme.txt", "kanagawa\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/theme.txt"), "kanagawa\n");
    sandbox.write(theme, "nord\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!((run.code, sandbox.read("repo/state/theme.txt").as_str()), (0, "kanagawa\n"));
    assert!(run.stderr.contains("theme"), "{}", run.stderr);
}

#[test]
fn a_new_machine_keeps_the_theme_of_the_repo() {
    let sandbox = Sandbox::new();
    sandbox.write("home/.local/state/omarchy/current/theme.name", "default\n");
    sandbox.write("repo/state/theme.txt", "nord\n");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/theme.txt"), "nord\n");
}

#[test]
fn packages_of_the_installer_are_not_yours() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base kernel mine", "");
    sandbox.config(r#"{ "version": 1 }"#);
    let log = |first: &str| {
        format!(
            "[2026-01-01T00:00:00+0000] [PACMAN] Running '{first}'\n\
             [2026-01-01T00:00:00+0000] [ALPM] transaction started\n\
             [2026-01-01T00:00:00+0000] [ALPM] installed kernel (1.0-1)\n\
             [2026-01-01T00:00:00+0000] [ALPM] transaction completed\n\
             [2026-01-02T00:00:00+0000] [ALPM] installed mine (1.0-1)\n"
        )
    };
    sandbox.write("root/var/log/pacman.log", &log("pacman -b /mnt/var/lib/pacman -r /mnt -Sy base"));
    assert_eq!(capture(&sandbox)[&List::Packages], set("mine"));
    sandbox.write("root/var/log/pacman.log", &log("pacman -S kernel"));
    assert_eq!(capture(&sandbox)[&List::Packages], set("kernel mine"));
}

#[test]
fn a_saved_package_that_omarchy_brings_here_is_no_difference() {
    let sandbox = Sandbox::new();
    sandbox.write("repo/state/packages.txt", "mine\nshell\n");
    sandbox.config(r#"{ "version": 1 }"#);
    packages(&sandbox, "base shell mine", "");
    // As an earlier version left it, or as Omarchy had it before `shell` was its own.
    let mut record = sandbox.ctx().record().unwrap();
    record.lists.insert(List::Packages, set("mine shell"));
    record.write().unwrap();
    assert_eq!(lm(&sandbox, &["status"]), 0);
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "mine\nshell\n");
    packages(&sandbox, "base mine", "");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "mine\n");
}

#[test]
fn icons_of_the_theme_are_omarchys() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#"".icons""#);
    sandbox.write("home/.icons/own.svg", "x");
    let theme = sandbox.home().join(".local/state/omarchy/current");
    let link = |to: &str, name: &str| {
        std::os::unix::fs::symlink(theme.join(to), sandbox.home().join(".icons").join(name)).unwrap();
    };
    link("icons/app.svg", "app.svg");
    link("theme/logo.svg", "logo.svg");
    save(&sandbox);
    let files = committed(&sandbox);
    assert!(files.contains(&"home/.icons/own.svg".into()), "{files:?}");
    assert!(files.contains(&"home/.icons/logo.svg".into()), "{files:?}");
    assert!(!files.contains(&"home/.icons/app.svg".into()), "{files:?}");
    assert_eq!(lm(&sandbox, &["status"]), 0);
}
