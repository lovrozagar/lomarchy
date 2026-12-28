//! What a new config offers, and what is written for it.

use super::*;
use crate::{
    scan::{Group, Item, find},
    text,
};

fn offers(sandbox: &Sandbox) -> Vec<Item> {
    find(
        &sandbox.ctx(),
        &capture(&sandbox.ctx(), &Config::parse(CONFIG, "x").unwrap()).unwrap(),
        5 << 20,
    )
    .unwrap()
}

/// `label` of every offer in a group, with `-` before those not ticked.
fn labels(items: &[Item], group: Group) -> Vec<String> {
    let label = |item: &Item| format!("{}{}", if item.ticked { "" } else { "-" }, item.label);
    items.iter().filter(|item| item.group == group).map(label).collect()
}

#[test]
fn offers_changed_files_and_not_the_shipped_ones() {
    let sandbox = new_machine();
    for (path, text) in [
        ("omarchy/config/same/a.conf", "a"),
        ("home/.config/same/a.conf", "a"),
        ("omarchy/config/changed/a.conf", "a"),
        ("home/.config/changed/a.conf", "b"),
        ("home/.config/own/own.conf", "x"),
        ("home/.config/own/token.txt", "x"),
        ("root/etc/skel/.bashrc", "shipped"),
        ("home/.bashrc", "mine"),
        ("root/etc/skel/.bash_profile", "shipped"),
        ("home/.bash_profile", "shipped"),
    ] {
        sandbox.write(path, text);
    }
    let items = offers(&sandbox);
    let expected = [".bashrc", ".config/changed", ".config/own", "-.config/own/token.txt"];
    assert_eq!(labels(&items, Group::Config), expected);
    assert_eq!(items[1].note, "1 changed, 0 new");
}

#[test]
fn does_not_offer_caches_profiles_databases_and_huge_folders() {
    let sandbox = new_machine();
    sandbox.write("home/.config/browser/Default/Cookies", "x");
    sandbox.write("home/.config/browser/Default/prefs.json", "{}");
    sandbox.write("home/.config/data/history.db", "x");
    sandbox.write("home/.config/data/Cache/page", "x");
    for index in 0..1001 {
        sandbox.write(&format!("home/.config/huge/{index}.txt"), "x");
    }
    // Omarchy prepares the folders of browsers that are not even installed.
    sandbox.write("home/.config/maker/browser-beta/First Run", "");
    sandbox.write("home/.config/maker/browser-beta/Default/Preferences", "{}");
    // Units that packages enabled for every user.
    let wants = sandbox.home().join(".config/systemd/user/default.target.wants");
    std::fs::create_dir_all(&wants).unwrap();
    std::os::unix::fs::symlink("/usr/lib/systemd/user/a.service", wants.join("a.service")).unwrap();
    // An editor keeps its settings inside such a profile.
    sandbox.write("home/.config/Editor/Local State", "{}");
    sandbox.write("home/.config/Editor/User/settings.json", "{}");
    let expected = [".config/Editor/User/settings.json"];
    assert_eq!(labels(&offers(&sandbox), Group::Config), expected);
}

#[test]
fn offers_scripts_launchers_clones_and_the_screens_of_this_computer() {
    let sandbox = new_machine();
    sandbox.write("home/.local/bin/hello", "#!/bin/bash\necho hello\n");
    sandbox.write("home/.local/bin/binary", "\x7fELF\0");
    sandbox.write("home/.local/bin/lm", "#!/bin/bash\n");
    let icon = sandbox.write("home/.local/share/applications/icons/Mine.png", "png");
    let launcher = format!("[Desktop Entry]\nIcon={}\n", icon.display());
    sandbox.write("home/.local/share/applications/Mine.desktop", &launcher);
    sandbox.write("omarchy/applications/Shipped.desktop", "x");
    sandbox.write("home/.config/hypr/monitors.lua", "x");
    sandbox.write("home/.config/plugin/init.lua", "x");
    git(&sandbox, "home/.config/plugin", &["init", "-q"]);
    git(&sandbox, "home/.config/plugin", &["remote", "add", "origin", "https://example.com/plugin.git"]);
    let items = offers(&sandbox);
    assert_eq!(labels(&items, Group::Scripts), [".local/bin/hello"]);
    assert_eq!(labels(&items, Group::Launchers), ["Mine"]);
    assert_eq!(labels(&items, Group::RemovedLaunchers), ["Shipped"]);
    assert_eq!(labels(&items, Group::Host), [".config/hypr/monitors.lua"]);
    assert_eq!(labels(&items, Group::Clones), [".config/plugin"]);
    assert!(labels(&items, Group::Config).is_empty());

    let config = Config::parse(&text::write(&sandbox.ctx(), &items, "testhost").unwrap(), "x").unwrap();
    assert_eq!(config.hosts["testhost"].files, [".config/hypr/monitors.lua"]);
    assert_eq!(config.clones[0].url, "https://example.com/plugin.git");
    assert_eq!(config.packages.remove_launchers, ["Shipped"]);
    let icon = ".local/share/applications/icons/Mine.png".to_owned();
    assert!(config.files.track.contains(&icon), "{:?}", config.files.track);
}

#[test]
fn removed_packages_are_ticked_only_when_pacman_removed_them() {
    let sandbox = new_machine();
    sandbox.write("omarchy/install/omarchy-base.packages", "# base\nfd\ngone\nnever\n");
    sandbox.fake("pacman", "printf 'gone\\nnever\\n'; exit 127");
    sandbox.write("root/var/log/pacman.log", "[2026-01-01T00:00:00+0000] [ALPM] removed gone (1.0-1)\n");
    let items = offers(&sandbox);
    assert_eq!(labels(&items, Group::RemovedPackages), ["gone", "-never"]);
    assert_eq!(sandbox.calls("pacman"), ["-T fd gone never"]);
}

#[test]
fn what_is_not_ticked_is_not_recorded() {
    let sandbox = new_machine();
    sandbox.write("home/.config/own/a/b.conf", "x");
    sandbox.write("home/.config/own/a/token", "x");
    sandbox.write("home/.config/own/c.conf", "x");
    let mut items = offers(&sandbox);
    for item in &mut items {
        // Ticking a login does not put it into the files that are copied.
        item.ticked = matches!(item.group, Group::Config) || item.label == "zellij";
    }
    let text = text::write(&sandbox.ctx(), &items, "testhost").unwrap();
    let config = Config::parse(&text, "x").unwrap();
    assert_eq!(config.files.track, [".config/own/a/b.conf", ".config/own/c.conf"]);
    assert_eq!(config.packages.ignore, ["fd"]);
    assert!(!config.capture.theme && config.capture.services);
}

#[test]
fn launchers_of_another_region_were_not_removed() {
    let sandbox = new_machine();
    sandbox.write("home/.local/share/applications/Here.desktop", "x");
    for name in ["Here", "Gone", "Elsewhere"] {
        sandbox.write(&format!("omarchy/applications/{name}.desktop"), "x");
    }
    sandbox.write("omarchy/default/regions/global/applications", "# all\nHere\nGone # web app\n");
    sandbox.fake("omarchy-region", "echo global");
    assert_eq!(labels(&offers(&sandbox), Group::RemovedLaunchers), ["Gone"]);
}
