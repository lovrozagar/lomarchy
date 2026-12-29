//! Packages, lists, clones, installers and theme.

mod support;

use std::fs;

use support::{apply, backups, run, sandbox};

#[test]
fn child() {
    support::child();
}

fn lines(sandbox: &lm_core::testkit::Sandbox, path: &str) -> Vec<String> {
    let mut lines: Vec<_> = sandbox.read(path).lines().map(str::to_owned).collect();
    lines.sort();
    lines
}

#[test]
fn a_bad_package_costs_only_itself() {
    let sandbox = sandbox(
        r#"{ "version": 1, "packages": { "aurHelper": "paru" },
          "hosts": { "testhost": { "packages": ["driver", "aur-driver"] }, "other": { "packages": ["no"] } } }"#,
    );
    sandbox.write("repo/state/packages.txt", "a\nbad\nhere\nz\n");
    sandbox.write("repo/state/aur.txt", "aur-bad\naur-ok\n");
    sandbox.write("installed", "here\n");
    sandbox.write("broken", "bad\naur-bad\n");
    sandbox.write("only-aur", "aur-driver\n");
    let first = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(first.code, 1);
    assert_eq!(lines(&sandbox, "installed"), ["a", "aur-driver", "aur-ok", "driver", "here", "z"]);
    assert_eq!(sandbox.calls("sudo")[0], "pacman -S --needed --noconfirm a bad z driver");
    assert_eq!(sandbox.calls("paru")[0], "-S --needed --noconfirm --sudoloop aur-bad aur-ok aur-driver");
    assert!(sandbox.calls("yay").is_empty());
    let end = first.stderr.split("2 failed").nth(1).unwrap();
    assert!(end.contains("bad (error: target not found: bad)") && end.contains("aur-bad"), "{end}");

    sandbox.write("broken", "");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
}

#[test]
fn a_missing_aur_helper_does_not_stop_the_rest() {
    let sandbox = sandbox(
        r#"{ "version": 1, "files": { "track": ["a"] }, "installers": [{ "name": "i", "check": "test -e done", "run": "i.sh" }] }"#,
    );
    sandbox.write("repo/state/aur.txt", "x\n");
    sandbox.write("repo/i.sh", "touch done");
    sandbox.fake("yay", "exit 127");
    assert_eq!(apply(&sandbox, &[]), 1);
    assert!(sandbox.exists("home/done"));
}

#[test]
fn defaults_are_removed_unless_something_needs_them() {
    let sandbox = sandbox(
        r#"{ "version": 1, "packages": {
          "remove": [ { "name": "plain" }, { "name": "needed" }, { "name": "under-needed" }, { "name": "pair" },
            { "name": "own", "command": "echo gone >own; pacman -Rns own" }, { "name": "absent" }, { "name": "wanted" } ],
          "removeLaunchers": ["Some App", "Not Here"] },
          "hosts": { "testhost": { "packages": ["wanted"] } } }"#,
    );
    sandbox.write("installed", "plain\nneeded\nunder-needed\npair\nown\nuser\nwanted\n");
    sandbox.write("needs/needed", "user");
    sandbox.write("needs/under-needed", "needed");
    sandbox.write("needs/pair", "plain  own");
    sandbox.write("repo/state/packages.txt", "plain\n");
    sandbox.write("home/.local/share/applications/Some App.desktop", "x");
    sandbox.write("home/.local/share/applications/icons/Some App.png", "x");
    let first = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    assert_eq!(lines(&sandbox, "installed"), ["needed", "under-needed", "user", "wanted"]);
    assert_eq!(sandbox.read("home/own"), "gone\n");
    assert_eq!(sandbox.calls("sudo"), ["pacman -Rns --noconfirm plain pair"]);
    assert!(first.stdout.contains("needed stays, because user needs it"), "{}", first.stdout);
    assert!(!sandbox.exists("home/.local/share/applications/Some App.desktop"));
    assert!(!sandbox.exists("home/.local/share/applications/icons/Some App.png"));
    let kept = format!(
        "home/.local/state/lomarchy/backup/{}/home/.local/share/applications",
        backups(&sandbox)[0]
    );
    assert!(sandbox.exists(&format!("{kept}/Some App.desktop")));
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
}

#[test]
fn what_the_user_took_away_since_the_last_sync_stays_away() {
    let sandbox = sandbox(r#"{ "version": 1 }"#);
    sandbox.write("repo/state/packages.txt", "new\nremoved\n");
    let mut record = sandbox.ctx().record().unwrap();
    record.lists.insert(lm_core::state::List::Packages, ["removed".to_owned()].into());
    record.write().unwrap();
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 0);
    assert_eq!(lines(&sandbox, "installed"), ["new"]);
    assert!(run.stdout.contains("stay that way: removed"), "{}", run.stdout);
}

#[test]
fn services_groups_extensions_flatpaks_and_mise() {
    let sandbox = sandbox(r#"{ "version": 1, "files": { "track": [".config/mise"] } }"#);
    sandbox.write("repo/state/services.txt", "s.service\n");
    sandbox.write("repo/state/groups.txt", "docker\nmember\nunknown\n");
    sandbox.write("repo/state/vscode-extensions.txt", "a.Same\nb.new\nc.bad\n");
    sandbox.write("repo/state/flatpaks.txt", "org.example.App\norg.example.Here\n");
    sandbox.write("repo/home/.config/mise/config.toml", "x");
    sandbox.fake("id", "echo tester member");
    sandbox.fake("getent", "[[ $2 != unknown ]]");
    sandbox.fake("code", r#"case $1 in --list-extensions) echo a.same ;; *) [[ $2 != c.bad ]] ;; esac"#);
    sandbox.fake("flatpak", "[[ $1 == list ]] && echo org.example.Here; exit 0");
    sandbox.fake("mise", r#"if [[ $1 == install ]]; then touch "$HOME/tool"; else echo "later 1.0 (lazy) ~/mise.toml latest"; [[ -e $HOME/tool ]] || echo "node 24.1 (missing) ~/mise.toml latest"; fi"#);
    let dry = run(&sandbox, &["apply", "--dry-run"]).stdout;
    assert!(dry.contains("Install mise tools (1)"), "{dry}");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    assert_eq!(sandbox.read("enabled"), "s.service\n");
    assert_eq!(sandbox.calls("usermod"), ["-aG docker -- tester"]);
    let mut code = sandbox.calls("code");
    code.retain(|call| call != "--list-extensions");
    assert_eq!(code, ["--install-extension b.new", "--install-extension c.bad"]);
    let flatpak = sandbox.calls("flatpak");
    assert!(flatpak.iter().any(|call| call.ends_with("flathub org.example.App")), "{flatpak:?}");
    assert!(sandbox.exists("home/tool"));
    let end = run.stderr.split("2 failed").nth(1).unwrap();
    assert!(
        end.contains("group unknown does not exist") && end.contains("VS Code extension c.bad"),
        "{end}"
    );
}

#[test]
fn clones_finish_after_an_interruption() {
    let sandbox = sandbox("{ \"version\": 1 }");
    let source = sandbox.dir().join("source repo");
    let git = |args: &[&str]| {
        sandbox.ctx().cmd("git").arg("-C").arg(&source).args(args).run().unwrap();
    };
    fs::create_dir(&source).unwrap();
    git(&["init", "-q"]);
    git(&["commit", "-q", "--allow-empty", "-m", "x"]);
    sandbox.config(&format!(
        r#"{{ "version": 1, "clones": [
          {{ "path": "Code/my tool", "url": "{0}", "setup": "echo run >>log; test -e ok" }},
          {{ "path": "taken", "url": "{0}" }}, {{ "path": "bad", "url": "{0}-nope" }}, {{ "path": "last", "url": "{0}" }} ] }}"#,
        source.display()
    ));
    sandbox.write("home/taken/mine", "x");
    sandbox.write("home/Code/.my tool.lm-clone/half", "left by an interrupted clone");
    let first = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(first.code, 1);
    for text in ["setup of ~/Code/my tool", "~/taken: something else is there", "clone ~/bad"] {
        assert!(first.stderr.contains(text), "{text}: {}", first.stderr);
    }
    assert!(sandbox.exists("home/last/.git") && !sandbox.exists("home/Code/.my tool.lm-clone"));
    sandbox.write("home/Code/my tool/ok", "");
    apply(&sandbox, &[]);
    apply(&sandbox, &[]);
    assert_eq!(
        sandbox.read("home/Code/my tool/log"),
        "run\nrun\n",
        "setup ran until it worked, then never again"
    );
}

#[test]
fn installers_run_in_order_when_their_check_fails() {
    let sandbox = sandbox(
        r#"{ "version": 1, "installers": [
          { "name": "one", "check": "test -e one", "run": "installers/one.sh" },
          { "name": "by one", "check": "test -e two", "run": "installers/gone.sh" },
          { "name": "bad", "check": "test -e bad", "run": "installers/bad.sh" },
          { "name": "gone", "check": "false", "run": "installers/gone.sh" },
          { "name": "last", "check": "test -e last", "run": "installers/last.sh" } ] }"#,
    );
    sandbox.write("repo/installers/one.sh", "touch one two");
    sandbox.write("repo/installers/bad.sh", "exit 3");
    sandbox.write("repo/installers/last.sh", "touch last");
    let first = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(first.code, 1);
    assert!(sandbox.exists("home/last"));
    assert!(first.stderr.contains("2 failed"), "{}", first.stderr);

    let list = run(&sandbox, &["install", "list"]).stdout;
    assert!(list.contains("one     installed") && list.contains("bad     missing"), "{list}");
    let json: serde_json::Value =
        serde_json::from_str(&run(&sandbox, &["install", "list", "--json"]).stdout).unwrap();
    assert_eq!(json[0], serde_json::json!({ "name": "one", "installed": true }));
    assert_eq!(run(&sandbox, &["install", "run", "nope", "-y"]).code, 2);
    assert_eq!(run(&sandbox, &["install", "run", "one"]).code, 4);
    fs::remove_file(sandbox.home().join("last")).unwrap();
    assert_eq!(run(&sandbox, &["install", "run", "last", "--dry-run"]).code, 0);
    assert!(!sandbox.exists("home/last"));
    assert_eq!(run(&sandbox, &["install", "run", "last", "-y"]).code, 0);
    assert!(sandbox.exists("home/last"));
    assert_eq!(run(&sandbox, &["install", "run", "-y"]).code, 1);
}

const OMARCHY: &str = r#"dir="$HOME/.local/state/omarchy/current"
case "$1 $2" in
  "theme set") echo "$3" >"$dir/theme.name"; ln -sfn "$HOME/default.png" "$dir/background" ;;
  "theme bg") ln -sfn "$4" "$dir/background" ;;
esac"#;

#[test]
fn theme_and_wallpaper() {
    let sandbox = sandbox(r#"{ "version": 1, "files": { "track": ["my wall.png"] } }"#);
    sandbox.fake("omarchy", OMARCHY);
    sandbox.write("home/.local/state/omarchy/current/theme.name", "stock\n");
    sandbox.write("repo/state/theme.txt", "Deep Blue\n");
    sandbox.write("repo/state/background.txt", "~/my wall.png\n");
    sandbox.write("repo/home/my wall.png", "x");
    assert_eq!(apply(&sandbox, &[]), 0);
    let wall = sandbox.home().join("my wall.png").display().to_string();
    assert_eq!(sandbox.calls("omarchy"), ["theme set Deep Blue".into(), format!("theme bg set {wall}")]);
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
    assert_eq!(sandbox.calls("omarchy").len(), 2);

    // Changed here since the last sync, so it stays.
    let mut record = sandbox.ctx().record().unwrap();
    record.lists.insert(lm_core::state::List::Theme, ["Deep Blue".to_owned()].into());
    record.lists.insert(lm_core::state::List::Background, ["~/my wall.png".to_owned()].into());
    record.write().unwrap();
    sandbox.write("home/.local/state/omarchy/current/theme.name", "Mine\n");
    assert_eq!(run(&sandbox, &["apply"]).code, 0);
    assert_eq!(sandbox.calls("omarchy").len(), 2);

    sandbox.write("repo/state/background.txt", "~/nope.png\n");
    assert_eq!(run(&sandbox, &["apply"]).code, 1);
}

#[test]
fn a_failed_apply_prints_one_json_value() {
    let sandbox = sandbox(r#"{ "version": 1 }"#);
    sandbox.write("repo/state/packages.txt", "bad\n");
    sandbox.write("broken", "bad\n");
    let run = run(&sandbox, &["apply", "--yes", "--json"]);
    assert_eq!(run.code, 1);
    let value: serde_json::Value = serde_json::from_str(&run.stdout).unwrap();
    assert_eq!(value["failed"].as_array().unwrap().len(), 1);
}
