use std::{
    collections::BTreeSet,
    fs::{Permissions, set_permissions},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
};

use lm_core::{
    Record, Side,
    record::side,
    state::List,
    testkit::Sandbox,
    tracked::{self, Entry},
};

fn set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(ToString::to_string).collect()
}

fn find(sandbox: &Sandbox, record: &Record) -> Vec<Entry> {
    let ctx = sandbox.ctx();
    tracked::entries(&ctx, &ctx.config().unwrap(), record).unwrap()
}

fn sides(entries: &[Entry]) -> Vec<(&str, Side)> {
    entries.iter().map(|entry| (entry.key.as_str(), entry.side)).collect()
}

#[test]
fn side_knows_who_changed() {
    let cases = [
        ((None, Some(1), Some(1)), Side::Same),
        ((None, Some(1), None), Side::Here),
        ((None, None, Some(1)), Side::Repo),
        ((None, Some(1), Some(2)), Side::Both),
        ((Some(1), Some(2), Some(1)), Side::Here),
        ((Some(1), None, Some(1)), Side::Here),
        ((Some(1), Some(1), Some(2)), Side::Repo),
        ((Some(1), Some(1), None), Side::Repo),
        ((Some(1), Some(2), Some(3)), Side::Both),
        ((Some(1), None, Some(3)), Side::Both),
        ((Some(1), None, None), Side::Same),
    ];
    for ((last, here, repo), expected) in cases {
        assert_eq!(
            side(last.as_ref(), here.as_ref(), repo.as_ref()),
            expected,
            "{last:?} {here:?} {repo:?}"
        );
    }
}

#[test]
fn a_machine_that_never_applied_removes_nothing() {
    let record = Record::default();
    let merged = record.merge_list(List::Packages, &set(&["mine"]), &set(&["a", "b"]));
    assert_eq!(merged, set(&["a", "b", "mine"]));
}

#[test]
fn a_failed_package_stays_in_the_repo() {
    let mut record = Record::default();
    let repo = set(&["a", "broken"]);
    record.settle_list(List::Packages, &set(&["a"]), &repo);
    assert_eq!(record.merge_list(List::Packages, &set(&["a"]), &repo), repo);
    assert_eq!(record.merge_list(List::Packages, &set(&["new"]), &repo), set(&["broken", "new"]));
}

#[test]
fn what_was_synced_and_is_left_on_one_side_stays_known() {
    let mut record = Record::default();
    record.lists.insert(List::Packages, set(&["kept", "gone-here", "gone-there", "gone"]));
    let (here, repo) = (set(&["kept", "gone-there"]), set(&["kept", "gone-here"]));
    record.settle_list(List::Packages, &here, &repo);
    assert_eq!(record.lists[&List::Packages], set(&["kept", "gone-here", "gone-there"]));
    assert_eq!(record.merge_list(List::Packages, &here, &repo), set(&["kept"]));
}

#[test]
fn some_files_are_never_copied() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1,
          "files": { "track": ["d", ".local/state/lomarchy", ".config/lomarchy"], "ignore": ["*.log"] },
          "secrets": { "track": ["d/token", "d/keys"] } }"#,
    );
    for path in ["d/a", "d/token", "d/keys/one", "d/tool/.git/HEAD", "d/tool/x", "real/x"] {
        sandbox.write(&format!("home/{path}"), "1");
    }
    for path in ["d/token", "d/old.log", "d/link/x"] {
        sandbox.write(&format!("repo/home/{path}"), "1");
    }
    sandbox.write("home/.local/state/lomarchy/x", "1");
    symlink("../real", sandbox.home().join("d/link")).unwrap();
    let ctx = sandbox.ctx();
    let scan = tracked::scan(&ctx, &ctx.config().unwrap(), &Record::default()).unwrap();
    assert_eq!(
        sides(&scan.entries),
        [
            ("home:d/a", Side::Here),
            ("home:d/link", Side::Here),
            ("home:d/link/x", Side::Repo),
            ("home:d/tool/x", Side::Here),
        ]
    );
    let stale: Vec<_> = scan.stale.iter().map(|stale| stale.path.as_str()).collect();
    assert_eq!(stale, ["d/token", "d/old.log"]);
    assert_eq!(scan.checkouts, [(tracked::Scope::Home, "d/tool".to_owned())]);
}

#[test]
fn what_may_not_be_read_is_left_alone() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "files": { "track": ["d"] } }"#);
    let file = sandbox.write("home/d/file", "1");
    sandbox.write("home/d/ok", "1");
    let folder = sandbox.write("home/d/shut/x", "1").parent().unwrap().to_owned();
    sandbox.write("repo/home/d/file", "2");
    sandbox.write("repo/home/d/shut/x", "2");
    let mode = |path: &Path, mode| set_permissions(path, Permissions::from_mode(mode)).unwrap();
    mode(&file, 0o000);
    mode(&folder, 0o000);
    let ctx = sandbox.ctx();
    let scan = tracked::scan(&ctx, &ctx.config().unwrap(), &Record::default());
    mode(&folder, 0o755);
    let scan = scan.unwrap();
    assert_eq!(
        sides(&scan.entries),
        [("home:d/file", Side::Same), ("home:d/ok", Side::Here), ("home:d/shut/x", Side::Same)]
    );
    let skipped: Vec<_> = scan.entries.iter().map(Entry::skipped).collect();
    assert_eq!(skipped, [true, false, true]);
    let shut: Vec<_> = scan.unreadable.iter().map(|item| item.path.as_str()).collect();
    assert_eq!(shut, ["d/file", "d/shut"]);
    assert!(scan.unreadable[0].reason.contains("denied"), "{}", scan.unreadable[0].reason);
}

#[test]
fn entries_cover_files_hosts_patches_and_ignores() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1,
          "save": { "maxFileSize": "1KB" },
          "files": { "track": [".config/app", ".bashrc", "gone"], "ignore": ["*.log", "/top"] },
          "system": { "track": ["/etc/x.conf"], "patches": ["fix"] },
          "hosts": { "testhost": { "files": [".config/app/own"] }, "other": { "files": ["no"] } } }"#,
    );
    sandbox.write("home/.config/app/a", "1");
    sandbox.write("home/.config/app/b.log", "1");
    sandbox.write("home/.config/app/top", "1");
    sandbox.write("home/.config/app/sub/top", "1");
    sandbox.write("home/.config/app/own", "1");
    sandbox.write("home/.config/app/big", &"x".repeat(2000));
    sandbox.write("repo/home/.config/app/a", "1");
    sandbox.write("repo/home/.config/app/theirs", "1");
    sandbox.write("home/.bashrc", "x");
    sandbox.write("root/etc/x.conf", "x");
    sandbox.write("repo/system/etc/x.conf", "y");
    sandbox.write("root/usr/local/bin/fix", "x");
    sandbox.write("home/no", "x");
    let entries = find(&sandbox, &Record::default());
    assert_eq!(
        sides(&entries),
        [
            ("home:.bashrc", Side::Here),
            ("home:.config/app/a", Side::Same),
            ("home:.config/app/big", Side::Same),
            ("home:.config/app/own", Side::Here),
            ("home:.config/app/sub/top", Side::Here),
            ("home:.config/app/theirs", Side::Repo),
            ("system:/etc/x.conf", Side::Both),
            ("system:/usr/local/bin/fix", Side::Here),
        ]
    );
    assert!(entries[2].too_large);
    assert_eq!(entries[3].repo, sandbox.repo().join("hosts/testhost/home/.config/app/own"));
}

#[test]
fn the_record_tells_a_deletion_from_a_missing_file() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "files": { "track": ["d"] } }"#);
    sandbox.write("home/d/a", "1");
    sandbox.write("repo/home/d/a", "1");
    let mut record = sandbox.ctx().record().unwrap();
    for entry in find(&sandbox, &record) {
        record.settle(&entry.key, entry.here_print.as_ref(), entry.repo_print.as_ref());
    }
    record.write().unwrap();
    std::fs::remove_file(sandbox.home().join("d/a")).unwrap();
    let record = sandbox.ctx().record().unwrap();
    assert_eq!(sides(&find(&sandbox, &record)), [("home:d/a", Side::Here)]);
    assert_eq!(sides(&find(&sandbox, &Record::default())), [("home:d/a", Side::Repo)]);
}
