//! `lm repo`.

use serde_json::json;

use super::*;

#[test]
fn shows_folder_upstream_branch_and_unpushed_commits() {
    let mut sandbox = Sandbox::new();
    let bare = sandbox.add_remote();
    sandbox.write("repo/a", "a");
    sandbox.commit("one");
    let run = lm(&mut sandbox, &["repo", "show", "--json"]);
    let expected =
        json!({ "folder": sandbox.repo(), "upstream": bare, "branch": "main", "unpushed": 1 });
    assert_eq!((run.code, json(&run)), (0, expected));
    let run = lm(&mut sandbox, &["repo", "show"]);
    assert!(run.stdout.contains("1 commit") && run.stdout.contains("remote.git"), "{}", run.stdout);
}

#[test]
fn shows_no_password_and_needs_a_connected_repo() {
    let mut sandbox = Sandbox::new();
    sandbox.git(&["remote", "add", "origin", "https://me:hunter2x@git.example.com/me/setup"]);
    let run = lm(&mut sandbox, &["repo", "show"]);
    assert!(run.code == 0 && !run.stdout.contains("hunter2x"), "{}", run.stdout);
    std::fs::remove_file(sandbox.dir().join(MACHINE)).unwrap();
    assert_eq!(lm(&mut sandbox, &["repo", "show"]).code, 2);
}

#[test]
fn sets_a_first_upstream_and_pushes() {
    let mut sandbox = Sandbox::new();
    sandbox.commit("one");
    let url = server_repo(&sandbox, "new.git", &[]);
    let run = lm(&mut sandbox, &["repo", "remote", &url, "--dry-run"]);
    assert!(run.code == 0 && sandbox.git(&["remote"]).is_empty(), "{}", run.stderr);
    let run = lm(&mut sandbox, &["repo", "remote", &url, "--json"]);
    assert_eq!((run.code, json(&run)), (0, json!({ "upstream": url })), "{}", run.stderr);
    assert_eq!(git(&sandbox, "new.git", &["rev-parse", "main"]), sandbox.git(&["rev-parse", "HEAD"]));
}

#[test]
fn an_upstream_that_cannot_be_used_changes_nothing() {
    let mut sandbox = Sandbox::new();
    let old = sandbox.add_remote().display().to_string();
    let other = server_repo(&sandbox, "other.git", &[("lomarchy.jsonc", CONFIG)]);
    let own = sandbox.repo().display().to_string();
    for url in ["/no/such/repo", &other, &own] {
        let run = lm(&mut sandbox, &["repo", "remote", url, "--yes"]);
        assert!(run.code == 1 && !run.stderr.is_empty(), "{url}: {}", run.stdout);
        assert_eq!(sandbox.git(&["remote", "get-url", "origin"]), old);
    }
}

#[test]
fn changing_or_removing_the_upstream_is_confirmed() {
    let mut sandbox = Sandbox::new();
    let old = sandbox.add_remote().display().to_string();
    let new = server_repo(&sandbox, "new.git", &[]);
    for url in [new.as_str(), "none"] {
        assert_eq!(lm(&mut sandbox, &["repo", "remote", url]).code, 4);
        assert_eq!(sandbox.git(&["remote", "get-url", "origin"]), old);
    }
    assert_eq!(lm(&mut sandbox, &["repo", "remote", &new, "--yes"]).code, 0);
    assert_eq!(sandbox.git(&["remote", "get-url", "origin"]), new);
    assert_eq!(git(&sandbox, "new.git", &["rev-list", "--count", "main"]), "1");
    let run = lm(&mut sandbox, &["repo", "remote", "none", "--yes", "--json"]);
    assert_eq!((run.code, json(&run)), (0, json!({ "upstream": null })));
    assert!(sandbox.git(&["remote"]).is_empty());
}

#[test]
fn moves_the_folder_and_remembers_it() {
    let mut sandbox = Sandbox::new();
    sandbox.commit("one");
    assert_eq!(lm(&mut sandbox, &["repo", "move", "~/a/setup", "--dry-run"]).code, 0);
    assert!(sandbox.repo().exists());
    let run = lm(&mut sandbox, &["repo", "move", "~/a/setup"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!sandbox.repo().exists() && sandbox.exists("home/a/setup/lomarchy.jsonc"));
    assert_eq!(sandbox.ctx().machine().unwrap().unwrap().repo, sandbox.home().join("a/setup"));
    assert_eq!(lm(&mut sandbox, &["repo", "show"]).code, 0);
    assert_eq!(lm(&mut sandbox, &["repo", "move", "~/a/setup"]).code, 0, "already there");
}

#[test]
fn refuses_a_place_that_would_lose_something() {
    let mut sandbox = Sandbox::new();
    sandbox.write("home/full/x", "x");
    let inside = sandbox.repo().join("inside").display().to_string();
    for place in ["~/full", "~/full/x", &inside] {
        let run = lm(&mut sandbox, &["repo", "move", place]);
        assert!(run.code == 1 && sandbox.exists("repo/lomarchy.jsonc"), "{place}: {}", run.stderr);
    }
    assert_eq!(sandbox.read("home/full/x"), "x");
}

#[test]
fn a_folder_moved_by_hand_can_be_connected() {
    let mut sandbox = Sandbox::new();
    std::fs::rename(sandbox.repo(), sandbox.home().join("setup")).unwrap();
    assert_eq!(lm(&mut sandbox, &["repo", "move", "~/other"]).code, 1);
    assert_eq!(lm(&mut sandbox, &["repo", "move", "~/setup"]).code, 0);
    assert_eq!(lm(&mut sandbox, &["repo", "show"]).code, 0);
}

#[test]
fn moves_to_another_file_system() {
    use std::os::unix::fs::MetadataExt;
    let mut sandbox = Sandbox::new();
    let Ok(other) = tempfile::Builder::new().prefix("lm-test-").tempdir_in("/dev/shm") else { return };
    let device = |path: &Path| std::fs::metadata(path).unwrap().dev();
    // The usual /tmp is a tmpfs too, but another one.
    assert_ne!(device(other.path()), device(sandbox.dir()), "this test needs two file systems");
    let script = sandbox.write("repo/installers/x.sh", "x");
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("missing", sandbox.repo().join("link")).unwrap();
    sandbox.commit("one");
    let to = other.path().join("setup");
    let to_text = to.display().to_string();

    // A copy that differs is thrown away and the old folder stays.
    sandbox.fake("diff", "exit 1");
    assert_eq!(lm(&mut sandbox, &["repo", "move", &to_text]).code, 1);
    assert!(sandbox.exists("repo/lomarchy.jsonc") && !to.exists());
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);

    sandbox.without("diff");
    let run = lm(&mut sandbox, &["repo", "move", &to_text]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!sandbox.repo().exists());
    assert_eq!(sandbox.ctx().git_at(&to).text(&["status", "--porcelain"]).unwrap(), "");
    assert_eq!(std::fs::read_link(to.join("link")).unwrap(), Path::new("missing"));
}
