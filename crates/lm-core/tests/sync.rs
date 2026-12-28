use std::collections::BTreeSet;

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
