//! A throwaway machine for tests: its own `~`, `/`, config repo and programs.
//! Programs that could change the real machine are replaced by fakes that log
//! their arguments. Git, coreutils and bash are real.

use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use tempfile::TempDir;

use crate::{
    cli::{self, Def},
    config_file::NAME,
    ctx::{Ctx, Globals, Machine},
};

const FAKES: &[&str] = &[
    "brave",
    "btrfs",
    "chromium",
    "code",
    "curl",
    "docker",
    "fc-cache",
    "flatpak",
    "getent",
    "gh",
    "gio",
    "hyprctl",
    "id",
    "journalctl",
    "loginctl",
    "mise",
    "modprobe",
    "mpv",
    "notify-send",
    "omarchy",
    "omarchy-agent-instructions",
    "omarchy-launch-editor",
    "omarchy-launch-webapp",
    "paccache",
    "pacman",
    "paru",
    "pkill",
    "smartctl",
    "snapper",
    "ssh",
    "ssh-add",
    "ssh-keygen",
    "sudo",
    "sysctl",
    "systemctl",
    "systemd-run",
    "udevadm",
    "update-desktop-database",
    "uname",
    "usermod",
    "uwsm-app",
    "wl-copy",
    "xdg-open",
    "yay",
];

/// `sudo` that logs, drops its own flags and runs the rest as the current user.
const SUDO: &str = r#"while [[ ${1:-} == -* ]]; do shift; done
if (($#)); then exec "$@"; fi"#;

pub struct Sandbox {
    dir: TempDir,
    env: BTreeMap<String, String>,
    pub opts: Globals,
}

pub struct Run {
    pub code: u8,
    pub stdout: String,
    pub stderr: String,
}

impl Default for Sandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl Sandbox {
    /// A connected machine named `testhost` with an empty config and no commits.
    pub fn new() -> Self {
        let dir = tempfile::Builder::new().prefix("lm-test-").tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).display().to_string();
        for name in ["home", "root", "repo", "bin", "omarchy", "calls", "fakes"] {
            fs::create_dir(dir.path().join(name)).unwrap();
        }
        let env = BTreeMap::from([
            ("HOME".into(), path("home")),
            ("LM_ROOT".into(), path("root")),
            ("OMARCHY_PATH".into(), path("omarchy")),
            ("PATH".into(), format!("{}:/usr/bin:/bin", path("bin"))),
            ("LM_TEST_CALLS".into(), path("calls")),
            ("LM_NO_TTY".into(), "1".into()),
            ("USER".into(), "tester".into()),
            ("LANG".into(), "C.UTF-8".into()),
            ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ("GIT_AUTHOR_NAME".into(), "Tester".into()),
            ("GIT_AUTHOR_EMAIL".into(), "tester@example.com".into()),
            ("GIT_COMMITTER_NAME".into(), "Tester".into()),
            ("GIT_COMMITTER_EMAIL".into(), "tester@example.com".into()),
        ]);
        let sandbox = Self { dir, env, opts: Globals::default() };
        for name in FAKES {
            sandbox.fake(name, "");
        }
        sandbox.fake("sudo", SUDO);
        sandbox.fake("uname", "echo testhost");
        sandbox.config(r#"{ "version": 1 }"#);
        let machine = Machine { repo: sandbox.repo(), host: "testhost".into() };
        sandbox.ctx().write_machine(&machine).unwrap();
        sandbox.git(&["init", "-q", "-b", "main"]);
        sandbox
    }

    pub fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    /// Stands in for `/`.
    pub fn root(&self) -> PathBuf {
        self.dir.path().join("root")
    }

    pub fn repo(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    pub fn omarchy(&self) -> PathBuf {
        self.dir.path().join("omarchy")
    }

    /// Room for anything else a test needs.
    pub fn dir(&self) -> &Path {
        self.dir.path()
    }

    /// The environment, to start the real `lm` binary with.
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    pub fn set_env(&mut self, key: &str, value: &str) {
        self.env.insert(key.into(), value.into());
    }

    pub fn ctx(&self) -> Ctx {
        Ctx::new(self.opts.clone(), self.env.clone()).unwrap()
    }

    /// Replaces `lomarchy.jsonc`.
    pub fn config(&self, text: &str) {
        fs::write(self.repo().join(NAME), text).unwrap();
    }

    /// Replaces a program with a bash script. Its arguments are logged first.
    ///
    /// The program is a link to a file nobody writes to. One that is written just
    /// before it starts can fail with "text file busy", when another test starts
    /// a process in between.
    pub fn fake(&self, name: &str, script: &str) {
        fs::write(self.dir.path().join("fakes").join(name), format!("{script}\n")).unwrap();
        let path = self.dir.path().join("bin").join(name);
        let _ = fs::remove_file(&path);
        // Without it the next program in PATH would run: the real one.
        let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/testkit/fake");
        assert!(Path::new(fake).is_file(), "{fake} is gone; if the checkout moved, run cargo clean");
        symlink(fake, path).unwrap();
    }

    /// Makes a fake program missing. A real one in `/usr/bin` still counts.
    pub fn without(&self, name: &str) {
        let _ = fs::remove_file(self.dir.path().join("bin").join(name));
    }

    /// The arguments of each call to a fake, joined with spaces.
    pub fn calls(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.dir.path().join("calls").join(name)).unwrap_or_default();
        text.lines().map(|line| line.replace('\x1f', " ")).collect()
    }

    /// Writes a file with its folders. `path` is relative to the sandbox, such
    /// as `home/.bashrc` or `root/etc/hosts`.
    pub fn write(&self, path: &str, text: &str) -> PathBuf {
        let path = self.dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, path: &str) -> String {
        let path = self.dir.path().join(path);
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
    }

    pub fn exists(&self, path: &str) -> bool {
        self.dir.path().join(path).symlink_metadata().is_ok()
    }

    /// Runs git in the config repo.
    pub fn git(&self, args: &[&str]) -> String {
        self.ctx().git().unwrap().text(args).unwrap()
    }

    /// Commits everything in the config repo.
    pub fn commit(&self, message: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", message]);
    }

    /// Adds a bare repo as `origin`, pushes to it and returns its folder.
    pub fn add_remote(&self) -> PathBuf {
        let bare = self.dir.path().join("remote.git");
        let text = bare.display().to_string();
        self.git(&["init", "-q", "--bare", "-b", "main", &text]);
        self.git(&["remote", "add", "origin", &text]);
        self.commit("start");
        self.git(&["push", "-q", "-u", "origin", "main"]);
        bare
    }

    /// Runs a command of this crate in-process and returns the exit code, for
    /// example `sandbox.lm(&commands(), &["save", "--no-push"])`. To check
    /// output, use `output`.
    pub fn lm(&self, defs: &[Def], args: &[&str]) -> u8 {
        let words = std::iter::once("lm").chain(args.iter().copied());
        let matches = match cli::app(defs).try_get_matches_from(words) {
            Ok(matches) => matches,
            Err(error) => panic!("{error}"),
        };
        let ctx = Ctx::new(cli::globals(&matches), self.env.clone()).unwrap();
        cli::dispatch(&ctx, defs, &matches)
    }

    /// Runs a program with this environment and collects its output. Pass a test
    /// binary or `env!("CARGO_BIN_EXE_lm")`.
    pub fn output(&self, program: &str, args: &[&str]) -> Run {
        let output = std::process::Command::new(program)
            .args(args)
            .env_clear()
            .envs(&self.env)
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        Run {
            code: output.status.code().unwrap_or(255) as u8,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }
}
