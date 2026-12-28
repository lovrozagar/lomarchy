use super::*;

const DIR: &str = "home/.config/systemd/user";

fn sync(sandbox: &Sandbox, schedule: &str) {
    sandbox.config(&format!(r#"{{ "version": 1, "save": {{ "schedule": "{schedule}" }} }}"#));
    let ctx = sandbox.ctx();
    lm_sync::sync_timer(&ctx, &ctx.config().unwrap()).unwrap();
}

#[test]
fn it_writes_changes_and_removes_the_timer() {
    let sandbox = Sandbox::new();
    for schedule in ["hourly", "daily", "weekly"] {
        sync(&sandbox, schedule);
        let timer = sandbox.read(&format!("{DIR}/lm-save.timer"));
        assert!(
            timer.contains(&format!("OnCalendar={schedule}\n")) && timer.contains("Persistent=true\n")
        );
    }
    let service = sandbox.read(&format!("{DIR}/lm-save.service"));
    assert!(service.contains("ExecStart=%h/.local/bin/lm save") && service.contains("LM_SCHEDULED=1"));
    let link = format!("{DIR}/timers.target.wants/lm-save.timer");
    assert!(sandbox.read(&link).contains("OnCalendar=weekly"));
    let calls = sandbox.calls("systemctl");
    assert_eq!(calls[..2], ["--user daemon-reload", "--user restart lm-save.timer"]);

    sync(&sandbox, "weekly");
    assert_eq!(sandbox.calls("systemctl"), calls, "already right");

    sync(&sandbox, "off");
    for name in ["lm-save.timer", "lm-save.service", "timers.target.wants/lm-save.timer"] {
        assert!(!sandbox.exists(&format!("{DIR}/{name}")), "{name}");
    }
    let calls = sandbox.calls("systemctl");
    assert!(calls.contains(&"--user stop lm-save.timer".to_owned()));
    sync(&sandbox, "off");
    assert_eq!(sandbox.calls("systemctl"), calls);
}

#[test]
fn systemd_accepts_the_units() {
    let sandbox = Sandbox::new();
    sync(&sandbox, "hourly");
    let lm = sandbox.write("home/.local/bin/lm", "#!/bin/bash\n");
    std::fs::set_permissions(lm, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let units = ["lm-save.timer", "lm-save.service"].map(|name| sandbox.dir().join(DIR).join(name));
    let Ok(output) = std::process::Command::new("/usr/bin/systemd-analyze")
        .args(["--user", "verify"])
        .args(units)
        .env("HOME", sandbox.home())
        .output()
    else {
        return;
    };
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(!text.contains("lm-save"), "{text}");
}

#[test]
fn a_dry_run_writes_no_timer() {
    let mut sandbox = Sandbox::new();
    sandbox.opts.dry_run = true;
    sync(&sandbox, "hourly");
    assert!(!sandbox.exists(DIR) && sandbox.calls("systemctl").is_empty());
}

#[test]
fn a_missing_user_session_is_not_an_error() {
    let sandbox = Sandbox::new();
    sandbox.fake("systemctl", "echo 'Failed to connect to bus' >&2; exit 1");
    sync(&sandbox, "hourly");
    assert!(sandbox.exists(&format!("{DIR}/timers.target.wants/lm-save.timer")));
}

#[test]
fn save_follows_the_schedule_in_the_config() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "save": { "schedule": "daily" } }"#);
    save(&sandbox);
    assert!(sandbox.exists(&format!("{DIR}/lm-save.timer")));
}

#[test]
fn a_timer_that_cannot_be_written_does_not_stop_the_save() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "save": { "schedule": "daily" }, "files": { "track": ["a"] } }"#);
    sandbox.write("home/a", "1");
    sandbox.write("home/.config/systemd", "a file in the way");
    let run = output(&sandbox, &["save"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("automatic save"), "{}", run.stderr);
    assert!(committed(&sandbox).contains(&"home/a".into()));
}

#[test]
fn what_lm_installs_and_writes_itself_is_never_saved() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": [".local/bin", ".config/systemd/user"] },
             "save": { "schedule": "daily" } }"#,
    );
    sandbox.write("home/.local/bin/mine", "1");
    sandbox.write("home/.local/bin/lm", "1");
    std::os::unix::fs::symlink("lm", sandbox.home().join(".local/bin/lomarchy")).unwrap();
    sandbox.write(&format!("{DIR}/own.timer"), "1");
    save(&sandbox);
    save(&sandbox);
    assert!(sandbox.exists(&format!("{DIR}/lm-save.timer")));
    let files = committed(&sandbox);
    let files: Vec<_> = files.iter().filter(|file| file.starts_with("home/")).collect();
    assert_eq!(files, ["home/.config/systemd/user/own.timer", "home/.local/bin/mine"]);
    assert_eq!(lm(&sandbox, &["status"]), 0);

    // A program of the user's own with the second name is saved.
    std::fs::remove_file(sandbox.home().join(".local/bin/lomarchy")).unwrap();
    sandbox.write("home/.local/bin/lomarchy", "1");
    save(&sandbox);
    assert!(committed(&sandbox).contains(&"home/.local/bin/lomarchy".to_owned()));
}
