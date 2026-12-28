//! `lm init` that makes a new config.

use serde_json::json;

use super::*;

/// The end of the screen with the ticks.
const LIST: &str = "q quit";
const WHERE: &str = "Where should your config be stored";

/// A machine with a changed file, one that is still as shipped, and a login.
fn used_machine() -> Sandbox {
    let sandbox = new_machine();
    sandbox.write("omarchy/config/foo/foo.conf", "shipped");
    sandbox.write("omarchy/config/bar/bar.conf", "shipped");
    sandbox.write("home/.config/foo/foo.conf", "mine");
    sandbox.write("home/.config/bar/bar.conf", "shipped");
    sandbox.write("home/.config/foo/auth.json", "{}");
    sandbox
}

fn config_of(sandbox: &Sandbox, repo: &str) -> Config {
    Config::parse(&sandbox.read(&format!("{repo}/lomarchy.jsonc")), "lomarchy.jsonc").unwrap()
}

#[test]
fn new_makes_a_config_without_asking() {
    let mut sandbox = used_machine();
    let run = lm(&mut sandbox, &["init", "--new", "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let result = json(&run);
    assert_eq!((&result["upstream"], &result["connected"]), (&json!(null), &json!(true)));
    let config = config_of(&sandbox, DEFAULT);
    assert_eq!(config.files.track, [".config/foo/foo.conf"], "the login is left out");
    assert!(sandbox.read(&format!("{DEFAULT}/lomarchy.jsonc")).contains("// "));
    assert_eq!(sandbox.calls("save"), ["no_push=true"]);
    assert_eq!(git(&sandbox, DEFAULT, &["branch", "--show-current"]), "main");
    assert!(sandbox.calls("apply").is_empty(), "nothing on the machine changes");
    assert_eq!(sandbox.read("home/.config/foo/foo.conf"), "mine");

    let run = lm(&mut sandbox, &["init", "--new"]);
    assert!(run.code == 0 && run.stdout.contains("already connected"), "{}{}", run.stdout, run.stderr);
}

#[test]
fn new_with_a_remote_pushes_and_shows_the_link() {
    let mut sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[]);
    let run = lm(&mut sandbox, &["init", "--new", "--remote", &url, "--path", "~/setup"]);
    assert!(run.code == 0 && run.stdout.contains(&url), "{}{}", run.stdout, run.stderr);
    let commit = git(&sandbox, "home/setup", &["rev-parse", "HEAD"]);
    assert_eq!(git(&sandbox, "remote.git", &["rev-parse", "main"]), commit);
    assert_eq!(git(&sandbox, "home/setup", &["rev-parse", "--abbrev-ref", "@{u}"]), "origin/main");
}

#[test]
fn a_remote_with_commits_is_refused_before_anything_is_made() {
    let mut sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", "--new", "--remote", &url]);
    assert!(run.code == 1 && run.stderr.contains("already has commits"), "{}", run.stderr);
    assert_eq!(lm(&mut sandbox, &["init", "--new", "--remote", "/no/such/repo"]).code, 1);
    assert!(!sandbox.exists(DEFAULT) && !sandbox.exists(MACHINE));
}

#[test]
fn a_dry_run_lists_what_would_be_kept() {
    let mut sandbox = used_machine();
    let run = lm(&mut sandbox, &["init", "--new", "--dry-run"]);
    assert!(run.code == 0 && run.stdout.contains(".config/foo"), "{}", run.stdout);
    assert!(run.stdout.contains("fd") && !run.stdout.contains("auth.json"), "{}", run.stdout);
    assert!(!sandbox.exists("home/.local") && !sandbox.exists(MACHINE));
}

#[test]
fn an_existing_folder_is_left_alone() {
    let mut sandbox = used_machine();
    sandbox.write("home/notes/mine.txt", "mine");
    let run = lm(&mut sandbox, &["init", "--new", "--path", "~/notes"]);
    assert!(run.code == 1 && !sandbox.exists("home/notes/lomarchy.jsonc"), "{}", run.stderr);
}

#[test]
fn continues_after_an_interrupted_save() {
    let mut sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[]);
    sandbox.set_env("LM_TEST_STOP", "save");
    let run = lm(&mut sandbox, &["init", "--new", "--remote", &url]);
    assert!(run.code == 1 && run.stderr.contains("run lm init again"), "{}", run.stderr);
    sandbox.set_env("LM_TEST_STOP", "");
    // What was written is kept, and the upstream is remembered.
    sandbox.config("");
    sandbox.write(&format!("{DEFAULT}/lomarchy.jsonc"), "{ \"version\": 1 } // edited\n");
    let run = lm(&mut sandbox, &["init", "--new"]);
    assert!(run.code == 0 && run.stdout.contains("Continuing"), "{}{}", run.stdout, run.stderr);
    assert!(git(&sandbox, "remote.git", &["show", "main:lomarchy.jsonc"]).contains("edited"));
}

#[test]
fn an_empty_repo_gets_a_new_config() {
    let mut sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[]);
    let run = lm(&mut sandbox, &["init", &url, "--yes"]);
    assert!(run.code == 0 && run.stdout.contains("The repo is empty"), "{}{}", run.stdout, run.stderr);
    assert!(git(&sandbox, "remote.git", &["show", "main:lomarchy.jsonc"]).contains(".config/foo"));
}

#[test]
fn a_repo_without_a_config_gets_one_only_after_asking() {
    let mut sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[("README.md", "hello")]);
    let run = lm(&mut sandbox, &["init", &url]);
    assert!(run.code == 4 && run.stdout.contains("no lomarchy.jsonc"), "{}{}", run.stdout, run.stderr);
    assert!(!sandbox.exists(DEFAULT) && !sandbox.exists(MACHINE));

    let mut terminal = Terminal::start(&sandbox, &["init", &url]);
    terminal.expect("Add one, made from this machine? [y/N]").send("n\n");
    assert_eq!(terminal.finish().0, 0);
    assert!(!sandbox.exists(DEFAULT) && !sandbox.exists(MACHINE));

    assert_eq!(lm(&mut sandbox, &["init", &url, "--yes"]).code, 0);
    let files = git(&sandbox, "remote.git", &["ls-tree", "--name-only", "main"]);
    assert_eq!(files, "README.md\nlomarchy.jsonc");
}

#[test]
fn enter_shows_the_list_and_the_ticks_decide() {
    let sandbox = used_machine();
    let mut terminal = Terminal::start(&sandbox, &["init"]);
    terminal.expect("Enter to create a new one").send("\n");
    // The first two rows are the changed folder and the login in it.
    terminal.expect(LIST).send(" j \r");
    terminal.expect(WHERE).expect("None for now").send("3\n");
    let (code, text) = terminal.finish();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("lm repo remote <git-url>"), "{text}");
    assert!(text.contains("lm secret add ~/.config/foo/auth.json"), "{text}");
    let config = config_of(&sandbox, DEFAULT);
    assert!(config.files.track.is_empty(), "{:?}", config.files.track);
}

#[test]
fn quitting_the_list_creates_nothing() {
    let sandbox = used_machine();
    let mut terminal = Terminal::start(&sandbox, &["init"]);
    terminal.expect("Enter to create a new one").send("\n").expect(LIST).send("q");
    let (code, text) = terminal.finish();
    assert!(code == 0 && text.contains("Nothing was created."), "{text}");
    assert!(!sandbox.exists(DEFAULT) && !sandbox.exists(MACHINE));
}

#[test]
fn an_address_can_be_pasted_and_a_wrong_one_asks_again() {
    let sandbox = used_machine();
    let url = server_repo(&sandbox, "remote.git", &[]);
    let full = server_repo(&sandbox, "full.git", &[("a", "b")]);
    let mut terminal = Terminal::start(&sandbox, &["init"]);
    terminal.expect("Enter to create a new one").send("\n").expect(LIST).send("\r");
    terminal.expect(WHERE).expect("Number").send("2\n").expect("Address of the repo:");
    terminal.send(&format!("{full}\n")).expect("already holds other commits");
    terminal.expect(WHERE).expect("Number").send("2\n").expect("Address of the repo:");
    terminal.send(&format!("{url}\n")).expect("paste this link").expect(&url);
    assert_eq!(terminal.finish().0, 0);
    assert_eq!(git(&sandbox, "remote.git", &["rev-list", "--count", "main"]), "1");
    assert_eq!(git(&sandbox, "full.git", &["rev-list", "--count", "main"]), "1");
}
