use super::*;

#[test]
fn a_matching_machine_is_in_sync() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#"".bashrc""#);
    sandbox.write("home/.bashrc", "x");
    save(&sandbox);
    let run = output(&sandbox, &["status"]);
    assert_eq!((run.code, run.stdout.trim()), (0, "This machine matches the repo."));
    let value = json(&sandbox, &["status"]);
    assert_eq!(value["inSync"], true);
    assert_eq!(value["files"].as_array().unwrap().len(), 0);
}

#[test]
fn it_says_which_side_changed() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    for name in ["same", "here", "gone", "repo", "both", "dropped"] {
        sandbox.write(&format!("home/d/{name}"), "1");
    }
    save(&sandbox);
    sandbox.write("home/d/here", "2");
    remove(&sandbox, "home/d/gone");
    sandbox.write("home/d/plugin new/ž", "1");
    sandbox.write("repo/home/d/repo", "2");
    sandbox.write("repo/home/d/added", "2");
    remove(&sandbox, "repo/home/d/dropped");
    sandbox.write("home/d/both", "2");
    sandbox.write("repo/home/d/both", "3");

    let value = json(&sandbox, &["status"]);
    let files: Vec<_> = value["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| ["path", "side", "change"].map(|key| file[key].as_str().unwrap().to_owned()))
        .collect();
    let expected = [
        ["~/d/added", "repo", "new"],
        ["~/d/both", "both", "changed"],
        ["~/d/dropped", "repo", "deleted"],
        ["~/d/gone", "here", "deleted"],
        ["~/d/here", "here", "changed"],
        ["~/d/plugin new/ž", "here", "new"],
        ["~/d/repo", "repo", "changed"],
    ];
    assert_eq!(files, expected.map(|row| row.map(str::to_owned)));
    let run = output(&sandbox, &["status"]);
    assert_eq!(run.code, 3);
    for text in ["not saved yet", "lm apply", "both sides", "~/d/plugin new/ž"] {
        assert!(run.stdout.contains(text), "{text}: {}", run.stdout);
    }
}

#[test]
fn large_files_and_unpushed_commits_are_mentioned_but_are_not_differences() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "save": { "maxFileSize": "1KB" }, "files": { "track": ["d"] } }"#);
    sandbox.add_remote();
    sandbox.write("home/d/big", &"x".repeat(2000));
    assert_eq!(lm(&sandbox, &["save", "--no-push"]), 0);
    sandbox.git(&["commit", "-q", "--allow-empty", "-m", "local"]);
    let run = output(&sandbox, &["status"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains("~/d/big") && run.stdout.contains("not pushed"), "{}", run.stdout);
    let value = json(&sandbox, &["status"]);
    assert_eq!(
        (&value["tooLarge"][0]["path"], &value["tooLarge"][0]["size"]),
        (&"~/d/big".into(), &2000.into())
    );
    assert_eq!(value["unpushed"], 1);
}

#[test]
fn a_repo_without_a_server_has_nothing_waiting_to_be_pushed() {
    let sandbox = Sandbox::new();
    sandbox.commit("one");
    assert_eq!(json(&sandbox, &["status"])["unpushed"], 0);
}

#[test]
fn lists_show_what_was_added_and_removed_on_each_side() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base shell keep old", "");
    save(&sandbox);
    packages(&sandbox, "base shell keep new dependency", "");
    // As a dependency it is installed but not listed as asked for.
    sandbox.fake(
        "pacman",
        r#"case "$1" in
  -Qqen) printf '%s\n' base shell keep new ;;
  -Qqem) exit 1 ;;
  -T) shift; printf '%s\n' "$@" | grep -vxF dependency && exit 127; exit 0 ;;
esac"#,
    );
    sandbox.write("repo/state/packages.txt", "keep\nold\ntheirs\ndependency\n");
    let value = json(&sandbox, &["status"]);
    let lists: Vec<_> = value["lists"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| ["list", "item", "side", "change"].map(|key| item[key].as_str().unwrap().to_owned()))
        .collect();
    let expected = [
        ["packages", "new", "here", "new"],
        ["packages", "old", "here", "deleted"],
        ["packages", "theirs", "repo", "new"],
    ];
    assert_eq!(lists, expected.map(|row| row.map(str::to_owned)));
    assert_eq!(lm(&sandbox, &["status"]), 3);
}

#[test]
fn what_another_machine_removed_is_shown_and_is_no_difference() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base shell keep old", "");
    save(&sandbox);
    sandbox.write("repo/state/packages.txt", "keep\n");
    let run = output(&sandbox, &["status"]);
    assert_eq!(run.code, 0, "{}", run.stdout);
    assert!(run.stdout.contains("still here") && run.stdout.contains("packages: - old"));
    let value = json(&sandbox, &["status"]);
    assert_eq!((&value["inSync"], &value["leftover"][0]["item"]), (&true.into(), &"old".into()));
    // Saving here does not bring it back.
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "keep\n");
}

#[test]
fn unreadable_files_are_shown_and_left_alone() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    let file = sandbox.write("home/d/a", "1");
    save(&sandbox);
    std::fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    let value = json(&sandbox, &["status"]);
    assert_eq!((&value["inSync"], &value["unreadable"][0]["path"]), (&true.into(), &"~/d/a".into()));
    let run = output(&sandbox, &["save"]);
    assert!(run.code == 0 && run.stderr.contains("cannot be read"), "{}", run.stderr);
    assert_eq!(sandbox.read("repo/home/d/a"), "1");
    assert_eq!(lm(&sandbox, &["track", "~/d/a"]), 2);
}

#[test]
fn an_invalid_config_is_a_usage_error() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "nope": 1 }"#);
    for command in ["status", "diff", "save"] {
        let run = output(&sandbox, &[command]);
        assert_eq!(run.code, 2);
        assert!(run.stderr.contains("lomarchy.jsonc:1"), "{}", run.stderr);
    }
}

#[test]
fn diff_shows_text_and_says_binary() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d", "e""#);
    sandbox.write("home/d/text", "one\ntwo\n");
    sandbox.write("home/d/data", "a\0b");
    sandbox.write("home/e", "1");
    save(&sandbox);
    sandbox.write("home/d/text", "one\nthree\n");
    sandbox.write("home/d/data", "a\0c");
    sandbox.write("home/e", "2");
    let run = output(&sandbox, &["diff"]);
    assert_eq!(run.code, 3);
    for text in ["-two", "+three", " one", "binary", "~/e"] {
        assert!(run.stdout.contains(text), "{text}: {}", run.stdout);
    }
    assert!(!run.stdout.contains('\0') && !run.stdout.contains('\x1b'));

    let home = sandbox.home().join("d").display().to_string();
    for path in ["~/d", "d", home.as_str(), "d/"] {
        let run = output(&sandbox, &["diff", path]);
        assert!(run.stdout.contains("+three") && !run.stdout.contains("~/e"), "{}", run.stdout);
    }
    assert_eq!(lm(&sandbox, &["diff", "~/not-tracked"]), 2);
    assert_eq!(json(&sandbox, &["diff", "d/text"])[0]["path"], "~/d/text");

    save(&sandbox);
    assert_eq!(lm(&sandbox, &["diff"]), 0);
    assert_eq!(lm(&sandbox, &["diff", "d/text"]), 0);
}

#[test]
fn diff_never_shows_a_secret() {
    let sandbox = Sandbox::new();
    sandbox
        .config(r#"{ "version": 1, "files": { "track": ["d"] }, "secrets": { "track": ["d/token"] } }"#);
    sandbox.write("home/d/token", "hunter2");
    sandbox.write("home/d/a", "plain");
    let run = output(&sandbox, &["diff"]);
    assert!(run.stdout.contains("plain") && !run.stdout.contains("hunter2"));
    let status = json(&sandbox, &["status"]);
    assert!(!status["files"].to_string().contains("d/token"));
    assert_eq!(status["secrets"][0]["path"], "d/token");
}

#[test]
fn diff_names_files_that_leave_the_repo() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    sandbox.write("home/d/a", "1");
    sandbox.write("home/d/token", "hunter2");
    sandbox.write("home/d/x.log", "1");
    save(&sandbox);
    sandbox.config(
        r#"{ "version": 1, "files": { "track": ["d"], "ignore": ["*.log"] },
             "secrets": { "track": ["d/token"] } }"#,
    );
    let run = output(&sandbox, &["diff"]);
    assert_eq!(run.code, 3);
    assert!(run.stdout.contains("~/d/x.log") && run.stdout.contains("~/d/token"), "{}", run.stdout);
    assert!(!run.stdout.contains("hunter2"));
    let run = output(&sandbox, &["diff", "~/d/a"]);
    assert_eq!((run.code, run.stdout.contains("x.log")), (0, false));
}

#[test]
fn diff_names_links_and_modes() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""link", "script""#);
    std::os::unix::fs::symlink("one", sandbox.home().join("link")).unwrap();
    let script = sandbox.write("home/script", "x");
    save(&sandbox);
    remove(&sandbox, "home/link");
    std::os::unix::fs::symlink("two", sandbox.home().join("link")).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let run = output(&sandbox, &["diff"]);
    for text in ["link to one", "link to two", "executable"] {
        assert!(run.stdout.contains(text), "{text}: {}", run.stdout);
    }
}
