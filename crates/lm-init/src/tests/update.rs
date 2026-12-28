//! `lm update`, with a release in a local folder and the real `curl`.

use std::os::unix::fs::{PermissionsExt, symlink};

use lm_core::fsx::sha256;
use serde_json::json;

use super::*;

const LM: &str = "home/.local/bin/lm";

/// Publishes a program that prints its version, with a checksum.
pub fn release(sandbox: &mut Sandbox, script: &str) {
    let program = format!("#!/bin/bash\n{script}\n");
    sandbox.write("release/lm-x86_64-linux", &program);
    let sum = format!("{}  lm-x86_64-linux\n", sha256(program.as_bytes()));
    sandbox.write("release/lm-x86_64-linux.sha256", &sum);
    let address = format!("file://{}", sandbox.dir().join("release").display());
    sandbox.set_env("LM_RELEASE_URL", &address);
    sandbox.without("curl");
}

fn installed(text: &str) -> Sandbox {
    let sandbox = Sandbox::new();
    let lm = sandbox.write(LM, text);
    std::fs::set_permissions(lm, PermissionsExt::from_mode(0o755)).unwrap();
    sandbox
}

#[test]
fn installs_the_latest_release_and_then_says_so() {
    let mut sandbox = installed("old");
    release(&mut sandbox, "echo 'lm 99.1.0'");
    let run = lm(&mut sandbox, &["update", "--dry-run"]);
    assert!(
        run.code == 0 && run.stdout.contains("99.1.0") && sandbox.read(LM) == "old",
        "{}",
        run.stderr
    );
    assert_eq!(lm(&mut sandbox, &["update"]).code, 4, "replacing a program is confirmed");
    assert_eq!(sandbox.read(LM), "old");

    let run = lm(&mut sandbox, &["update", "--yes", "--json"]);
    let expected =
        json!({ "updated": true, "version": "99.1.0", "previous": env!("CARGO_PKG_VERSION") });
    assert_eq!((run.code, json(&run)), (0, expected), "{}", run.stderr);
    assert!(sandbox.read(LM).contains("99.1.0"));
    let alias = sandbox.home().join(".local/bin/lomarchy");
    assert_eq!(std::fs::read_link(&alias).unwrap(), Path::new("lm"));
    assert_eq!(std::fs::read_dir(sandbox.home().join(".local/bin")).unwrap().count(), 2, "no leftovers");

    let run = lm(&mut sandbox, &["update"]);
    assert!(run.code == 0 && run.stdout.contains("is the latest release"), "{}", run.stderr);
}

#[test]
fn a_bad_download_changes_nothing() {
    let mut sandbox = installed("old");
    let fails = |sandbox: &mut Sandbox, words: &str| {
        let run = lm(sandbox, &["update", "--yes"]);
        assert!(run.code == 1 && run.stderr.contains(words), "{words}: {}", run.stderr);
        assert_eq!(sandbox.read(LM), "old");
        assert_eq!(std::fs::read_dir(sandbox.home().join(".local/bin")).unwrap().count(), 1);
    };
    release(&mut sandbox, "exit 1");
    fails(&mut sandbox, "does not run here");
    sandbox.write("release/lm-x86_64-linux", "something else");
    fails(&mut sandbox, "does not match its checksum");
    sandbox.write("release/lm-x86_64-linux.sha256", "<html>not found</html>");
    fails(&mut sandbox, "no valid checksum");
    std::fs::remove_dir_all(sandbox.dir().join("release")).unwrap();
    fails(&mut sandbox, "cannot download");
}

#[test]
fn never_goes_back_to_an_older_version() {
    let mut sandbox = installed("old");
    release(&mut sandbox, "echo 'lm 0.0.1'");
    let run = lm(&mut sandbox, &["update", "--yes"]);
    assert!(run.code == 0 && run.stdout.contains("newer"), "{}{}", run.stdout, run.stderr);
    assert_eq!(sandbox.read(LM), "old");
}

#[test]
fn a_link_to_another_program_is_kept() {
    let mut sandbox = Sandbox::new();
    release(&mut sandbox, "echo 'lm 99.1.0'");
    std::fs::create_dir_all(sandbox.home().join(".local/bin")).unwrap();
    symlink("/opt/lm", sandbox.home().join(".local/bin/lm")).unwrap();
    let run = lm(&mut sandbox, &["update", "--yes"]);
    assert!(run.code == 1 && run.stderr.contains("/opt/lm"), "{}", run.stderr);
}
