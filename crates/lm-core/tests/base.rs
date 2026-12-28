use std::os::unix::fs::PermissionsExt;

use clap::Command;
use lm_core::{Def, Exit, Failure, Section, failure, fsx, testkit::Sandbox};

fn defs() -> Vec<Def> {
    vec![Def {
        section: Section::Tools,
        build: || Command::new("probe").arg(clap::Arg::new("what")),
        run: |ctx, matches| match matches.get_one::<String>("what").map(String::as_str) {
            Some("ask") => Ok(if ctx.ui.confirm("Go?")? { Exit::Ok } else { Exit::Problems }),
            Some("usage") => Err(Failure::usage("no")),
            Some("sudo") => ctx.sudo("install").arg("a b").run().map(|()| Exit::Ok),
            Some("fail") => lm_core::bail!("no"),
            _ => Ok(Exit::Problems),
        },
    }]
}

#[test]
fn exit_codes() {
    let sandbox = Sandbox::new();
    let run = |args: &[&str]| sandbox.lm(&defs(), args);
    assert_eq!(run(&["probe"]), failure::PROBLEMS);
    assert_eq!(run(&["probe", "usage"]), failure::USAGE);
    assert_eq!(run(&["probe", "fail"]), 1);
    assert_eq!(run(&["probe", "ask"]), failure::NEEDS_TERMINAL);
    assert_eq!(run(&["probe", "ask", "--yes"]), 0);
}

#[test]
fn a_dry_run_changes_nothing() {
    let sandbox = Sandbox::new();
    sandbox.fake("install", "");
    assert_eq!(sandbox.lm(&defs(), &["--dry-run", "probe", "sudo"]), 0);
    assert!(sandbox.calls("sudo").is_empty() && sandbox.calls("install").is_empty());
    assert_eq!(sandbox.lm(&defs(), &["probe", "sudo"]), 0);
    assert_eq!(sandbox.calls("sudo"), ["install a b"]);
    assert_eq!(sandbox.calls("install"), ["a b"]);
}

#[test]
fn writes_keep_mode_and_links() {
    let sandbox = Sandbox::new();
    let real = sandbox.write("home/real", "old");
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = sandbox.home().join("link");
    std::os::unix::fs::symlink("real", &link).unwrap();
    fsx::write_atomic(&link, b"new", None).unwrap();
    assert!(link.is_symlink());
    assert_eq!(sandbox.read("home/real"), "new");
    assert_eq!(real.metadata().unwrap().permissions().mode() & 0o777, 0o600);

    fsx::copy(&link, &sandbox.home().join("x/copied")).unwrap();
    assert_eq!(std::fs::read_link(sandbox.home().join("x/copied")).unwrap().to_str(), Some("real"));
    fsx::copy(&real, &sandbox.home().join("x/file")).unwrap();
    assert_eq!(sandbox.home().join("x/file").metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        std::fs::read_dir(sandbox.home().join("x")).unwrap().count(),
        2,
        "no temporary files left"
    );
}

#[test]
fn an_unconnected_machine_says_so() {
    let sandbox = Sandbox::new();
    std::fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
    let error = sandbox.ctx().repo().unwrap_err();
    assert_eq!(failure::code(&error), failure::USAGE);
    assert!(error.to_string().contains("lm init"));
    assert_eq!(sandbox.ctx().host().unwrap(), "testhost");
}

#[test]
fn a_signal_gives_the_code_a_shell_gives() {
    let sandbox = Sandbox::new();
    let ctx = sandbox.ctx();
    assert_eq!(ctx.cmd("bash").args(["-c", "kill -TERM $$"]).capture().unwrap().code, 143);
}

#[test]
fn one_lock_at_a_time() {
    let mut sandbox = Sandbox::new();
    let held = sandbox.ctx().lock().unwrap();
    assert!(sandbox.ctx().lock().is_err());
    drop(held);
    sandbox.ctx().lock().unwrap();
    sandbox.opts.dry_run = true;
    sandbox.ctx().lock().unwrap();
}

#[test]
fn other_options_keep_the_environment() {
    let mut sandbox = Sandbox::new();
    sandbox.set_env("X", "a b\nc");
    let ctx = sandbox.ctx().with_opts(|opts| opts.yes = true).unwrap();
    assert!(ctx.ui.confirm("?").unwrap());
    assert_eq!(ctx.env("X"), Some("a b\nc"));
}

#[test]
fn git_counts_unpushed_work() {
    let sandbox = Sandbox::new();
    sandbox.add_remote();
    let ctx = sandbox.ctx();
    let git = ctx.git().unwrap();
    assert_eq!(git.upstream().as_deref(), Some("origin/main"));
    assert_eq!((git.unpushed().unwrap(), git.is_dirty().unwrap()), (0, false));
    sandbox.write("repo/new", "x");
    assert!(git.is_dirty().unwrap());
    sandbox.commit("more");
    assert_eq!(git.unpushed().unwrap(), 1);
}
