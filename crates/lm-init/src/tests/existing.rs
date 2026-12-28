//! `lm init` with a config repo that exists.

use serde_json::json;

use super::*;

const QUESTION: &str = "Link to your config repo (Enter to create a new one): ";

#[test]
fn clones_validates_connects_shows_and_applies() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", &url, "--yes", "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let repo = sandbox.dir().join(DEFAULT).display().to_string();
    let expected = json!({
        "folder": repo, "host": "testhost", "upstream": url, "connected": true,
        "applied": true, "changed": 2, "failed": [],
    });
    assert_eq!(json(&run), expected);
    let machine: serde_json::Value = serde_json::from_str(&sandbox.read(MACHINE)).unwrap();
    assert_eq!(machine, json!({ "repo": repo, "host": "testhost" }));
    let calls = vec![
        format!("preview yes=true {repo} as testhost"),
        format!("apply yes=true {repo} as testhost"),
    ];
    assert_eq!(sandbox.calls("apply"), calls);

    // Everything is finished, so the same line only shows the repo.
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code == 0 && run.stdout.contains("already connected"), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains(&url));
    assert_eq!(sandbox.calls("apply"), calls);
}

#[test]
fn stays_connected_without_a_terminal_and_continues_later() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", &url]);
    assert_eq!(run.code, 4);
    assert!(run.stdout.contains("PLAN") && run.stderr.contains("--yes"), "{}{}", run.stdout, run.stderr);
    assert!(sandbox.exists(MACHINE));

    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code == 0 && run.stdout.contains("Continuing"), "{}{}", run.stdout, run.stderr);
    assert!(sandbox.calls("apply").last().unwrap().starts_with("apply"));
}

#[test]
fn an_interrupted_apply_is_done_again() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    sandbox.set_env("LM_TEST_STOP", "apply");
    assert_eq!(lm(&mut sandbox, &["init", &url, "--yes"]).code, 1);
    sandbox.set_env("LM_TEST_STOP", "");
    assert_eq!(lm(&mut sandbox, &["init", "--yes"]).code, 0);
    assert_eq!(sandbox.calls("apply").len(), 4);
    assert!(!sandbox.exists("home/.local/state/lomarchy/init.json"));
}

#[test]
fn without_changes_nothing_is_asked() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    sandbox.set_env("LM_TEST_CHANGES", "0");
    assert_eq!(lm(&mut sandbox, &["init", &url]).code, 0);
    assert!(sandbox.calls("apply").last().unwrap().starts_with("apply"));
}

#[test]
fn failed_parts_give_exit_code_1() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    sandbox.set_env("LM_TEST_FAILS", "packages");
    let run = lm(&mut sandbox, &["init", &url, "--yes", "--json"]);
    assert_eq!((run.code, &json(&run)["failed"]), (1, &json!(["packages"])));
}

#[test]
fn never_overwrites_a_folder() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let other = server_repo(&sandbox, "other.git", &[("lomarchy.jsonc", CONFIG)]);
    sandbox.write("home/notes/mine.txt", "mine");
    git(&sandbox, "", &["clone", "-q", &other, "home/clone"]);
    for path in ["~/notes", "~/clone"] {
        let run = lm(&mut sandbox, &["init", &url, "--yes", "--path", path]);
        assert!(run.code == 1 && run.stderr.contains("--path"), "{}", run.stderr);
    }
    assert_eq!(sandbox.read("home/notes/mine.txt"), "mine");
    assert!(!sandbox.exists(MACHINE) && sandbox.calls("apply").is_empty());
}

#[test]
fn uses_an_existing_clone_and_brings_it_up_to_date() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    git(&sandbox, "", &["clone", "-q", &url, "home/setup"]);
    push(&sandbox, "remote.git-work", &[("home/.bashrc", "new")]);
    let run = lm(&mut sandbox, &["init", &url, "--yes", "--path", "~/setup"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(sandbox.read("home/setup/home/.bashrc"), "new");
    assert!(sandbox.read(MACHINE).contains("home/setup\""));
}

#[test]
fn an_invalid_config_is_not_connected_until_it_is_fixed() {
    let mut sandbox = new_machine();
    let url =
        server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", "{ \"version\": 1, \"nope\": 1 }")]);
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code == 2 && run.stderr.contains("nope"), "{}", run.stderr);
    assert!(!sandbox.exists(MACHINE));
    push(&sandbox, "remote.git-work", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
}

#[test]
fn a_wrong_link_fails_without_a_terminal() {
    let mut sandbox = new_machine();
    for link in ["/no/such/folder", "what is this"] {
        let run = lm(&mut sandbox, &["init", link, "--yes"]);
        assert!(run.code == 1 && !run.stderr.is_empty());
    }
    assert!(!sandbox.exists(DEFAULT) && !sandbox.exists(MACHINE));
}

#[test]
fn needs_a_terminal_to_ask() {
    let mut sandbox = new_machine();
    let run = lm(&mut sandbox, &["init"]);
    assert!(run.code == 4 && run.stderr.contains("--new"), "{}", run.stderr);
}

#[test]
fn rejects_options_that_do_not_fit() {
    let mut sandbox = new_machine();
    assert_eq!(lm(&mut sandbox, &["init", "--repo", "/tmp/x", "--new"]).code, 2);
    assert_eq!(lm(&mut sandbox, &["init", "me/setup", "--new"]).code, 2);
    assert_eq!(lm(&mut sandbox, &["init", "me/setup", "--remote", "me/other"]).code, 2);
}

#[test]
fn a_dry_run_changes_nothing() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", &url, "--dry-run"]);
    assert!(run.code == 0 && run.stdout.contains("would connect"), "{}", run.stdout);
    assert_eq!(lm(&mut sandbox, &["init", "/no/such/folder", "--dry-run"]).code, 1);
    assert_eq!(std::fs::read_dir(sandbox.home()).unwrap().count(), 0);
}

#[test]
fn another_repo_than_the_connected_one_is_refused() {
    let mut sandbox = Sandbox::new();
    sandbox.add_remote();
    let other = server_repo(&sandbox, "other.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", &other, "--yes"]);
    assert!(run.code == 1 && run.stderr.contains("lm repo remote"), "{}", run.stderr);
    assert_eq!(lm(&mut sandbox, &["init"]).code, 0);
}

#[test]
fn connects_again_when_the_folder_is_gone() {
    let mut sandbox = Sandbox::new();
    let url = sandbox.add_remote().display().to_string();
    std::fs::remove_dir_all(sandbox.repo()).unwrap();
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code == 0 && run.stderr.contains("gone"), "{}", run.stderr);
    assert!(sandbox.exists(&format!("{DEFAULT}/lomarchy.jsonc")));
}

#[test]
fn a_folder_with_files_checked_out_accepts_saves() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    git(&sandbox, "", &["clone", "-q", &url, "stick/setup"]);
    let stick = sandbox.dir().join("stick/setup").display().to_string();
    assert_eq!(lm(&mut sandbox, &["init", &stick, "--yes"]).code, 0);
    sandbox.write(&format!("{DEFAULT}/home/.bashrc"), "new");
    git(&sandbox, DEFAULT, &["add", "-A"]);
    git(&sandbox, DEFAULT, &["commit", "-q", "-m", "x"]);
    git(&sandbox, DEFAULT, &["push", "-q"]);
    assert_eq!(sandbox.read("stick/setup/home/.bashrc"), "new");
}

#[test]
fn git_gets_a_name_for_commits_in_this_repo_only() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    for key in ["GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL"] {
        sandbox.set_env(key, "");
    }
    sandbox.write("home/.gitconfig", "[user]\n\tuseConfigOnly = true\n");
    assert_eq!(lm(&mut sandbox, &["init", &url, "--yes"]).code, 0);
    assert_eq!(git(&sandbox, DEFAULT, &["config", "--local", "user.email"]), "tester@testhost");
    assert!(!sandbox.read("home/.gitconfig").contains("tester"));
}

#[test]
fn asks_the_one_question_and_no_leaves_the_machine_connected() {
    let sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let mut terminal = Terminal::start(&sandbox, &["init"]);
    // A wrong link returns to the question.
    terminal.expect(QUESTION).send("/no/such/folder\n");
    terminal.expect("/no/such/folder").expect("there is no repo at").expect(QUESTION);
    terminal.send(&format!("{url}\n")).expect("PLAN").expect("Apply these changes? [y/N]").send("n\n");
    let (code, text) = terminal.finish();
    assert!(code == 0 && text.contains("nothing was changed"), "{text}");
    assert!(sandbox.exists(MACHINE));
    assert_eq!(sandbox.calls("apply").len(), 1, "only the preview");
    assert!(!sandbox.exists("home/.local/state/lomarchy/init.json"));
}

#[test]
fn yes_applies() {
    let sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let mut terminal = Terminal::start(&sandbox, &["init", &url]);
    terminal.expect("PLAN").expect("Apply these changes?").send("y\n").expect("APPLIED");
    assert_eq!(terminal.finish().0, 0);
}

#[test]
fn finds_the_config_when_the_default_branch_was_never_pushed() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    git(&sandbox, "remote.git", &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    assert_eq!(sandbox.read(&format!("{DEFAULT}/lomarchy.jsonc")), CONFIG);
    let follows = git(&sandbox, DEFAULT, &["rev-parse", "--abbrev-ref", "HEAD@{upstream}"]);
    assert_eq!(follows, "origin/main");
}

#[test]
fn asks_for_a_default_branch_when_several_could_be_it() {
    let mut sandbox = new_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    git(&sandbox, "remote.git", &["branch", "-m", "main", "one"]);
    git(&sandbox, "remote.git", &["branch", "two", "one"]);
    git(&sandbox, "remote.git", &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code != 0 && run.stderr.contains("one, two"), "{}{}", run.stdout, run.stderr);
    assert!(!sandbox.exists(MACHINE) && !sandbox.exists(DEFAULT));
}
