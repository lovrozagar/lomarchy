use std::os::unix::fs::{PermissionsExt, symlink};

use super::*;

#[test]
fn it_copies_commits_and_remembers() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": [".config/my app", ".bashrc"] },
          "system": { "track": ["/etc/x.conf"] },
          "hosts": { "testhost": { "files": [".config/my app/screen"] } } }"#,
    );
    sandbox.write("home/.config/my app/š đ", "1");
    sandbox.write("home/.config/my app/screen", "1");
    sandbox.write("home/.bashrc", "1");
    sandbox.write("root/etc/x.conf", "1");
    assert_eq!(lm(&sandbox, &["save", "first", "one"]), 0);
    assert_eq!(sandbox.git(&["log", "-1", "--format=%s"]), "first one");
    let files = committed(&sandbox);
    for name in [
        "home/.bashrc",
        "home/.config/my app/š đ",
        "hosts/testhost/home/.config/my app/screen",
        "lomarchy.jsonc",
        "system/etc/x.conf",
    ] {
        assert!(files.contains(&name.to_owned()), "{name}: {files:?}");
    }
    assert!(!files.contains(&"home/.config/my app/screen".to_owned()));
    let record = sandbox.ctx().record().unwrap();
    assert_eq!(record.files.len(), 4);
    assert_eq!(record.commit, Some(sandbox.git(&["rev-parse", "HEAD"])));

    remove(&sandbox, "home/.config/my app/š đ");
    save(&sandbox);
    assert!(!sandbox.exists("repo/home/.config/my app"), "empty folders go too");
    assert_eq!(sandbox.ctx().record().unwrap().files.len(), 3);

    let head = sandbox.git(&["rev-parse", "HEAD"]);
    save(&sandbox);
    assert_eq!(sandbox.git(&["rev-parse", "HEAD"]), head, "nothing changed");
}

#[test]
fn the_default_message_names_the_host_and_time() {
    let sandbox = Sandbox::new();
    save(&sandbox);
    let subject = sandbox.git(&["log", "-1", "--format=%s"]);
    let time = subject.strip_prefix("save from testhost ").unwrap();
    chrono::NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M").unwrap();
}

#[test]
fn a_first_save_on_a_matching_machine_works() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("home/a", "1");
    sandbox.write("repo/home/a", "1");
    save(&sandbox);
    assert!(sandbox.ctx().record().unwrap().files.contains_key("home:a"));
}

#[test]
fn a_fresh_laptop_removes_nothing() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d", "other""#);
    sandbox.write("repo/home/d/a", "1");
    sandbox.write("repo/home/other", "1");
    sandbox.write("home/d/mine", "1");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("lm apply"), "{}", run.stdout);
    assert!(sandbox.exists("repo/home/d/a") && sandbox.exists("repo/home/other"));
    assert!(sandbox.exists("repo/home/d/mine") && !sandbox.exists("home/other"));
    assert_eq!(sandbox.ctx().record().unwrap().files.len(), 1);
}

#[test]
fn a_file_changed_on_both_sides_stops_before_any_write() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a", "b""#);
    sandbox.write("home/a", "mine");
    sandbox.write("home/b", "mine");
    sandbox.write("repo/home/b", "theirs");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 1);
    for text in ["~/b", "lm diff", "lm apply", "lm track"] {
        assert!(run.stderr.contains(text), "{text}: {}", run.stderr);
    }
    assert!(!sandbox.exists("repo/home/a") && sandbox.ctx().git().unwrap().head().is_none());
    assert!(!sandbox.exists("home/.local/state/lomarchy/sync.json"));

    assert_eq!(lm(&sandbox, &["track", "~/b"]), 0);
    save(&sandbox);
    assert_eq!(sandbox.read("repo/home/b"), "mine");
}

#[test]
fn a_change_in_the_repo_is_left_for_apply() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("home/a", "1");
    save(&sandbox);
    sandbox.write("repo/home/a", "2");
    save(&sandbox);
    save(&sandbox);
    assert_eq!((sandbox.read("repo/home/a"), sandbox.read("home/a")), ("2".into(), "1".into()));
}

#[test]
fn a_deleted_tracked_folder_is_deleted_and_named() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    sandbox.write("home/d/a", "1");
    sandbox.write("home/d/sub/b", "1");
    save(&sandbox);
    remove(&sandbox, "home/d");
    sandbox.write("repo/home/d/theirs", "1");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("~/d") && run.stderr.contains("lm untrack"), "{}", run.stderr);
    assert!(!sandbox.exists("repo/home/d/a") && sandbox.exists("repo/home/d/theirs"));
}

#[test]
fn links_are_copied_as_links() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d", "dirlink", "broken""#);
    sandbox.write("home/real/a", "1");
    sandbox.write("home/d/x", "1");
    symlink("../real", sandbox.home().join("d/link")).unwrap();
    symlink("real", sandbox.home().join("dirlink")).unwrap();
    symlink("nowhere", sandbox.home().join("broken")).unwrap();
    save(&sandbox);
    for name in ["d/link", "dirlink", "broken"] {
        assert!(sandbox.repo().join("home").join(name).is_symlink(), "{name}");
    }
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn a_link_that_became_a_folder_and_back() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    let real = sandbox.write("home/real/a", "1");
    sandbox.write("home/d/x", "1");
    let link = sandbox.home().join("d/sub");
    symlink(real.parent().unwrap(), &link).unwrap();
    save(&sandbox);

    std::fs::remove_file(&link).unwrap();
    sandbox.write("home/d/sub/a", "1");
    save(&sandbox);
    assert!(sandbox.repo().join("home/d/sub").symlink_metadata().unwrap().is_dir());
    assert_eq!(sandbox.read("repo/home/d/sub/a"), "1");
    assert_eq!(lm(&sandbox, &["status"]), 0);
    assert!(sandbox.exists("home/real/a"), "nothing is written through the link");

    remove(&sandbox, "home/d/sub");
    symlink(real.parent().unwrap(), &link).unwrap();
    save(&sandbox);
    assert!(sandbox.repo().join("home/d/sub").is_symlink());
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn a_file_in_the_way_of_an_unapplied_folder_stops() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d", "e""#);
    sandbox.write("home/d", "a file here");
    sandbox.write("repo/home/d/theirs", "1");
    sandbox.write("home/e", "1");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("~/d"), "{}", run.stderr);
    assert!(!sandbox.exists("repo/home/e"));
}

#[test]
fn newly_ignored_files_leave_the_repo() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    for name in ["d/a", "d/x.log", "d/cache/one", "d/cache/kept"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    save(&sandbox);
    sandbox.config(
        r#"{ "version": 1, "files": { "track": ["d", "d/cache/kept"], "ignore": ["*.log", "cache/"] } }"#,
    );
    assert_eq!(lm(&sandbox, &["status"]), 3);
    save(&sandbox);
    let files = committed(&sandbox);
    assert!(files.contains(&"home/d/a".into()) && files.contains(&"home/d/cache/kept".into()));
    assert!(!files.contains(&"home/d/x.log".into()) && !files.contains(&"home/d/cache/one".into()));
    assert!(sandbox.exists("home/d/x.log"));
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn files_that_grew_too_large_stay_as_they_are() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "save": { "maxFileSize": "1KB" }, "files": { "track": ["d"] } }"#);
    sandbox.write("home/d/a", "small");
    save(&sandbox);
    sandbox.write("home/d/a", &"x".repeat(2000));
    let run = output(&sandbox, &["save"]);
    assert!(run.code == 0 && run.stderr.contains("~/d/a"), "{}", run.stderr);
    assert_eq!(sandbox.read("repo/home/d/a"), "small");
    sandbox.write("home/d/a", "small again");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/home/d/a"), "small again");
}

#[test]
fn system_files_are_stored_readable() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "system": { "track": ["/etc/a", "/usr/local/bin/b"] } }"#);
    let a = sandbox.write("root/etc/a", "1");
    let b = sandbox.write("root/usr/local/bin/b", "1");
    std::fs::set_permissions(a, PermissionsExt::from_mode(0o400)).unwrap();
    std::fs::set_permissions(b, PermissionsExt::from_mode(0o700)).unwrap();
    save(&sandbox);
    let mode = |path: &str| {
        sandbox.repo().join("system").join(path).metadata().unwrap().permissions().mode() & 0o777
    };
    assert_eq!((mode("etc/a"), mode("usr/local/bin/b")), (0o644, 0o744));
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn a_dry_run_only_tells() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("home/a", "1");
    let run = output(&sandbox, &["--dry-run", "save"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("~/a"), "{}", run.stdout);
    assert!(!sandbox.exists("repo/home") && !sandbox.exists("repo/state"));
    assert!(!sandbox.exists("home/.local/state/lomarchy"));
    assert!(sandbox.ctx().git().unwrap().head().is_none());
}

#[test]
fn no_commit_only_copies() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("home/a", "1");
    assert_eq!(lm(&sandbox, &["save", "--no-commit"]), 0);
    assert!(sandbox.exists("repo/home/a") && sandbox.ctx().git().unwrap().head().is_none());
    assert_eq!(sandbox.git(&["diff", "--cached", "--name-only"]), "");
    save(&sandbox);
    assert!(committed(&sandbox).contains(&"home/a".into()));
}

#[test]
fn json_is_one_value() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a""#);
    sandbox.write("home/a", "1");
    let value = json(&sandbox, &["save"]);
    assert_eq!(value["files"][0]["path"], "~/a");
    assert_eq!(value["commit"], sandbox.git(&["rev-parse", "HEAD"]).as_str());
    assert_eq!(value["push"], "no-upstream");
}

#[test]
fn an_interrupted_save_can_run_again() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    sandbox.write("home/d/a", "1");
    sandbox.write("home/d/b", "1");
    save(&sandbox);
    // Killed after copying one file, deleting another and starting a third.
    sandbox.write("home/d/a", "2");
    sandbox.write("repo/home/d/a", "2");
    remove(&sandbox, "home/d/b");
    remove(&sandbox, "repo/home/d/b");
    sandbox.write("repo/home/d/.c.lm-123-4", "half");
    sandbox.write("repo/.git/lm-index.lock", "");
    save(&sandbox);
    assert!(!sandbox.exists("repo/home/d/.c.lm-123-4"));
    assert_eq!(sandbox.git(&["status", "--porcelain"]), "");
    // The deleted file is forgotten, so another machine may bring it back.
    sandbox.write("repo/home/d/b", "1");
    save(&sandbox);
    assert!(sandbox.exists("repo/home/d/b"));
}

#[test]
fn two_saves_do_not_run_at_once() {
    let sandbox = Sandbox::new();
    let lock = std::fs::File::create(sandbox.write("home/.local/state/lomarchy/lock", "")).unwrap();
    lock.lock().unwrap();
    let run = output(&sandbox, &["save"]);
    assert!(run.code == 1 && run.stderr.contains("another lm"), "{}", run.stderr);
    drop(lock);
    save(&sandbox);
}

#[test]
fn git_folders_the_repo_itself_and_this_machines_file_are_never_copied() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#"".config", "work""#);
    sandbox.write("home/.config/editor/.git/config", "x");
    sandbox.write("home/.config/editor/init", "x");
    // Git would skip this file because of the .gitignore next to it.
    sandbox.write("home/.config/editor/.gitignore", "lock\n");
    sandbox.write("home/.config/editor/lock", "x");
    let inside = sandbox.home().join("work/config");
    std::fs::create_dir_all(sandbox.home().join("work")).unwrap();
    std::fs::rename(sandbox.repo(), &inside).unwrap();
    symlink(&inside, sandbox.repo()).unwrap();
    let mut machine = sandbox.ctx().machine().unwrap().unwrap();
    machine.repo = inside.clone();
    sandbox.ctx().write_machine(&machine).unwrap();
    sandbox.write("home/work/note", "x");

    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("~/.config/editor") && run.stderr.contains("clones"), "{}", run.stderr);
    let mut files = committed(&sandbox);
    files.retain(|name| !name.starts_with("state/"));
    let expected = [
        "home/.config/editor/.gitignore",
        "home/.config/editor/init",
        "home/.config/editor/lock",
        "home/work/note",
        "lomarchy.jsonc",
    ];
    assert_eq!(files, expected);
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn a_file_that_became_a_secret_leaves_the_repo() {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""d""#);
    sandbox.write("home/d/token", "1");
    sandbox.write("home/d/a", "1");
    save(&sandbox);
    sandbox
        .config(r#"{ "version": 1, "files": { "track": ["d"] }, "secrets": { "track": ["d/token"] } }"#);
    let key = age::pq::Identity::generate().to_public();
    sandbox.write("repo/secrets/recipient.txt", &format!("{key}\n"));
    sandbox.write("repo/secrets/key.age", "age-encryption.org/v1\n-> scrypt x 18\nabc\n");
    save(&sandbox);
    assert!(sandbox.exists("repo/secrets/files/d/token.age"));
    assert!(!sandbox.exists("repo/home/d/token") && sandbox.exists("home/d/token"));
}

#[test]
fn without_a_key_everything_but_the_secrets_is_saved() {
    let sandbox = Sandbox::new();
    sandbox
        .config(r#"{ "version": 1, "files": { "track": ["a"] }, "secrets": { "track": ["token"] } }"#);
    sandbox.write("home/a", "1");
    sandbox.write("home/token", "hunter2");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("lm secret init makes one"), "{}", run.stderr);
    assert!(sandbox.exists("repo/home/a"));
    assert!(!sandbox.exists("repo/secrets") && !sandbox.exists("repo/home/token"));
}

#[test]
fn clones_with_unsaved_work_are_mentioned() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "clones": [
          { "path": "dirty", "url": "u" }, { "path": "ahead", "url": "u" },
          { "path": "quiet", "url": "u", "warnUnpushed": false }, { "path": "missing", "url": "u" } ] }"#,
    );
    for name in ["dirty", "ahead", "quiet"] {
        let dir = sandbox.home().join(name);
        sandbox.git(&["init", "-q", dir.to_str().unwrap()]);
        sandbox.ctx().git_at(&dir).text(&["commit", "-q", "--allow-empty", "-m", "x"]).unwrap();
    }
    sandbox.write("home/dirty/new", "x");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("~/dirty has uncommitted"), "{}", run.stderr);
    assert!(run.stderr.contains("~/ahead has 1 commit"), "{}", run.stderr);
    assert!(!run.stderr.contains("quiet") && !run.stderr.contains("missing"));
}
