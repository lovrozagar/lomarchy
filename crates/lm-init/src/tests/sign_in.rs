//! Signing in as part of `lm init`.

use super::*;

const GITHUB: &str = "https://github.com/me/";
const ASKS_USER: &str = "fatal: could not read Username for 'https://host': terminal prompts disabled";

/// `gh` as version 2 behaves: messages on stderr, and it waits for the browser.
const GH: &str = r#"case "$1 $2" in
"auth token") [[ -e $HOME/signed-in ]] || exit 1 ;;
"auth login")
  echo >&2
  echo "! First copy your one-time code: AB12-CD34" >&2
  echo "Open this URL to continue in your web browser: https://github.com/login/device" >&2
  sleep 0.3
  touch "$HOME/signed-in"
  echo "Authentication complete." >&2 ;;
"auth setup-git") touch "$HOME/git-uses-gh" ;;
"repo create")
  name=${*: -1}
  /usr/bin/git init -q --bare -b main "$SERVER/$name" || exit 1
  echo "https://github.com/me/$name" ;;
esac"#;

fn github(sandbox: &mut Sandbox) {
    fake_server(sandbox, GITHUB, "[[ -e $HOME/git-uses-gh ]]", ASKS_USER);
    sandbox.fake("gh", GH);
    let server = sandbox.dir().join("server").display().to_string();
    sandbox.set_env("SERVER", &server);
}

fn with_browser(sandbox: &mut Sandbox) {
    sandbox.set_env("WAYLAND_DISPLAY", "wayland-1");
    sandbox.fake("wl-copy", r#"cat >"$LM_TEST_CALLS/copied""#);
}

#[test]
fn a_private_github_repo_signs_in_through_the_browser() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    with_browser(&mut sandbox);
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    let mut terminal = Terminal::start(&sandbox, &["init", "me/setup"]);
    terminal
        .expect("This repo is private. Press Enter to sign in to GitHub in your browser.")
        .send("\n");
    terminal.expect("Your code is AB12-CD34 (copied).\n");
    // It goes on by itself.
    terminal.expect("PLAN").expect("[y/N]").send("y\n");
    let (code, text) = terminal.finish();
    assert_eq!(code, 0, "{text}");
    assert_eq!(sandbox.calls("copied"), ["AB12-CD34"]);
    assert_eq!(sandbox.calls("xdg-open"), ["https://github.com/login/device"]);
    assert!(sandbox.calls("gh").iter().any(|call| call.starts_with("auth setup-git")));
    assert_eq!(git(&sandbox, DEFAULT, &["remote", "get-url", "origin"]), "https://github.com/me/setup");
    assert!(!text.to_lowercase().contains("phone"));
}

#[test]
fn over_ssh_the_link_and_code_are_printed() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    with_browser(&mut sandbox);
    sandbox.set_env("SSH_CONNECTION", "192.0.2.1 5000 192.0.2.2 22");
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    let mut terminal = Terminal::start(&sandbox, &["init", "me/setup", "--yes"]);
    terminal
        .expect("This repo is private.")
        .expect("https://github.com/login/device")
        .expect("AB12-CD34");
    assert_eq!(terminal.finish().0, 0);
    assert!(sandbox.calls("xdg-open").is_empty() && sandbox.calls("copied").is_empty());
}

#[test]
fn a_login_that_gh_already_has_is_used_without_asking() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    sandbox.write("home/signed-in", "");
    server_repo(&sandbox, "server/setup.git", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", "git@github.com:me/setup.git", "--yes"]);
    assert_eq!(run.code, 0, "{}{}", run.stdout, run.stderr);
    // The key was refused, and the login of gh works through HTTPS.
    assert!(git(&sandbox, DEFAULT, &["remote", "get-url", "origin"]).starts_with("https://github.com/"));
    assert!(!sandbox.calls("gh").iter().any(|call| call.starts_with("auth login")));
}

#[test]
fn a_public_repo_needs_no_sign_in() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    fake_server(&sandbox, GITHUB, "true", "");
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    assert_eq!(lm(&mut sandbox, &["init", "me/setup", "--yes"]).code, 0);
    assert!(sandbox.calls("gh").is_empty());
}

#[test]
fn a_sign_in_without_a_terminal_gives_exit_code_4() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    let run = lm(&mut sandbox, &["init", "me/setup", "--yes"]);
    assert!(run.code == 4 && run.stderr.contains("sign-in"), "{}", run.stderr);
    fake_server(&sandbox, "https://git.example.com/", "false", ASKS_USER);
    let run = lm(&mut sandbox, &["init", "https://git.example.com/me/setup", "--yes"]);
    assert!(run.code == 4 && run.stderr.contains("sign-in"), "{}", run.stderr);
    assert!(!sandbox.exists(DEFAULT));
}

#[test]
fn a_refused_sign_in_returns_to_the_question() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    with_browser(&mut sandbox);
    sandbox.fake("gh", r#"[[ $2 == login ]] && echo "error: access_denied" >&2; exit 1"#);
    let mut terminal = Terminal::start(&sandbox, &["init", "me/setup"]);
    terminal.expect("Press Enter to sign in").send("\n");
    terminal.expect("sign-in did not work: error: access_denied").expect("Link to your config repo");
    terminal.send("\x04");
    assert_eq!(terminal.finish().0, 4);
}

#[test]
fn gh_is_installed_when_it_is_missing() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    with_browser(&mut sandbox);
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    // Everything of the real system except a real `gh`.
    let tools = sandbox.dir().join("tools");
    std::fs::create_dir(&tools).unwrap();
    for entry in std::fs::read_dir("/usr/bin").unwrap().flatten() {
        if entry.file_name() != "gh" {
            std::os::unix::fs::symlink(entry.path(), tools.join(entry.file_name())).unwrap();
        }
    }
    let bin = sandbox.dir().join("bin");
    sandbox.set_env("PATH", &format!("{}:{}", bin.display(), tools.display()));
    std::fs::rename(bin.join("gh"), bin.join("gh-later")).unwrap();
    sandbox.fake("pacman", &format!("mv {0}/gh-later {0}/gh", bin.display()));
    let mut terminal = Terminal::start(&sandbox, &["init", "me/setup", "--yes"]);
    terminal.expect("Installing gh").expect("Press Enter to sign in").send("\n");
    assert_eq!(terminal.finish().0, 0);
    assert_eq!(sandbox.calls("pacman"), ["-S --needed --noconfirm github-cli"]);
    assert_eq!(sandbox.calls("sudo").len(), 1);
}

#[test]
fn a_new_private_github_repo_is_created() {
    let mut sandbox = new_machine();
    github(&mut sandbox);
    with_browser(&mut sandbox);
    let mut terminal = Terminal::start(&sandbox, &["init"]);
    terminal.expect("Enter to create a new one").send("\n").expect("q quit").send("\r");
    terminal.expect("Number").send("1\n").expect("Press Enter to sign in to GitHub").send("\n");
    terminal.expect("Name of the new repo").send("\n");
    terminal.expect("paste this link").expect("https://github.com/me/lomarchy-config");
    assert_eq!(terminal.finish().0, 0);
    assert!(sandbox.calls("gh").contains(&"repo create --private -- lomarchy-config".to_owned()));
    assert_eq!(git(&sandbox, "server/lomarchy-config", &["rev-list", "--count", "main"]), "1");
}

#[test]
fn another_host_takes_a_token_that_is_never_shown() {
    let sandbox = new_machine();
    let open = r#"grep -q "hunter2x" "$HOME/.git-credentials" 2>/dev/null"#;
    fake_server(&sandbox, "https://git.example.com/me/", open, ASKS_USER);
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    let mut terminal = Terminal::start(&sandbox, &["init", "https://git.example.com/me/setup", "--yes"]);
    terminal.expect("git.example.com needs a sign-in").expect("Number").send("1\n");
    terminal.expect("User name").send("me\n").expect("Access token");
    // The prompt is written before the echo is turned off.
    std::thread::sleep(Duration::from_millis(300));
    terminal.send("hunter2x\n");
    let (code, text) = terminal.finish();
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("not encrypted"), "{text}");
    assert!(!text.contains("hunter2x"), "{text}");
    assert_eq!(sandbox.read("home/.git-credentials"), "https://me:hunter2x@git.example.com\n");
    assert!(sandbox.read("home/.gitconfig").contains("https://git.example.com"));
    // Not even as an argument, which other users could see.
    assert!(sandbox.calls("git").iter().all(|call| !call.contains("hunter2x")));
}

#[test]
fn a_wrong_token_returns_to_the_question() {
    let sandbox = new_machine();
    fake_server(
        &sandbox,
        "https://git.example.com/me/",
        "false",
        "fatal: Authentication failed for 'x'",
    );
    let mut terminal = Terminal::start(&sandbox, &["init", "https://git.example.com/me/setup"]);
    terminal.expect("Number").send("1\n").expect("User name").send("\n").expect("Access token");
    std::thread::sleep(Duration::from_millis(300));
    terminal.send("wrong-one\n").expect("Authentication failed").expect("Link to your config repo");
    terminal.send("\x04");
    let (code, text) = terminal.finish();
    assert!(code == 4 && !text.contains("wrong-one"), "{text}");
}

#[test]
fn another_host_takes_a_new_ssh_key() {
    let sandbox = new_machine();
    let denied = "git@git.example.com: Permission denied (publickey).";
    fake_server(&sandbox, "git@git.example.com:me/", "[[ -e $HOME/key-added ]]", denied);
    server_repo(&sandbox, "server/setup.git", &[("lomarchy.jsonc", CONFIG)]);
    sandbox.fake(
        "ssh-keygen",
        r#"file=${*: -1}; mkdir -p "$HOME/.ssh"; echo private >"$file"; echo "ssh-ed25519 AAAATEST tester" >"$file.pub""#,
    );
    let mut terminal = Terminal::start(&sandbox, &["init", "git@git.example.com:me/setup.git", "--yes"]);
    terminal.expect("How do you want to sign in?").expect("Number").send("2\n");
    terminal.expect("ssh-ed25519 AAAATEST tester").expect("Press Enter when it is added.").send("\n");
    terminal.expect("does not accept the key yet");
    sandbox.write("home/key-added", "");
    terminal.send("\n");
    let (code, text) = terminal.finish();
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("private\n"));
    assert_eq!(sandbox.calls("ssh-keygen").len(), 1);
}

#[test]
fn a_password_in_the_link_is_stored_and_not_shown() {
    let mut sandbox = new_machine();
    let open = r#"grep -q "hunter2x" "$HOME/.git-credentials" 2>/dev/null"#;
    fake_server(&sandbox, "https://git.example.com/me/", open, ASKS_USER);
    server_repo(&sandbox, "server/setup", &[("lomarchy.jsonc", CONFIG)]);
    let run = lm(&mut sandbox, &["init", "https://me:hunter2x@git.example.com/me/setup", "--yes"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(!(run.stdout + &run.stderr).contains("hunter2x"));
    assert!(!sandbox.read(&format!("{DEFAULT}/.git/config")).contains("hunter2x"));
}
