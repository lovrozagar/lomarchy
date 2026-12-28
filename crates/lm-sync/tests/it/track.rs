use super::*;

fn tracked(sandbox: &Sandbox, key: &str) -> Vec<String> {
    let value = sandbox.ctx().config_file().unwrap().get(key).unwrap();
    serde_json::from_value(value).unwrap()
}

fn refused(sandbox: &Sandbox, args: &[&str], reason: &str) {
    let before = sandbox.read("repo/lomarchy.jsonc");
    let run = output(sandbox, args);
    assert_eq!(run.code, 2, "{args:?}: {}{}", run.stdout, run.stderr);
    assert!(run.stderr.contains(reason), "{args:?}: {}", run.stderr);
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), before);
}

#[test]
fn every_way_to_write_a_path() {
    let mut sandbox = Sandbox::new();
    sandbox.config("{\n  // mine\n  \"version\": 1\n}\n");
    for name in ["a", "b", "c", "work/d", "work/e f"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    let absolute = sandbox.home().join("b").display().to_string();
    for path in ["~/a", &absolute, "c"] {
        assert_eq!(lm(&sandbox, &["track", path]), 0);
    }
    let folder = sandbox.home().join("work").display().to_string();
    sandbox.set_env("PWD", &folder);
    for path in ["./d", "../work/e f", "../c"] {
        assert_eq!(lm(&sandbox, &["track", path]), 0);
    }
    assert_eq!(tracked(&sandbox, "files.track"), ["a", "b", "c", "work/d", "work/e f"]);
    assert!(sandbox.read("repo/lomarchy.jsonc").contains("// mine"));
    assert_eq!(sandbox.read("repo/home/work/e f"), "1");
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn system_and_host_files() {
    let sandbox = Sandbox::new();
    sandbox.write("root/etc/x", "1");
    sandbox.write("root/etc/y", "1");
    sandbox.write("home/screen", "1");
    assert_eq!(lm(&sandbox, &["track", "/etc/x"]), 0);
    assert_eq!(lm(&sandbox, &["track", "/etc/y", "--host"]), 0);
    assert_eq!(lm(&sandbox, &["track", "--host", "~/screen"]), 0);
    assert_eq!(tracked(&sandbox, "system.track"), ["/etc/x"]);
    assert_eq!(tracked(&sandbox, "hosts.testhost.system"), ["/etc/y"]);
    assert_eq!(tracked(&sandbox, "hosts.testhost.files"), ["screen"]);
    assert_eq!(sandbox.read("repo/system/etc/x"), "1");
    assert_eq!(sandbox.read("repo/hosts/testhost/system/etc/y"), "1");
    assert_eq!(sandbox.read("repo/hosts/testhost/home/screen"), "1");

    for path in ["/etc/x", "/etc/y", "~/screen"] {
        assert_eq!(lm(&sandbox, &["untrack", path]), 0, "{path}");
    }
    assert!(!sandbox.exists("repo/system") && !sandbox.exists("repo/hosts"));
    assert!(sandbox.exists("root/etc/x") && sandbox.exists("home/screen"));
}

#[test]
fn a_host_name_with_dots() {
    let sandbox = Sandbox::new();
    sandbox.write("home/a", "1");
    sandbox.config(r#"{ "version": 1, "hosts": { "box.example.com": { "packages": ["p"] } } }"#);
    assert_eq!(lm(&sandbox, &["track", "a", "--host=box.example.com"]), 0);
    let config = sandbox.ctx().config().unwrap();
    let host = &config.hosts["box.example.com"];
    assert_eq!((&host.files, &host.packages), (&vec!["a".to_owned()], &vec!["p".to_owned()]));
    assert!(sandbox.exists("repo/hosts/box.example.com/home/a"));
    assert_eq!(lm(&sandbox, &["--host", "box.example.com", "untrack", "a"]), 0);
    assert!(sandbox.ctx().config().unwrap().hosts["box.example.com"].files.is_empty());
}

#[test]
fn what_cannot_be_tracked() {
    let mut sandbox = Sandbox::new();
    refused(&sandbox, &["track", "~/missing"], "does not exist");
    refused(&sandbox, &["track", "~"], "home folder");
    refused(&sandbox, &["track", "/"], "whole");
    let repo = sandbox.repo().display().to_string();
    refused(&sandbox, &["track", &repo], "config repo");
    refused(&sandbox, &["track", &format!("{repo}/lomarchy.jsonc")], "config repo");
    refused(&sandbox, &["track", sandbox.dir().to_str().unwrap()], "config repo");
    refused(&sandbox, &["track", "~/.config/lomarchy"], "this machine");
    sandbox.config(r#"{ "version": 1, "secrets": { "track": ["s"] } }"#);
    sandbox.write("home/s", "1");
    refused(&sandbox, &["track", "~/s"], "secret");
    sandbox.config(r#"{ "version": 1, "save": { "maxFileSize": "1KB" } }"#);
    sandbox.write("home/big", &"x".repeat(2000));
    refused(&sandbox, &["track", "~/big"], "maxFileSize");
    sandbox.set_env("PWD", "/");
    refused(&sandbox, &["track", "~/../../nope"], "does not exist");
}

#[test]
fn credentials_go_to_lm_secret() {
    let sandbox = Sandbox::new();
    let token = format!("ghp_{}", "a1B2".repeat(9));
    sandbox.write("home/.ssh/id_ed25519", "x");
    sandbox.write("home/.ssh/config", "Host *\n");
    sandbox.write("home/.netrc", "x");
    sandbox.write("home/app/settings", &format!("t={token}"));
    for path in ["~/.ssh/id_ed25519", "~/.ssh", "~/.netrc", "~/app", "~/app/settings"] {
        refused(&sandbox, &["track", path], "lm secret add");
    }
    assert!(!sandbox.exists("repo/home"));
    assert_eq!(lm(&sandbox, &["track", "~/.ssh/config"]), 0);
    sandbox.config(r#"{ "version": 1, "secrets": { "track": ["app/settings"] } }"#);
    sandbox.write("home/app/other", "x");
    assert_eq!(lm(&sandbox, &["track", "~/app"]), 0);
    assert!(sandbox.exists("repo/home/app/other") && !sandbox.exists("repo/home/app/settings"));
}

#[test]
fn tracking_again_chooses_the_version_here() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    for name in ["mine", "both", "gone", "theirs"] {
        sandbox.write(&format!("home/d/{name}"), "1");
    }
    save(&sandbox);
    sandbox.write("home/d/both", "2");
    sandbox.write("repo/home/d/both", "3");
    remove(&sandbox, "home/d/gone");
    sandbox.write("repo/home/d/gone", "3");
    sandbox.write("repo/home/d/theirs", "3");
    let before = sandbox.read("repo/lomarchy.jsonc");
    assert_eq!(lm(&sandbox, &["track", "d/both"]), 0);
    assert_eq!(sandbox.read("repo/home/d/both"), "2");
    assert_eq!(lm(&sandbox, &["save"]), 1);
    assert_eq!(lm(&sandbox, &["track", "d/gone"]), 0);
    assert!(!sandbox.exists("repo/home/d/gone"));
    assert_eq!(lm(&sandbox, &["track", "d"]), 0);
    assert_eq!(sandbox.read("repo/home/d/theirs"), "3", "a newer version is not overwritten");
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), before);
    save(&sandbox);
}

#[test]
fn an_ignored_file_can_be_tracked_by_name() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "files": { "track": ["d"], "ignore": ["*.log"] } }"#);
    sandbox.write("home/d/x.log", "1");
    assert_eq!(lm(&sandbox, &["track", "d/x.log"]), 0);
    assert_eq!(tracked(&sandbox, "files.track"), ["d", "d/x.log"]);
    assert!(sandbox.exists("repo/home/d/x.log"));
}

#[test]
fn untrack_keeps_the_live_file() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": ["d/", "d/kept", "other"] }, "system": { "patches": ["fix"] } }"#,
    );
    for name in ["d/a", "d/kept", "other"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    save(&sandbox);
    refused(&sandbox, &["untrack", "~/d/a"], "files.ignore");
    refused(&sandbox, &["untrack", "~/nope"], "not tracked");
    refused(&sandbox, &["untrack", "/usr/local/bin/fix"], "system.patches");
    assert_eq!(lm(&sandbox, &["untrack", "~/d"]), 0);
    assert_eq!(tracked(&sandbox, "files.track"), ["d/kept", "other"]);
    assert!(sandbox.exists("home/d/a") && !sandbox.exists("repo/home/d/a"));
    assert!(sandbox.exists("repo/home/d/kept"));
    let record = sandbox.ctx().record().unwrap();
    assert!(!record.files.contains_key("home:d/a") && record.files.contains_key("home:d/kept"));
    save(&sandbox);
    assert!(!committed(&sandbox).contains(&"home/d/a".into()));
}

#[test]
fn untrack_asks_when_the_repo_has_the_only_copy() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("repo/home/a", "1");
    assert_eq!(lm(&sandbox, &["untrack", "a"]), 4);
    assert!(sandbox.exists("repo/home/a") && tracked(&sandbox, "files.track") == ["a"]);
    assert_eq!(lm(&sandbox, &["--yes", "untrack", "a"]), 0);
    assert!(!sandbox.exists("repo/home/a"));
}

#[test]
fn a_dry_run_changes_nothing() {
    let sandbox = Sandbox::new();
    sandbox.write("home/a", "1");
    let before = sandbox.read("repo/lomarchy.jsonc");
    let run = output(&sandbox, &["--dry-run", "track", "a"]);
    assert!(run.code == 0 && run.stdout.contains("~/a"), "{}", run.stdout);
    assert!(!sandbox.exists("repo/home") && sandbox.read("repo/lomarchy.jsonc") == before);
    assert_eq!(lm(&sandbox, &["track", "a"]), 0);
    let before = sandbox.read("repo/lomarchy.jsonc");
    assert_eq!(lm(&sandbox, &["--dry-run", "untrack", "a"]), 0);
    assert!(sandbox.exists("repo/home/a") && sandbox.read("repo/lomarchy.jsonc") == before);
}

#[test]
fn json_names_what_was_copied() {
    let sandbox = Sandbox::new();
    sandbox.write("home/d/a", "1");
    let value = json(&sandbox, &["track", "d"]);
    assert_eq!((&value["path"], &value["files"][0]["path"]), (&"~/d".into(), &"~/d/a".into()));
    assert_eq!(json(&sandbox, &["untrack", "d"])["path"], "~/d");
}
