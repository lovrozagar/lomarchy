//! `install.sh`, started the way it is documented: through a pipe.

use super::{update::release, *};

const SCRIPT: &str = include_str!("../../../../install.sh");
const LM: &str = "home/.local/bin/lm";
/// A program that shows how it was started.
const PROGRAM: &str = r#"[[ $1 == --version ]] && { echo "lm 9.9.9"; exit; }
printf 'started:%s\n' "$*"; [[ -t 0 ]] && echo "has a terminal"; exit 0"#;

fn machine() -> Sandbox {
    let mut sandbox = Sandbox::new();
    sandbox.fake("uname", "[[ $1 == -m ]] && echo x86_64 || echo Linux");
    release(&mut sandbox, PROGRAM);
    sandbox.write("install.sh", SCRIPT);
    sandbox
}

/// `setsid` takes the terminal of the test away.
fn install(sandbox: &Sandbox, args: &str) -> Run {
    let line = format!("cat {}/install.sh | setsid -w bash -s -- {args}", sandbox.dir().display());
    sandbox.output("/usr/bin/bash", &["-o", "pipefail", "-c", &line])
}

#[test]
fn installs_only_lm_without_a_terminal_and_a_repo() {
    let sandbox = machine();
    let run = install(&sandbox, "");
    assert!(run.code == 0 && run.stdout.contains("Run lm init"), "{}{}", run.stdout, run.stderr);
    assert!(!run.stdout.contains("started:") && sandbox.exists(LM));
    assert_eq!(
        sandbox.ctx().cmd(sandbox.dir().join(LM).to_str().unwrap()).arg("--version").text().unwrap(),
        "lm 9.9.9"
    );
    assert_eq!(std::fs::read_link(sandbox.home().join(".local/bin/lomarchy")).unwrap(), Path::new("lm"));
    assert_eq!(std::fs::read_dir(sandbox.home().join(".local/bin")).unwrap().count(), 2, "no leftovers");
    assert_eq!(install(&sandbox, "").code, 0, "it can run again");
}

#[test]
fn passes_its_arguments_to_init() {
    let sandbox = machine();
    let run = install(&sandbox, "me/setup --yes");
    assert!(
        run.code == 0 && run.stdout.contains("started:init me/setup --yes"),
        "{}{}",
        run.stdout,
        run.stderr
    );
}

#[test]
fn tells_when_the_folder_is_not_on_path() {
    let mut sandbox = machine();
    assert!(install(&sandbox, "").stdout.contains("PATH does not include"));
    let path = format!("{}:{}", sandbox.home().join(".local/bin").display(), sandbox.env()["PATH"]);
    sandbox.set_env("PATH", &path);
    assert!(!install(&sandbox, "").stdout.contains("PATH"));
}

#[test]
fn a_failure_installs_nothing() {
    let sandbox = machine();
    let fails = |words: &str| {
        let run = install(&sandbox, "me/setup");
        assert!(run.code == 1 && run.stderr.contains(words), "{words}: {}{}", run.stdout, run.stderr);
        assert!(!run.stdout.contains("started:") && !sandbox.exists(LM));
        let left = std::fs::read_dir(sandbox.home().join(".local/bin")).map_or(0, Iterator::count);
        assert_eq!(left, 0, "{words}");
    };
    sandbox.fake("uname", "[[ $1 == -m ]] && echo aarch64 || echo Linux");
    fails("x86_64 Linux only; this is Linux aarch64");
    sandbox.fake("uname", "[[ $1 == -m ]] && echo x86_64 || echo Linux");
    sandbox.write("release/lm-x86_64-linux", "something else");
    fails("does not match its checksum");
    std::fs::remove_file(sandbox.dir().join("release/lm-x86_64-linux.sha256")).unwrap();
    fails("cannot download");
}

#[test]
fn a_download_that_stops_halfway_runs_nothing() {
    let sandbox = machine();
    for part in [3, 2] {
        let mut end = SCRIPT.len() * (part - 1) / part;
        while !SCRIPT.is_char_boundary(end) {
            end -= 1;
        }
        sandbox.write("install.sh", &SCRIPT[..end]);
        install(&sandbox, "");
        assert!(!sandbox.exists("home/.local/bin"));
    }
    sandbox.write("install.sh", SCRIPT.trim_end().trim_end_matches("main \"$@\""));
    install(&sandbox, "");
    assert!(!sandbox.exists("home/.local/bin"));
}

#[test]
fn starts_init_on_the_terminal_although_stdin_is_the_script() {
    let sandbox = machine();
    let size = PtySize { rows: 24, cols: 200, pixel_width: 0, pixel_height: 0 };
    let pair = native_pty_system().openpty(size).unwrap();
    let mut command = CommandBuilder::new("/usr/bin/bash");
    command.args(["-c", &format!("cat {}/install.sh | bash", sandbox.dir().display())]);
    command.env_clear();
    sandbox.env().iter().for_each(|(key, value)| command.env(key, value));
    let mut child = pair.slave.spawn_command(command).unwrap();
    drop(pair.slave);
    let mut text = String::new();
    // The end of a pty is an error, after everything was read.
    let _ = pair.master.try_clone_reader().unwrap().read_to_string(&mut text);
    assert!(child.wait().unwrap().success(), "{text}");
    assert!(text.contains("started:init\r\n") && text.contains("has a terminal"), "{text}");
}
