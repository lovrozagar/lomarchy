//! Tracked files: who changed what, questions, links and folders in the way.

mod support;

use std::{fs, os::unix::fs::PermissionsExt};

use support::{apply, backups, run, sandbox, synced, typed};

const TRACK: &str = r#"{ "version": 1, "files": { "track": ["d", ".rc"] } }"#;

#[test]
fn child() {
    support::child();
}

#[test]
fn a_new_machine_gets_every_file_and_the_second_apply_does_nothing() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/d/with space/ä.conf", "1");
    let tool = sandbox.write("repo/home/d/tool", "#!/bin/sh");
    fs::set_permissions(tool, fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("tool", sandbox.repo().join("home/d/link")).unwrap();
    sandbox.commit("start");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/d/with space/ä.conf"), "1");
    assert!(lm_core::fsx::is_executable(&sandbox.home().join("d/tool")));
    assert_eq!(fs::read_link(sandbox.home().join("d/link")).unwrap().to_str(), Some("tool"));
    let record = sandbox.ctx().record().unwrap();
    assert_eq!(record.files.len(), 3);
    assert_eq!(record.commit.as_deref(), Some(sandbox.git(&["rev-parse", "HEAD"]).as_str()));

    let again = run(&sandbox, &["apply"]);
    assert_eq!(again.code, 0, "asks nothing, or it would be 4: {}", again.stderr);
    assert!(again.stdout.contains("up to date"), "{}", again.stdout);
    assert!(backups(&sandbox).is_empty());
    assert_eq!(sandbox.ctx().record().unwrap(), record);
}

#[test]
fn unsaved_work_here_stays() {
    for mode in ["ask", "overwrite", "stop"] {
        let sandbox =
            sandbox(&TRACK.replace("1,", &format!(r#"1, "apply": {{ "localChanges": "{mode}" }},"#)));
        for name in ["edited", "deleted", "theirs"] {
            sandbox.write(&format!("repo/home/d/{name}"), "old");
            sandbox.write(&format!("home/d/{name}"), "old");
        }
        synced(&sandbox);
        sandbox.write("home/d/edited", "mine");
        sandbox.write("home/d/added", "mine");
        fs::remove_file(sandbox.home().join("d/deleted")).unwrap();
        sandbox.write("repo/home/d/theirs", "new");
        assert_eq!(apply(&sandbox, &[]), 0);
        assert_eq!(sandbox.read("home/d/edited"), "mine");
        assert_eq!(sandbox.read("home/d/added"), "mine");
        assert!(!sandbox.exists("home/d/deleted"));
        assert_eq!(sandbox.read("home/d/theirs"), "new");
    }
}

#[test]
fn a_file_deleted_in_the_repo_is_deleted_after_a_backup() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/d/a", "1");
    sandbox.write("home/d/a", "1");
    synced(&sandbox);
    fs::remove_file(sandbox.repo().join("home/d/a")).unwrap();
    assert_eq!(apply(&sandbox, &[]), 0);
    assert!(!sandbox.exists("home/d/a"));
    let id = &backups(&sandbox)[0];
    assert_eq!(sandbox.read(&format!("home/.local/state/lomarchy/backup/{id}/home/d/a")), "1");

    // The same content made again by hand is new, not "deleted in the repo".
    sandbox.write("home/d/a", "1");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert!(sandbox.exists("home/d/a"));
}

fn conflict(mode: &str) -> lm_core::testkit::Sandbox {
    let sandbox =
        sandbox(&TRACK.replace("1,", &format!(r#"1, "apply": {{ "localChanges": "{mode}" }},"#)));
    sandbox.write("repo/home/.rc", "repo");
    sandbox.write("home/.rc", "mine");
    sandbox.write("repo/home/d/both", "repo");
    sandbox.write("home/d/both", "mine");
    sandbox.write("repo/home/d/new", "repo");
    sandbox
}

#[test]
fn stop_and_a_missing_terminal_change_nothing() {
    for (mode, args, code) in
        [("stop", &["apply"][..], 1), ("stop", &["apply", "--yes"], 1), ("ask", &["apply"], 4)]
    {
        let sandbox = conflict(mode);
        let run = run(&sandbox, args);
        assert_eq!(run.code, code, "{}", run.stderr);
        assert!(run.stderr.contains("~/.rc") && run.stderr.contains("~/d/both"), "{}", run.stderr);
        assert_eq!(sandbox.read("home/.rc"), "mine");
        assert!(!sandbox.exists("home/d/new") && backups(&sandbox).is_empty());
        assert!(!sandbox.exists("home/.local/state/lomarchy/sync.json"));
    }
}

#[test]
fn overwrite_replaces_after_a_backup() {
    let sandbox = conflict("overwrite");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/.rc"), "repo");
    let id = &backups(&sandbox)[0];
    assert_eq!(sandbox.read(&format!("home/.local/state/lomarchy/backup/{id}/home/.rc")), "mine");
}

#[test]
fn ask_offers_the_repo_mine_or_each_file() {
    let cases =
        [("1\ny\n", "repo", "repo"), ("2\ny\n", "mine", "mine"), ("3\n1\n2\ny\n", "repo", "mine")];
    for (input, rc, both) in cases {
        let sandbox = conflict("ask");
        let first = typed(&sandbox, &["apply"], input);
        assert_eq!(first.code, 0, "{}", first.stdout);
        assert_eq!(
            (sandbox.read("home/.rc").as_str(), sandbox.read("home/d/both").as_str()),
            (rc, both)
        );
        assert_eq!(sandbox.read("home/d/new"), "repo");
        let again = run(&sandbox, &["apply"]);
        assert_eq!(again.code, 0, "a kept file is not asked about again: {}", again.stderr);
        assert_eq!(sandbox.read("home/d/both"), both);
    }
}

#[test]
fn a_no_changes_nothing() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/d/a", "1");
    let run = typed(&sandbox, &["apply"], "n\n");
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("Nothing was changed"), "{}", run.stdout);
    assert!(!sandbox.exists("home/d/a") && !sandbox.exists("home/.local/state/lomarchy/sync.json"));
}

#[test]
fn what_is_in_the_way_is_reported_and_kept() {
    let sandbox = sandbox(r#"{ "version": 1, "files": { "track": ["d", "e", "l", "ok"] } }"#);
    sandbox.write("home/d/x/keep", "mine");
    sandbox.write("repo/home/d/x", "file");
    sandbox.write("home/e", "file");
    sandbox.write("repo/home/e/x", "1");
    sandbox.write("home/elsewhere/other", "mine");
    std::os::unix::fs::symlink("elsewhere", sandbox.home().join("l")).unwrap();
    sandbox.write("repo/home/l/x", "1");
    sandbox.write("repo/home/ok", "1");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    for path in ["~/d/x", "~/e", "~/l"] {
        assert!(run.stderr.contains(path), "{path}: {}", run.stderr);
    }
    assert_eq!(sandbox.read("home/d/x/keep"), "mine");
    assert_eq!(sandbox.read("home/e"), "file");
    assert!(!sandbox.exists("home/elsewhere/x"));
    assert_eq!(sandbox.read("home/ok"), "1");
}

#[test]
fn a_file_that_became_a_folder_in_the_repo_is_replaced() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/d/x", "1");
    sandbox.write("home/d/x", "1");
    synced(&sandbox);
    fs::remove_file(sandbox.repo().join("home/d/x")).unwrap();
    sandbox.write("repo/home/d/x/y", "2");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/d/x/y"), "2");
}

#[test]
fn a_link_is_replaced_not_followed_and_private_modes_stay() {
    let sandbox = sandbox(TRACK);
    sandbox.write("home/real", "mine");
    fs::create_dir(sandbox.home().join("d")).unwrap();
    std::os::unix::fs::symlink("../real", sandbox.home().join("d/a")).unwrap();
    sandbox.write("repo/home/d/a", "repo");
    let private = sandbox.write("home/.rc", "mine");
    fs::set_permissions(&private, fs::Permissions::from_mode(0o600)).unwrap();
    sandbox.write("repo/home/.rc", "repo");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert_eq!(sandbox.read("home/real"), "mine");
    assert_eq!(sandbox.read("home/d/a"), "repo");
    assert!(!sandbox.home().join("d/a").is_symlink());
    assert_eq!(private.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_dry_run_shows_everything_and_changes_nothing() {
    let mut sandbox = conflict("ask");
    sandbox.set_env("HYPRLAND_INSTANCE_SIGNATURE", "x");
    let run = run(&sandbox, &["apply", "--dry-run"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("Add files (1)\n  ~/d/new"), "{}", run.stdout);
    assert!(run.stdout.contains("Different here and in the repo (2)\n  ~/.rc\n  ~/d/both"));
    assert!(!sandbox.exists("home/d/new") && !sandbox.exists("home/.local/state"));
    for program in ["sudo", "hyprctl", "omarchy-agent-instructions"] {
        assert!(sandbox.calls(program).is_empty(), "{program}");
    }
    let json = support::run(&sandbox, &["apply", "--dry-run", "--json"]);
    let value: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
    assert_eq!(value["plan"]["groups"][0]["items"][0], "~/d/new");
    assert_eq!(value["dryRun"], true);
    assert_eq!(value["undecided"].as_array().unwrap().len(), 2);
}

#[test]
fn a_question_is_never_asked_blind() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/d/a", "1");
    for option in ["--quiet", "--json"] {
        let run = typed(&sandbox, &["apply", option], "n\n");
        assert!(run.stdout.contains("~/d/a"), "{}", run.stdout);
    }
}

#[test]
fn only_and_skip_choose_parts() {
    let config = r#"{ "version": 1, "files": { "track": ["a"] }, "system": { "track": ["/etc/a"] } }"#;
    for (args, home, system) in [
        (&["--only", "system"][..], false, true),
        (&["--only", "files,system"], true, true),
        (&["--only", "files", "--only", "theme"], true, false),
        (&["--skip", "packages,files"], false, true),
        (&["--only", "files,system", "--skip", "system"], true, false),
    ] {
        let sandbox = sandbox(config);
        sandbox.write("repo/home/a", "1");
        sandbox.write("repo/system/etc/a", "1");
        assert_eq!(apply(&sandbox, args), 0);
        assert_eq!((sandbox.exists("home/a"), sandbox.exists("root/etc/a")), (home, system), "{args:?}");
    }
}

#[test]
fn files_of_this_host_only() {
    let sandbox = sandbox(
        r#"{ "version": 1, "hosts": { "testhost": { "files": ["m"] }, "other": { "files": ["n"] } } }"#,
    );
    sandbox.write("repo/hosts/testhost/home/m", "1");
    sandbox.write("repo/hosts/other/home/n", "1");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert!(sandbox.exists("home/m") && !sandbox.exists("home/n"));
}

#[test]
fn an_unsolved_merge_stops_everything() {
    let sandbox = sandbox(TRACK);
    sandbox.write("repo/home/.rc", "base");
    sandbox.commit("base");
    sandbox.git(&["checkout", "-qb", "other"]);
    sandbox.write("repo/home/.rc", "one");
    sandbox.commit("one");
    sandbox.git(&["checkout", "-q", "main"]);
    sandbox.write("repo/home/.rc", "two");
    sandbox.commit("two");
    assert!(!sandbox.ctx().git().unwrap().capture(&["merge", "other"]).unwrap().ok());
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("home/.rc"), "{}", run.stderr);
    assert!(!sandbox.exists("home/.rc"));
}

#[test]
fn afterwards_links_agents_reloads_hyprland_and_prints_reminders_last() {
    let mut sandbox = sandbox(
        r#"{ "version": 1, "files": { "track": [".config/systemd/user/a.service"] }, "reminders": ["Sign in"] }"#,
    );
    sandbox.write("repo/home/.config/systemd/user/a.service", "1");
    assert_eq!(apply(&sandbox, &[]), 0);
    assert!(sandbox.calls("hyprctl").is_empty(), "not inside Hyprland");
    assert_eq!(sandbox.calls("omarchy-agent-instructions").len(), 1);
    assert_eq!(sandbox.calls("systemctl"), ["--user daemon-reload"]);

    sandbox.set_env("HYPRLAND_INSTANCE_SIGNATURE", "x");
    sandbox.fake("hyprctl", r#"[[ $1 == configerrors ]] && echo "line 3: bad"; exit 0"#);
    sandbox.write("repo/home/.config/systemd/user/a.service", "2");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    assert_eq!(sandbox.calls("hyprctl"), ["reload", "configerrors"]);
    assert!(run.stderr.contains("line 3: bad"));
    assert!(run.stdout.trim_end().ends_with("- Sign in"), "{}", run.stdout);
}

#[test]
fn a_file_edited_while_apply_runs_is_left_alone() {
    let sandbox = sandbox(
        r#"{ "version": 1, "files": { "track": [".rc"] },
          "installers": [{ "name": "x", "check": "echo edited >.rc", "run": "x.sh" }] }"#,
    );
    sandbox.write("home/.rc", "old");
    sandbox.write("repo/home/.rc", "old");
    synced(&sandbox);
    sandbox.write("repo/home/.rc", "new");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("changed while lm was running"), "{}", run.stderr);
    assert_eq!(sandbox.read("home/.rc"), "edited\n");
}

#[test]
fn the_repo_decides_about_files_that_setups_and_installers_edit() {
    let sandbox = sandbox(
        r#"{ "version": 1, "files": { "track": [".rc", ".new", ".mine"] },
          "installers": [{ "name": "x", "check": "test -e done", "run": "x.sh" }] }"#,
    );
    for file in ["home/.rc", "repo/home/.rc"] {
        sandbox.write(file, "same");
    }
    for file in ["home/.mine", "repo/home/.mine"] {
        sandbox.write(file, "old");
    }
    synced(&sandbox);
    sandbox.write("home/.mine", "edited here");
    sandbox.write("repo/home/.new", "new");
    sandbox.write("repo/x.sh", "touch done; for file in .rc .new .mine; do echo line >>$file; done");
    let run = run(&sandbox, &["apply", "--yes"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(sandbox.read("home/.rc"), "same");
    assert_eq!(sandbox.read("home/.new"), "new");
    // Not as in the repo before, so not put back.
    assert_eq!(sandbox.read("home/.mine"), "edited hereline\n");
    let kept = |name: &String| sandbox.home().join(".local/state/lomarchy/backup").join(name);
    let written = backups(&sandbox).iter().any(|name| {
        std::fs::read_to_string(kept(name).join("home/.rc")).is_ok_and(|text| text == "sameline\n")
    });
    assert!(written, "what the installer wrote is in no backup");
}
