use super::*;

fn remote_head(sandbox: &Sandbox) -> String {
    sandbox.ctx().git_at(&sandbox.dir().join("remote.git")).text(&["rev-parse", "main"]).unwrap()
}

fn head(sandbox: &Sandbox) -> String {
    sandbox.git(&["rev-parse", "HEAD"])
}

fn connected() -> Sandbox {
    let sandbox = Sandbox::new();
    track(&sandbox, r#""a", "b""#);
    sandbox.write("home/a", "1\n");
    sandbox.add_remote();
    save(&sandbox);
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    sandbox
}

#[test]
fn it_pulls_and_pushes() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "home/b", "theirs");
    sandbox.write("home/a", "2\n");
    let value = json(&sandbox, &["save"]);
    assert_eq!(value["push"], "pushed");
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert_eq!(sandbox.read("repo/home/b"), "theirs");
    assert_eq!(json(&sandbox, &["status"])["files"][0]["side"], "repo");
    assert!(!sandbox.git(&["log", "--format=%P"]).contains(' '), "no merge commits");
}

#[test]
fn other_work_of_the_user_stays_as_it_is() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "home/b", "theirs");
    sandbox.write("repo/staged", "x");
    sandbox.git(&["add", "staged"]);
    sandbox.write("repo/new", "x");
    sandbox.write("home/a", "2\n");
    save(&sandbox);
    assert_eq!(sandbox.git(&["status", "--porcelain"]), "A  staged\n?? new");
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert!(!committed(&sandbox).contains(&"staged".into()));
    assert_eq!(sandbox.git(&["stash", "list"]), "");
}

#[test]
fn uncommitted_work_that_upstream_changed_too_is_kept() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "notes", "theirs");
    sandbox.write("repo/notes", "mine");
    sandbox.write("home/a", "2\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("notes"), "{}", run.stderr);
    assert_eq!(sandbox.read("repo/notes"), "mine");
    assert_eq!(sandbox.git(&["show", "HEAD:home/a"]), "2");
}

#[test]
fn a_conflict_keeps_both_versions() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "home/a", "theirs\n");
    let theirs = remote_head(&sandbox);
    sandbox.write("home/a", "mine\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 1);
    for text in ["home/a", "origin/main", "git"] {
        assert!(run.stderr.contains(text), "{text}: {}", run.stderr);
    }
    assert_eq!(remote_head(&sandbox), theirs);
    assert_eq!(sandbox.git(&["show", "HEAD:home/a"]), "mine");
    assert_eq!(sandbox.git(&["show", "origin/main:home/a"]), "theirs");
    assert_eq!(sandbox.git(&["status", "--porcelain"]), "");
    assert_eq!(sandbox.git(&["symbolic-ref", "HEAD"]), "refs/heads/main");
    assert_eq!(sandbox.git(&["worktree", "list"]).lines().count(), 1);
    // Copied and committed, and the record says so.
    assert_eq!(output(&sandbox, &["status"]).code, 0);
}

#[test]
fn lists_changed_on_two_machines_merge() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base b c d", "");
    sandbox.add_remote();
    save(&sandbox);
    push_elsewhere(&sandbox, "state/packages.txt", "b\nc1\nd\n");
    packages(&sandbox, "base b c2 d", "");
    save(&sandbox);
    assert_eq!(sandbox.read("repo/state/packages.txt"), "b\nc1\nc2\nd\n");
    assert_eq!(head(&sandbox), remote_head(&sandbox));
}

#[test]
fn the_same_list_change_on_two_machines_is_no_conflict() {
    let sandbox = Sandbox::new();
    packages(&sandbox, "base b c d", "");
    sandbox.add_remote();
    save(&sandbox);
    push_elsewhere(&sandbox, "state/packages.txt", "new\nb\nd\n");
    packages(&sandbox, "base b d new", "");
    save(&sandbox);
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn offline_keeps_the_commit_and_pushes_later() {
    let mut sandbox = connected();
    let remote = sandbox.dir().join("remote.git");
    let away = sandbox.dir().join("away.git");
    std::fs::rename(&remote, &away).unwrap();
    sandbox.write("home/a", "2\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("not pushed"), "{}", run.stderr);
    assert!(sandbox.calls("notify-send").is_empty(), "a person saw it already");
    assert_eq!(sandbox.git(&["show", "HEAD:home/a"]), "2");
    assert_eq!(json(&sandbox, &["status"])["unpushed"], 1);

    sandbox.set_env("LM_SCHEDULED", "1");
    save(&sandbox);
    assert!(sandbox.calls("notify-send")[0].contains("waiting"));

    std::fs::rename(&away, &remote).unwrap();
    save(&sandbox);
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert_eq!(sandbox.calls("notify-send").len(), 1);
}

#[test]
fn a_locked_ssh_key_does_not_hang() {
    let mut sandbox = connected();
    sandbox.git(&["remote", "set-url", "origin", "ssh://git@example.com/x.git"]);
    sandbox.fake("ssh", "echo 'git@example.com: Permission denied (publickey).' >&2; exit 255");
    sandbox.set_env("LM_SCHEDULED", "1");
    sandbox.write("home/a", "2\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("Permission denied"), "{}", run.stderr);
    assert!(sandbox.calls("ssh").iter().any(|call| call.contains("BatchMode=yes")));
    assert_eq!(sandbox.calls("notify-send").len(), 1);
}

#[test]
fn a_scheduled_save_that_stops_says_so() {
    let mut sandbox = connected();
    sandbox.set_env("LM_SCHEDULED", "1");
    sandbox.write("home/b", "mine");
    sandbox.write("repo/home/b", "theirs");
    assert_eq!(lm(&sandbox, &["save"]), 1);
    assert_eq!(sandbox.calls("notify-send").len(), 1);
}

#[test]
fn no_push_and_no_upstream_only_commit() {
    let sandbox = connected();
    let before = remote_head(&sandbox);
    sandbox.write("home/a", "2\n");
    assert_eq!(lm(&sandbox, &["save", "--no-push"]), 0);
    assert_eq!(remote_head(&sandbox), before);
    // The waiting commit goes out even when nothing new changed.
    save(&sandbox);
    assert_eq!(head(&sandbox), remote_head(&sandbox));

    sandbox.config(r#"{ "version": 1, "save": { "push": false } }"#);
    assert_eq!(json(&sandbox, &["save"])["push"], "off");
    assert_ne!(head(&sandbox), remote_head(&sandbox));
}

#[test]
fn the_first_push_to_an_empty_server_works() {
    let sandbox = Sandbox::new();
    let remote = sandbox.dir().join("remote.git").display().to_string();
    sandbox.git(&["init", "-q", "--bare", "-b", "main", &remote]);
    sandbox.git(&["remote", "add", "origin", &remote]);
    sandbox.git(&["config", "branch.main.remote", "origin"]);
    sandbox.git(&["config", "branch.main.merge", "refs/heads/main"]);
    assert_eq!(json(&sandbox, &["save"])["push"], "pushed");
    assert_eq!(head(&sandbox), remote_head(&sandbox));
}

#[test]
fn an_unfinished_merge_or_a_detached_head_stops_first() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "home/a", "theirs\n");
    sandbox.write("home/a", "mine\n");
    assert_eq!(lm(&sandbox, &["save"]), 1);
    let ctx = sandbox.ctx();
    let git = |args: &[&str]| ctx.git().unwrap().capture(args).unwrap();
    assert!(!git(&["merge", "-q", "origin/main"]).ok());
    sandbox.write("home/b", "new");
    assert_eq!(lm(&sandbox, &["save"]), 1);
    assert!(!sandbox.exists("repo/home/b"));
    git(&["merge", "--abort"]);
    git(&["checkout", "-q", "--detach"]);
    let run = output(&sandbox, &["save"]);
    assert!(run.code == 1 && run.stderr.contains("branch"), "{}", run.stderr);
}

#[test]
fn a_folder_that_is_no_git_repo_says_so() {
    let sandbox = Sandbox::new();
    remove(&sandbox, "repo/.git");
    let run = output(&sandbox, &["save"]);
    assert!(run.code == 1 && run.stderr.contains("git init"), "{}", run.stderr);
    assert_eq!(lm(&sandbox, &["save", "--no-commit"]), 0);
    assert_eq!(lm(&sandbox, &["status"]), 0);
}

#[test]
fn pull_without_an_upstream_does_nothing() {
    lm_sync::pull(&Sandbox::new().ctx()).unwrap();
}

#[test]
fn pull_for_apply() {
    let sandbox = connected();
    push_elsewhere(&sandbox, "home/b", "theirs");
    sandbox.write("repo/home/a", "not committed\n");
    lm_sync::pull(&sandbox.ctx()).unwrap();
    assert_eq!(sandbox.read("repo/home/b"), "theirs");
    assert_eq!(sandbox.read("repo/home/a"), "not committed\n");

    push_elsewhere(&sandbox, "home/a", "theirs\n");
    sandbox.git(&["commit", "-qam", "mine"]);
    let error = lm_sync::pull(&sandbox.ctx()).unwrap_err().to_string();
    assert!(error.contains("home/a"), "{error}");
    assert_eq!(sandbox.git(&["show", "HEAD:home/a"]), "not committed");
    sandbox.git(&["remote", "set-url", "origin", "/nowhere"]);
    assert!(lm_sync::pull(&sandbox.ctx()).is_err());
}

/// Pushes another machine's commit between our fetch and our push.
fn race(sandbox: &Sandbox, times: u32) {
    push_elsewhere(sandbox, "elsewhere-0", "x");
    let dir = sandbox.dir().display().to_string();
    let hook = format!(
        r#"#!/bin/bash
unset GIT_DIR GIT_INDEX_FILE GIT_PREFIX GIT_WORK_TREE
count=$(cat {dir}/count 2>/dev/null || echo 0)
[[ $count -ge {times} ]] && exit 0
echo $((count + 1)) > {dir}/count
cd {dir}/elsewhere && git pull -q --rebase && git commit -q --allow-empty -m race && git push -q
"#
    );
    let path = sandbox.write("repo/.git/hooks/pre-push", &hook);
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

#[test]
fn a_push_that_loses_a_race_is_tried_again() {
    let sandbox = connected();
    race(&sandbox, 1);
    sandbox.write("home/a", "2\n");
    let value = json(&sandbox, &["save"]);
    assert_eq!(value["push"], "pushed", "{value}");
    assert_eq!(value["commit"], head(&sandbox));
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert!(sandbox.git(&["log", "--format=%s"]).contains("race"), "nothing was forced");
}

#[test]
fn a_push_that_keeps_losing_waits() {
    let sandbox = connected();
    race(&sandbox, 99);
    sandbox.write("home/a", "2\n");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("not pushed"), "{}", run.stderr);
    assert_eq!(sandbox.git(&["show", "HEAD:home/a"]), "2");
}

#[test]
fn a_rebase_that_was_interrupted_does_not_block_the_next_save() {
    let sandbox = connected();
    let left = sandbox.ctx().paths.state().join("rebase");
    sandbox.git(&["worktree", "add", "-q", "--detach", left.to_str().unwrap()]);
    push_elsewhere(&sandbox, "home/b", "theirs");
    sandbox.write("home/a", "2\n");
    save(&sandbox);
    assert_eq!(head(&sandbox), remote_head(&sandbox));
    assert!(!left.exists());
    assert_eq!(sandbox.git(&["worktree", "list"]).lines().count(), 1);
}
