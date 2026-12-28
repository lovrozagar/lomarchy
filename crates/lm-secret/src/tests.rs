use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use lm_core::{Ctx, Record, Side, failure, testkit::Sandbox};

use crate::{
    Applied, Change,
    crypt::{self, Pass},
    passphrase::{self, Unlocked},
    store::Store,
    sync,
};

const PASS: &str = "correct horse battery";
const KEY: &str = ".ssh/id_test";

fn pass(text: &str) -> Pass {
    Pass::from(text)
}

/// A machine that tracks `paths` encrypted.
fn sandbox(paths: &[&str]) -> Sandbox {
    let sandbox = Sandbox::new();
    track(&sandbox, paths);
    sandbox
}

fn track(sandbox: &Sandbox, paths: &[&str]) {
    let paths = serde_json::to_string(paths).unwrap();
    sandbox
        .config(&format!("{{ \"version\": 1,\n  // mine\n  \"secrets\": {{ \"track\": {paths} }} }}"));
}

fn init(sandbox: &Sandbox) {
    let ctx = sandbox.ctx();
    sync::create(&ctx, &ctx.config().unwrap(), &mut ctx.record().unwrap(), &pass(PASS)).unwrap();
}

fn try_save(sandbox: &Sandbox) -> lm_core::Result<Vec<String>> {
    let ctx = sandbox.ctx();
    let mut record = ctx.record()?;
    let saved = crate::save(&ctx, &ctx.config()?, &mut record)?;
    if !ctx.opts.dry_run {
        record.write()?;
    }
    Ok(saved)
}

fn save(sandbox: &Sandbox) -> Vec<String> {
    try_save(sandbox).unwrap()
}

fn changes(sandbox: &Sandbox) -> Vec<(String, Side)> {
    let ctx = sandbox.ctx();
    let found = crate::changes(&ctx, &ctx.config().unwrap(), &ctx.record().unwrap()).unwrap();
    found.into_iter().map(|Change { path, side }| (path, side)).collect()
}

/// Applies with `answers` typed one after the other and counts the questions.
fn apply(sandbox: &Sandbox, answers: &[&str], keep: &[&str]) -> (Applied, usize) {
    let backup = sandbox.dir().join("backup");
    apply_to(sandbox, answers, keep, Some(&backup))
}

fn apply_to(
    sandbox: &Sandbox,
    answers: &[&str],
    keep: &[&str],
    backup: Option<&Path>,
) -> (Applied, usize) {
    let ctx = sandbox.ctx();
    let mut record = ctx.record().unwrap();
    let keep: Vec<_> = keep.iter().map(ToString::to_string).collect();
    let mut asked = 0;
    let mut ask = |attempt: usize| {
        assert_eq!(attempt, asked);
        asked += 1;
        Ok(pass(answers.get(attempt).expect("asked more often than expected")))
    };
    let config = ctx.config().unwrap();
    let applied = sync::apply(&ctx, &config, &mut record, &keep, backup, Some(&mut ask)).unwrap();
    if !ctx.opts.dry_run {
        record.write().unwrap();
    }
    (applied, asked)
}

fn restored(paths: &[&str]) -> Applied {
    Applied { restored: paths.iter().map(ToString::to_string).collect(), ..Applied::default() }
}

/// Forgets the machine but keeps the repo, like a fresh install.
fn new_machine(sandbox: &Sandbox) {
    let machine = sandbox.ctx().machine().unwrap().unwrap();
    fs::remove_dir_all(sandbox.home()).unwrap();
    fs::create_dir(sandbox.home()).unwrap();
    sandbox.ctx().write_machine(&machine).unwrap();
}

/// What another machine would have pushed.
fn change_in_repo(sandbox: &Sandbox, path: &str, text: &str) {
    let store = Store::open(&sandbox.ctx()).unwrap();
    let plain = crypt::plain(text.as_bytes().to_vec());
    fs::write(store.file(path), crypt::encrypt(&store.recipient().unwrap(), &plain).unwrap()).unwrap();
}

fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().permissions().mode() & 0o777
}

/// Every file below `dir` with its bytes.
fn tree(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = vec![];
    for child in fs::read_dir(dir).unwrap() {
        let path = child.unwrap().path();
        if path.is_dir() {
            found.extend(tree(&path));
        } else {
            found.push((path.clone(), fs::read(&path).unwrap_or_default()));
        }
    }
    found.sort();
    found
}

fn lm(sandbox: &Sandbox, args: &[&str]) -> u8 {
    sandbox.lm(&crate::commands(), args)
}

fn error(result: lm_core::Result<impl Sized>) -> String {
    format!("{:#}", result.err().expect("an error"))
}

fn unlock(ctx: &Ctx, text: &str) -> Unlocked {
    let store = Store::open(ctx).unwrap();
    passphrase::unlock(&store, &mut |_| Ok(pass(text))).unwrap()
}

// --- save

#[test]
fn a_new_machine_needs_only_the_passphrase() {
    let sandbox = sandbox(&[KEY, ".config/vpn/a b ž.ovpn"]);
    sandbox.write("home/.ssh/id_test", "private");
    sandbox.write("home/.config/vpn/a b ž.ovpn", "remote example.com");
    init(&sandbox);
    assert!(changes(&sandbox).is_empty());
    new_machine(&sandbox);
    assert_eq!(changes(&sandbox).len(), 2);
    assert!(save(&sandbox).is_empty(), "a machine that never applied removes nothing");

    let (applied, asked) = apply(&sandbox, &[PASS], &[]);
    assert_eq!(applied, restored(&[KEY, ".config/vpn/a b ž.ovpn"]));
    assert_eq!(asked, 1);
    assert_eq!(sandbox.read("home/.ssh/id_test"), "private");
    assert_eq!(sandbox.read("home/.config/vpn/a b ž.ovpn"), "remote example.com");
    assert_eq!(mode(&sandbox.home().join(KEY)), 0o600);
    assert_eq!(mode(&sandbox.home().join(".ssh")), 0o700);
    assert_eq!(mode(&sandbox.home().join(".config/vpn")), 0o700);
    assert_eq!(apply(&sandbox, &[], &[]), (Applied::default(), 0), "the second apply asks nothing");
}

#[test]
fn save_encrypts_only_what_changed_here() {
    let sandbox = sandbox(&["a", "b"]);
    sandbox.write("home/a", "1");
    sandbox.write("home/b", "1");
    init(&sandbox);
    let before = tree(&sandbox.repo().join("secrets"));
    assert!(save(&sandbox).is_empty());
    assert_eq!(tree(&sandbox.repo().join("secrets")), before);
    sandbox.write("home/a", "2");
    assert_eq!(changes(&sandbox), [("a".into(), Side::Here)]);
    assert_eq!(save(&sandbox), ["a"]);
    let after = tree(&sandbox.repo().join("secrets"));
    assert_eq!(before.iter().zip(&after).filter(|(old, new)| old != new).count(), 1);
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn an_interrupted_save_continues() {
    let sandbox = sandbox(&["a"]);
    init(&sandbox);
    sandbox.write("home/a", "1");
    let ctx = sandbox.ctx();
    // The caller stops before it writes the record.
    crate::save(&ctx, &ctx.config().unwrap(), &mut ctx.record().unwrap()).unwrap();
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn save_removes_only_what_the_record_knew() {
    let sandbox = sandbox(&["a", "b"]);
    sandbox.write("home/a", "1");
    sandbox.write("home/b", "1");
    init(&sandbox);
    fs::remove_file(sandbox.home().join("a")).unwrap();
    assert_eq!(save(&sandbox), ["a"]);
    assert!(!sandbox.exists("repo/secrets/files/a.age"));
    assert!(sandbox.exists("repo/secrets/files/b.age"));
    assert!(!sandbox.ctx().record().unwrap().secrets.contains_key("a"));
}

#[test]
fn save_removes_the_copy_of_a_file_taken_off_the_list() {
    let sandbox = sandbox(&["dir/a"]);
    sandbox.write("home/dir/a", "1");
    init(&sandbox);
    track(&sandbox, &[]);
    assert_eq!(save(&sandbox), ["dir/a"]);
    assert!(!sandbox.exists("repo/secrets/files/dir"));
    assert!(sandbox.exists("home/dir/a"));
    assert!(sandbox.ctx().record().unwrap().secrets.is_empty());
}

#[test]
fn save_leaves_a_conflict_alone() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    sandbox.write("home/a", "mine");
    change_in_repo(&sandbox, "a", "theirs");
    let before = tree(&sandbox.repo().join("secrets"));
    assert_eq!(changes(&sandbox), [("a".into(), Side::Both)]);
    assert!(save(&sandbox).is_empty());
    assert_eq!(tree(&sandbox.repo().join("secrets")), before);
    assert_eq!(sandbox.read("home/a"), "mine");
}

#[test]
fn save_without_a_key_names_init() {
    let sandbox = sandbox(&["a"]);
    assert!(error(try_save(&sandbox)).contains("lm secret init"));
    track(&sandbox, &[]);
    assert!(save(&sandbox).is_empty());
    assert!(!sandbox.exists("repo/secrets"));
}

#[test]
fn save_refuses_a_secret_that_is_also_copied_as_it_is() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": [".ssh/id_test/"] }, "secrets": { "track": [".ssh/id_test"] } }"#,
    );
    sandbox.write("home/.ssh/id_test", "private");
    let error = try_save(&sandbox).unwrap_err();
    assert_eq!(failure::code(&error), failure::USAGE);
    assert!(error.to_string().contains("files.track"));
}

#[test]
fn save_never_takes_an_unreadable_file_for_a_deleted_one() {
    let sandbox = sandbox(&["link", "folder", "big"]);
    for name in ["link", "folder", "big"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    init(&sandbox);
    let before = tree(&sandbox.repo().join("secrets"));
    for name in ["link", "folder"] {
        fs::remove_file(sandbox.home().join(name)).unwrap();
    }
    symlink("nowhere", sandbox.home().join("link")).unwrap();
    fs::create_dir(sandbox.home().join("folder")).unwrap();
    sandbox.write("home/big", &"x".repeat(6 << 20));
    assert!(changes(&sandbox).is_empty());
    assert!(save(&sandbox).is_empty());
    assert_eq!(tree(&sandbox.repo().join("secrets")), before);
}

#[test]
fn a_dry_run_changes_nothing() {
    let mut sandbox = sandbox(&["a", "b", "c"]);
    for name in ["a", "b", "c"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    init(&sandbox);
    sandbox.write("home/a", "2");
    change_in_repo(&sandbox, "b", "2");
    fs::remove_file(sandbox.repo().join("secrets/files/c.age")).unwrap();
    let before = tree(sandbox.dir());
    sandbox.opts.dry_run = true;
    assert_eq!(save(&sandbox), ["a"]);
    let (applied, asked) = apply(&sandbox, &[], &[]);
    assert_eq!((applied.restored, applied.removed, asked), (vec!["b".into()], vec!["c".into()], 0));
    for args in [
        &["-n", "secret", "add", "~/a"][..],
        &["-n", "-y", "secret", "remove", "a"],
        &["-n", "secret", "rotate"],
        &["-n", "secret", "passphrase"],
    ] {
        assert_eq!(lm(&sandbox, args), 0, "{args:?}");
    }
    assert_eq!(tree(sandbox.dir()), before);
}

// --- apply

#[test]
fn apply_asks_three_times_and_changes_nothing_when_wrong() {
    let sandbox = sandbox(&["a", "b"]);
    sandbox.write("home/a", "1");
    sandbox.write("home/b", "1");
    init(&sandbox);
    new_machine(&sandbox);
    sandbox.ctx().record().unwrap().write().unwrap();
    let before = tree(sandbox.dir());
    let (applied, asked) = apply(&sandbox, &["no", "no again", "still no"], &[]);
    assert_eq!(asked, 3);
    assert!(applied.restored.is_empty());
    assert_eq!(applied.skipped.len(), 2);
    assert!(applied.skipped[0].1.contains("wrong passphrase"));
    assert_eq!(tree(sandbox.dir()), before);
    assert_eq!(apply(&sandbox, &["no", PASS], &[]), (restored(&["a", "b"]), 2));
}

#[test]
fn enter_skips_the_secrets() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    new_machine(&sandbox);
    let (applied, asked) = apply(&sandbox, &[""], &[]);
    assert_eq!((applied.restored.len(), applied.skipped.len(), asked), (0, 1, 1));
}

#[test]
fn apply_without_a_terminal_skips_and_says_so() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    new_machine(&sandbox);
    let ctx = sandbox.ctx();
    let mut record = Record::default();
    let applied = crate::apply(&ctx, &ctx.config().unwrap(), &mut record, &[], None).unwrap();
    assert!(applied.restored.is_empty());
    assert!(applied.skipped[0].1.contains("terminal"));
    assert!(record.secrets.is_empty() && !sandbox.exists("home/a"));
}

#[test]
fn apply_backs_up_what_it_replaces() {
    let sandbox = sandbox(&["dir/a"]);
    sandbox.write("home/dir/a", "old");
    init(&sandbox);
    change_in_repo(&sandbox, "dir/a", "new");
    assert_eq!(changes(&sandbox), [("dir/a".into(), Side::Repo)]);
    assert_eq!(apply(&sandbox, &[PASS], &[]).0, restored(&["dir/a"]));
    assert_eq!(sandbox.read("home/dir/a"), "new");
    assert_eq!(sandbox.read("backup/dir/a"), "old");
    assert_eq!(mode(&sandbox.dir().join("backup/dir/a")), 0o600);
    assert_eq!(mode(&sandbox.dir().join("backup/dir")), 0o700);
}

#[test]
fn a_failed_backup_replaces_nothing() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "old");
    init(&sandbox);
    change_in_repo(&sandbox, "a", "new");
    sandbox.write("backup", "a file is in the way");
    let (applied, _) = apply(&sandbox, &[PASS], &[]);
    assert_eq!((applied.restored.len(), applied.skipped.len()), (0, 1));
    assert_eq!(sandbox.read("home/a"), "old");
    assert_eq!(changes(&sandbox), [("a".into(), Side::Repo)]);
}

#[test]
fn apply_leaves_changes_made_here() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    sandbox.write("home/a", "mine");
    assert_eq!(apply(&sandbox, &[], &[]), (Applied::default(), 0));
    assert_eq!(sandbox.read("home/a"), "mine");
}

#[test]
fn equal_files_that_never_synced_settle_without_a_write() {
    let sandbox = sandbox(&["a"]);
    let live = sandbox.write("home/a", "1");
    init(&sandbox);
    fs::remove_file(sandbox.ctx().paths.state().join("sync.json")).unwrap();
    assert_eq!(changes(&sandbox), [("a".into(), Side::Both)]);
    let written = live.metadata().unwrap().modified().unwrap();
    assert_eq!(apply(&sandbox, &[PASS], &[]), (Applied::default(), 1));
    assert_eq!(live.metadata().unwrap().modified().unwrap(), written);
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn a_conflict_kept_here_is_saved_next() {
    let sandbox = sandbox(&["a", "gone"]);
    sandbox.write("home/a", "1");
    sandbox.write("home/gone", "1");
    init(&sandbox);
    sandbox.write("home/a", "mine");
    sandbox.write("home/gone", "mine");
    change_in_repo(&sandbox, "a", "theirs");
    fs::remove_file(sandbox.repo().join("secrets/files/gone.age")).unwrap();
    assert_eq!(apply(&sandbox, &[], &["a", "gone"]), (Applied::default(), 0));
    assert_eq!(sandbox.read("home/a"), "mine");
    assert_eq!(changes(&sandbox), [("a".into(), Side::Here), ("gone".into(), Side::Here)]);
    assert_eq!(save(&sandbox), ["a", "gone"]);
    // Without `keep`, the repo's version wins.
    sandbox.write("home/a", "mine again");
    change_in_repo(&sandbox, "a", "theirs");
    assert_eq!(apply(&sandbox, &[PASS], &[]).0, restored(&["a"]));
    assert_eq!(sandbox.read("home/a"), "theirs");
    assert_eq!(sandbox.read("backup/a"), "mine again");
}

#[test]
fn a_secret_removed_elsewhere_is_deleted_only_with_a_backup() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    fs::remove_file(sandbox.repo().join("secrets/files/a.age")).unwrap();
    assert_eq!(changes(&sandbox), [("a".into(), Side::Repo)]);
    let (applied, asked) = apply_to(&sandbox, &[], &[], None);
    assert_eq!((applied.removed.len(), applied.skipped.len(), asked), (0, 1, 0));
    assert_eq!(sandbox.read("home/a"), "1");
    let (applied, asked) = apply(&sandbox, &[], &[]);
    assert_eq!((applied.removed, asked), (vec!["a".to_owned()], 0));
    assert!(!sandbox.exists("home/a"));
    assert_eq!(sandbox.read("backup/a"), "1");
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn a_missing_secrets_folder_deletes_nothing_here() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    fs::remove_dir_all(sandbox.repo().join("secrets")).unwrap();
    assert_eq!(apply(&sandbox, &[], &[]), (Applied::default(), 0));
    assert!(sandbox.exists("home/a"));
    // The passphrase was lost: a new key takes the files that are still here.
    init(&sandbox);
    assert!(sandbox.exists("repo/secrets/files/a.age"));
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn links_out_of_home_are_not_followed() {
    let sandbox = sandbox(&["dir/a", "b", "in"]);
    for name in ["dir/a", "b", "in"] {
        sandbox.write(&format!("home/{name}"), "secret");
    }
    init(&sandbox);
    new_machine(&sandbox);
    let outside = sandbox.dir().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("b"), "theirs").unwrap();
    symlink(&outside, sandbox.home().join("dir")).unwrap();
    symlink(outside.join("b"), sandbox.home().join("b")).unwrap();
    sandbox.write("home/real", "old");
    symlink("real", sandbox.home().join("in")).unwrap();
    let (applied, _) = apply(&sandbox, &[PASS], &[]);
    assert_eq!(applied.restored, ["in"]);
    assert_eq!(applied.skipped.len(), 2);
    assert!(applied.skipped.iter().all(|(_, reason)| reason.contains("outside")), "{applied:?}");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 1);
    assert_eq!(fs::read_to_string(outside.join("b")).unwrap(), "theirs");
    assert_eq!(sandbox.read("home/real"), "secret");
    assert!(sandbox.home().join("in").is_symlink());
    assert!(save(&sandbox).is_empty(), "nor read by save");
}

#[test]
fn plaintext_never_goes_into_the_repo_through_a_link() {
    let sandbox = sandbox(&["dir/a"]);
    sandbox.write("home/dir/a", "secret");
    init(&sandbox);
    new_machine(&sandbox);
    // The repo usually lives below `~`.
    let moved = sandbox.home().join("config");
    fs::rename(sandbox.repo(), &moved).unwrap();
    let mut ctx = sandbox.ctx();
    ctx.opts.repo = Some(moved.clone());
    fs::create_dir(moved.join("home")).unwrap();
    symlink("config/home", sandbox.home().join("dir")).unwrap();
    let mut ask = |_| Ok(pass(PASS));
    let config = ctx.config().unwrap();
    let applied = sync::apply(&ctx, &config, &mut Record::default(), &[], None, Some(&mut ask)).unwrap();
    assert!(applied.skipped[0].1.contains("config repo"), "{applied:?}");
    assert!(!moved.join("home/a").exists());
}

#[test]
fn a_damaged_file_is_skipped_and_the_rest_restored() {
    let sandbox = sandbox(&["a", "b", "folder"]);
    for name in ["a", "b", "folder"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    init(&sandbox);
    new_machine(&sandbox);
    sandbox.write("repo/secrets/files/a.age", "<<<<<<< not age");
    fs::create_dir(sandbox.home().join("folder")).unwrap();
    let (applied, _) = apply(&sandbox, &[PASS], &[]);
    assert_eq!(applied.restored, ["b"]);
    assert_eq!(applied.skipped.len(), 2);
}

#[test]
fn a_missing_or_damaged_key_is_not_a_wrong_passphrase() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    new_machine(&sandbox);
    sandbox.write("repo/secrets/key.age", "damaged");
    let (applied, asked) = apply(&sandbox, &[PASS], &[]);
    assert_eq!(asked, 1);
    assert!(applied.skipped[0].1.contains("key.age"), "{applied:?}");
    fs::remove_file(sandbox.repo().join("secrets/key.age")).unwrap();
    let (applied, asked) = apply(&sandbox, &[], &[]);
    assert_eq!(asked, 0);
    assert!(applied.skipped[0].1.contains("key.age is missing"), "{applied:?}");
}

// --- key

#[test]
fn init_refuses_to_replace_a_key() {
    let sandbox = sandbox(&[]);
    init(&sandbox);
    let before = tree(&sandbox.repo().join("secrets"));
    let ctx = sandbox.ctx();
    let result = sync::create(&ctx, &ctx.config().unwrap(), &mut ctx.record().unwrap(), &pass(PASS));
    let text = error(result);
    assert!(text.contains("lm secret passphrase") && text.contains("lm secret rotate"), "{text}");
    assert_eq!(lm(&sandbox, &["secret", "init"]), 1);
    assert_eq!(tree(&sandbox.repo().join("secrets")), before);
}

#[test]
fn questions_need_a_terminal() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    assert_eq!(lm(&sandbox, &["--yes", "secret", "init"]), failure::NEEDS_TERMINAL);
    assert!(!sandbox.exists("repo/secrets"));
    init(&sandbox);
    let before = tree(sandbox.dir());
    for args in [
        &["secret", "rotate"][..],
        &["--yes", "secret", "rotate"],
        &["secret", "passphrase"],
        &["secret", "remove", "a"],
    ] {
        assert_eq!(lm(&sandbox, args), failure::NEEDS_TERMINAL, "{args:?}");
    }
    assert_eq!(tree(sandbox.dir()), before);
}

#[test]
fn a_changed_passphrase_opens_the_same_key() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    let files = tree(&sandbox.repo().join("secrets/files"));
    let ctx = sandbox.ctx();
    let store = Store::open(&ctx).unwrap();
    // Also repairs a recipient lost in a merge.
    fs::write(sandbox.repo().join("secrets/recipient.txt"), "<<<<<<<").unwrap();
    assert!(error(store.recipient()).contains("lm secret passphrase"));
    let Unlocked::Key(key) = unlock(&ctx, PASS) else { panic!() };
    store.write_key(&key, &pass("another passphrase")).unwrap();
    assert!(store.recipient().unwrap() == key.to_public());
    assert_eq!(tree(&sandbox.repo().join("secrets/files")), files);
    assert!(matches!(unlock(&ctx, PASS), Unlocked::Wrong));
    assert!(matches!(unlock(&ctx, "another passphrase"), Unlocked::Key(_)));
    assert!(changes(&sandbox).is_empty());
}

#[test]
fn rotate_makes_a_new_key_and_encrypts_everything_again() {
    let sandbox = sandbox(&["dir/a", "b"]);
    sandbox.write("home/dir/a", "1");
    sandbox.write("home/b", "1");
    init(&sandbox);
    change_in_repo(&sandbox, "b", "from another machine");
    // Not on the list of this machine, but still ours to keep readable.
    change_in_repo(&sandbox, "untracked", "2");
    let ctx = sandbox.ctx();
    let old = fs::read(sandbox.repo().join("secrets/files/dir/a.age")).unwrap();
    let Unlocked::Key(key) = unlock(&ctx, PASS) else { panic!() };
    let mut record = ctx.record().unwrap();
    let done = sync::rotate(&ctx, &mut record, &key, &pass("a brand new one")).unwrap();
    assert_eq!(done, ["b", "dir/a", "untracked"]);
    let store = Store::open(&ctx).unwrap();
    assert!(store.recipient().unwrap() != key.to_public());
    assert!(matches!(unlock(&ctx, PASS), Unlocked::Wrong));
    let Unlocked::Key(new) = unlock(&ctx, "a brand new one") else { panic!() };
    let now = fs::read(store.file("dir/a")).unwrap();
    assert!(crypt::decrypt(&key, &now).is_err() && crypt::decrypt(&new, &old).is_err());
    assert_eq!(changes(&sandbox), [("b".into(), Side::Repo)], "what differed still differs");
    assert_eq!(apply(&sandbox, &["a brand new one"], &[]).0, restored(&["b"]));
    assert_eq!(sandbox.read("home/b"), "from another machine");
    let names: Vec<_> = fs::read_dir(sandbox.repo()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(!names.iter().any(|name| name.to_string_lossy().starts_with(".secrets")), "{names:?}");
}

#[test]
fn a_failed_or_interrupted_rotate_leaves_the_old_state() {
    let sandbox = sandbox(&["a", "z"]);
    sandbox.write("home/a", "1");
    sandbox.write("home/z", "1");
    init(&sandbox);
    let good = fs::read(sandbox.repo().join("secrets/files/z.age")).unwrap();
    sandbox.write("repo/secrets/files/z.age", "damaged");
    let before = tree(sandbox.dir());
    let ctx = sandbox.ctx();
    let Unlocked::Key(key) = unlock(&ctx, PASS) else { panic!() };
    let mut record = ctx.record().unwrap();
    let text = error(sync::rotate(&ctx, &mut record, &key, &pass("a brand new one")));
    assert!(text.contains("z"), "{text}");
    assert_eq!(tree(sandbox.dir()), before);
    fs::write(sandbox.repo().join("secrets/files/z.age"), good).unwrap();

    // Stopped while preparing: the half-made folder is replaced by the next run.
    sandbox.write("repo/.secrets.new/key.age", "half");
    assert!(changes(&sandbox).is_empty());
    // Stopped between the two renames: the next command puts the old one back.
    let old = tree(&sandbox.repo().join("secrets"));
    fs::rename(sandbox.repo().join("secrets"), sandbox.repo().join(".secrets.old")).unwrap();
    assert!(changes(&sandbox).is_empty());
    assert_eq!(tree(&sandbox.repo().join("secrets")), old);
    assert!(!sandbox.exists("repo/.secrets.old"));
    sync::rotate(&ctx, &mut record, &key, &pass("a brand new one")).unwrap();
    assert!(changes(&sandbox).is_empty() && !sandbox.exists("repo/.secrets.new"));
}

// --- passphrases

#[test]
fn short_passphrases_are_refused() {
    assert!(passphrase::check(&pass("elevenchars")).is_err());
    assert!(passphrase::check(&pass("žžžžžžžžžžž")).is_err(), "characters, not bytes");
    assert!(passphrase::check(&pass("            ")).is_err());
    assert!(passphrase::check(&pass("twelve chars")).is_ok());
}

#[test]
fn six_random_words() {
    use age::secrecy::ExposeSecret;
    let list: Vec<_> = passphrase::WORDS.lines().collect();
    let distinct: std::collections::BTreeSet<_> = list.iter().collect();
    assert_eq!((list.len(), distinct.len()), (2048, 2048));
    assert!(list.iter().all(|word| word.len() <= 8 && word.chars().all(|c| c.is_ascii_lowercase())));
    let words = passphrase::random_words().unwrap();
    assert_eq!(words.expose_secret().split(' ').filter(|word| list.contains(word)).count(), 6);
    assert!(words.expose_secret() != passphrase::random_words().unwrap().expose_secret());
    assert!(passphrase::check(&words).is_ok());
}

#[test]
fn debug_output_shows_no_secret() {
    let shown = format!("{:?} {:?}", pass(PASS), crypt::plain(b"private".to_vec()));
    assert!(!shown.contains(PASS) && !shown.contains("private") && !shown.contains("112"), "{shown}");
}

#[test]
fn nothing_readable_reaches_the_repo_or_state() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "very private text");
    init(&sandbox);
    fs::remove_file(sandbox.home().join("a")).unwrap();
    for (path, bytes) in tree(sandbox.dir()) {
        let text = String::from_utf8_lossy(&bytes);
        for word in ["very private text", PASS, "AGE-SECRET-KEY"] {
            assert!(!text.contains(word), "{} holds {word}", path.display());
        }
    }
}

// --- the age tool

fn age(program: &Path, args: &[&Path], input: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut paths = vec![program.parent().unwrap().to_owned()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let mut child = Command::new(program)
        .args(args)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("AGE_PASSPHRASE", PASS)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    output.stdout
}

#[test]
fn the_files_are_standard_age() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "private");
    init(&sandbox);
    let dir = sandbox.repo().join("secrets");
    let header = |name: &str| String::from_utf8_lossy(&fs::read(dir.join(name)).unwrap()).into_owned();
    assert!(header("key.age").starts_with("age-encryption.org/v1\n-> scrypt "));
    assert!(header("files/a.age").starts_with("age-encryption.org/v1\n-> mlkem768x25519 "));
    assert!(header("recipient.txt").starts_with("age1pq1"));

    let path = std::env::var_os("PATH").unwrap();
    let Some(program) = std::env::split_paths(&path).map(|dir| dir.join("age")).find(|p| p.is_file())
    else {
        return;
    };
    let p = Path::new;
    // `age` encrypts for us with recipient.txt.
    let locked = age(&program, &[p("-R"), &dir.join("recipient.txt")], b"from age");
    fs::write(dir.join("files/a.age"), locked).unwrap();
    assert_eq!(apply(&sandbox, &[PASS], &[]).0, restored(&["a"]));
    assert_eq!(sandbox.read("home/a"), "from age");
    // And opens the key and the files with the passphrase alone.
    if program.with_file_name("age-plugin-batchpass").is_file() {
        let key = age(&program, &[p("-d"), p("-j"), p("batchpass"), &dir.join("key.age")], b"");
        let identity = sandbox.dir().join("identity");
        fs::write(&identity, key).unwrap();
        let text = age(&program, &[p("-d"), p("-i"), &identity, &dir.join("files/a.age")], b"");
        assert_eq!(text, b"from age");
    }
}

// --- add, remove, list

#[test]
fn add_tracks_and_encrypts_at_once() {
    let mut sandbox = sandbox(&["b"]);
    sandbox.write("home/.ssh/id_test", "private");
    assert_eq!(lm(&sandbox, &["secret", "add", "~/.ssh/id_test"]), 1, "no key yet");
    assert!(!sandbox.read("repo/lomarchy.jsonc").contains(KEY));
    init(&sandbox);
    let folder = sandbox.home().join(".ssh").display().to_string();
    sandbox.set_env("PWD", &folder);
    assert_eq!(lm(&sandbox, &["secret", "add", "../.ssh/./id_test"]), 0);
    let text = sandbox.read("repo/lomarchy.jsonc");
    assert!(text.contains("// mine") && text.contains("\".ssh/id_test\""), "{text}");
    assert!(sandbox.exists("repo/secrets/files/.ssh/id_test.age"));
    assert!(changes(&sandbox).is_empty());
    assert_eq!(lm(&sandbox, &["secret", "add", KEY]), 0, "adding twice is fine");
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), text);
}

#[test]
fn add_refuses_what_it_cannot_store() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "files": { "track": [".app", ".rc"], "ignore": ["*.key"] },
             "hosts": { "other": { "files": ["own/y"] } } }"#,
    );
    init(&sandbox);
    for path in [".app/x", ".app/sub/a.key", ".rc", "own/y", "folder/z"] {
        sandbox.write(&format!("home/{path}"), "1");
    }
    let outside = sandbox.write("elsewhere", "1").display().to_string();
    symlink(&outside, sandbox.home().join("link")).unwrap();
    // The lock file is the only thing a refusal may leave behind.
    drop(sandbox.ctx().lock().unwrap());
    let before = tree(sandbox.dir());
    for path in [".rc", "own/y", "folder", "~", "missing", "~/../elsewhere", &outside, "link"] {
        assert_eq!(lm(&sandbox, &["--yes", "secret", "add", path]), failure::USAGE, "{path}");
    }
    assert_eq!(tree(sandbox.dir()), before);
    for path in ["~/.app/x", "~/.app/sub/a.key"] {
        assert_eq!(lm(&sandbox, &["secret", "add", path]), 0, "a folder's copy leaves secrets out");
    }
}

#[test]
fn add_settles_a_conflict_after_asking() {
    let sandbox = sandbox(&["a"]);
    sandbox.write("home/a", "1");
    init(&sandbox);
    sandbox.write("home/a", "mine");
    change_in_repo(&sandbox, "a", "theirs");
    assert_eq!(lm(&sandbox, &["secret", "add", "a"]), failure::NEEDS_TERMINAL);
    assert_eq!(changes(&sandbox), [("a".into(), Side::Both)]);
    assert_eq!(lm(&sandbox, &["--yes", "secret", "add", "a"]), 0);
    assert!(changes(&sandbox).is_empty());
    new_machine(&sandbox);
    apply(&sandbox, &[PASS], &[]);
    assert_eq!(sandbox.read("home/a"), "mine");
}

#[test]
fn remove_keeps_the_live_file() {
    let sandbox = sandbox(&["dir/a", "b"]);
    sandbox.write("home/dir/a", "1");
    sandbox.write("home/b", "1");
    init(&sandbox);
    assert_eq!(lm(&sandbox, &["--yes", "secret", "remove", "~/dir/a"]), 0);
    assert_eq!(sandbox.read("home/dir/a"), "1");
    assert!(!sandbox.exists("repo/secrets/files/dir"));
    assert!(sandbox.exists("repo/secrets/files/b.age"));
    assert!(!sandbox.read("repo/lomarchy.jsonc").contains("dir/a"));
    assert!(changes(&sandbox).is_empty());
    assert_eq!(lm(&sandbox, &["--yes", "secret", "remove", "dir/a"]), failure::USAGE);
    // The live file may be gone already.
    fs::remove_file(sandbox.home().join("b")).unwrap();
    assert_eq!(lm(&sandbox, &["--yes", "secret", "remove", "b"]), 0);
    assert!(!sandbox.exists("repo/secrets/files"));
}

#[test]
fn list_tells_the_state_of_each_file() {
    let sandbox = sandbox(&["same", "edited", "new", "theirs", "none", "folder", "both"]);
    for name in ["same", "edited", "theirs", "folder", "both"] {
        sandbox.write(&format!("home/{name}"), "1");
    }
    init(&sandbox);
    sandbox.write("home/edited", "2");
    sandbox.write("home/new", "1");
    change_in_repo(&sandbox, "theirs", "2");
    sandbox.write("home/both", "2");
    change_in_repo(&sandbox, "both", "3");
    fs::remove_file(sandbox.home().join("folder")).unwrap();
    fs::create_dir(sandbox.home().join("folder")).unwrap();
    let ctx = sandbox.ctx();
    let store = Store::open(&ctx).unwrap();
    let items = sync::items(&ctx, &store, &ctx.config().unwrap(), &ctx.record().unwrap()).unwrap();
    let states: Vec<_> = items.iter().map(sync::Item::state).collect();
    assert_eq!(states[0], "in sync");
    assert!(states[1].contains("changed here") && states[2].contains("not stored yet"), "{states:?}");
    assert!(states[3].contains("changed in the repo") && states[4].contains("missing"), "{states:?}");
    assert!(states[5].contains("folder") && states[6].contains("both sides"), "{states:?}");
    assert_eq!(lm(&sandbox, &["secret", "list"]), 0);
}

#[test]
fn every_command_explains_itself() {
    let command = (crate::commands()[0].build)();
    assert_eq!(command.get_name(), "secret");
    let names: Vec<_> = command.get_subcommands().map(|sub| sub.get_name()).collect();
    assert_eq!(names, ["init", "passphrase", "rotate", "list", "add", "remove"]);
    for sub in command.get_subcommands() {
        assert!(sub.get_about().is_some() && sub.get_after_help().is_some(), "{}", sub.get_name());
        assert!(sub.get_arguments().all(|arg| arg.get_help().is_some()));
        assert!(!sub.get_arguments().any(|arg| arg.get_id().as_str().contains("pass")));
    }
}
