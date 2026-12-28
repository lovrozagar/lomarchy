//! `lm config`

use std::os::unix::fs::PermissionsExt;

use lm_core::testkit::{Run, Sandbox};
use serde_json::Value;

fn lm(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.output(env!("CARGO_BIN_EXE_lm"), args)
}

fn json(run: &Run) -> Value {
    serde_json::from_str(&run.stdout)
        .unwrap_or_else(|error| panic!("{error}: {} {}", run.stdout, run.stderr))
}

/// A config with an area of each kind, and files for most of them.
fn areas() -> Sandbox {
    let mut sandbox = Sandbox::new();
    sandbox.config(
        r#"{
  "version": 1,
  "files": {
    "track": [
      // Window manager
      ".config/tiler/keys.lua",
      ".config/tiler/looks.lua",

      ".config/shell/bar", // The bar
      ".config/term",
      ".bashrc",
      ".config/gone.toml"
    ],
    "ignore": ["*.log"]
  },
  "system": { "track": ["/etc/samba/smb.conf"], "patches": ["fix"] },
  "hosts": { "testhost": { "files": [".config/tiler/screens.lua"] } }
}"#,
    );
    for file in
        ["tiler/keys.lua", "tiler/looks.lua", "tiler/screens.lua", "shell/bar/bar.json", "term/term.ini"]
    {
        sandbox.write(&format!("home/.config/{file}"), "{}");
    }
    sandbox.write("home/.config/term/old.log", "");
    sandbox.write("home/.bashrc", "");
    sandbox.write("root/etc/samba/smb.conf", "");
    sandbox.write("root/usr/local/bin/fix", "");
    sandbox.fake("my-editor", "");
    sandbox.set_env("EDITOR", "my-editor --wait");
    sandbox
}

#[test]
fn list_groups_files_by_app() {
    let sandbox = areas();
    let run = lm(&sandbox, &["config", "list"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let text = run.stdout.replace(&sandbox.dir().display().to_string(), "<dir>");
    insta::assert_snapshot!("list", text);
    let rows = json(&lm(&sandbox, &["--json", "config", "list"]));
    assert_eq!(rows[0]["area"], "lomarchy");
    let gone = rows.as_array().unwrap().iter().find(|row| row["area"] == "gone").unwrap();
    assert_eq!(gone["exists"], false);
}

#[test]
fn edit_finds_the_file() {
    let sandbox = areas();
    for (area, file) in [
        (&["lomarchy"][..], "repo/lomarchy.jsonc"),
        (&[], "repo/lomarchy.jsonc"),
        (&["bar"], "home/.config/shell/bar/bar.json"),
        (&["shell"], "home/.config/shell/bar/bar.json"),
        (&["TERM"], "home/.config/term/term.ini"),
        (&["keys"], "home/.config/tiler/keys.lua"),
        (&["tiler/looks.lua"], "home/.config/tiler/looks.lua"),
        (&["~/.config/tiler/screens"], "home/.config/tiler/screens.lua"),
        (&["bashrc"], "home/.bashrc"),
    ] {
        let run = lm(&sandbox, &[&["config", "edit"], area].concat());
        assert_eq!(run.code, 0, "{area:?}: {}", run.stderr);
        let expected = format!("--wait {}", sandbox.dir().join(file).display());
        assert_eq!(sandbox.calls("my-editor").last(), Some(&expected), "{area:?}");
    }
}

#[test]
fn edit_explains_what_it_cannot_open() {
    let sandbox = areas();
    let run = lm(&sandbox, &["config", "edit", "tilr"]);
    assert_eq!(run.code, 2);
    assert!(
        run.stderr.contains("Did you mean `tiler`?") && run.stderr.contains("Areas: lomarchy, bashrc")
    );
    let run = lm(&sandbox, &["config", "edit", "tiler"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("3 files") && run.stderr.contains("~/.config/tiler/keys.lua"));
    let run = lm(&sandbox, &["config", "edit", "gone"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("lm apply"));
    assert!(sandbox.calls("my-editor").is_empty());
}

#[test]
fn edit_chooses_the_editor() {
    let mut sandbox = areas();
    for name in ["visual", "omarchy-launch-editor"] {
        sandbox.fake(name, "");
    }
    sandbox.set_env("VISUAL", "visual");
    assert_eq!(lm(&sandbox, &["config", "edit", "bashrc"]).code, 0);
    assert_eq!(sandbox.calls("visual").len(), 1);
    sandbox.set_env("VISUAL", "");
    sandbox.set_env("EDITOR", " ");
    assert_eq!(lm(&sandbox, &["config", "edit", "bashrc"]).code, 0);
    let file = sandbox.home().join(".bashrc").display().to_string();
    assert_eq!(sandbox.calls("omarchy-launch-editor"), [format!("--inline {file}")]);
    sandbox.without("omarchy-launch-editor");
    // Without /usr/bin, so an editor installed on this computer never opens.
    let bin = sandbox.dir().join("bin");
    for name in ["bash", "touch"] {
        std::os::unix::fs::symlink(format!("/usr/bin/{name}"), bin.join(name)).unwrap();
    }
    sandbox.set_env("PATH", &bin.display().to_string());
    let run = lm(&sandbox, &["config", "edit", "bashrc"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("set EDITOR"));
    let launcher = sandbox.write("omarchy/bin/omarchy-launch-editor", "#!/bin/bash\ntouch ~/opened\n");
    std::fs::set_permissions(launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(lm(&sandbox, &["config", "edit", "bashrc"]).code, 0);
    assert!(sandbox.exists("home/opened"));
}

#[test]
fn edit_uses_sudo_for_system_files_after_asking() {
    let sandbox = areas();
    sandbox.fake("sudo", "echo \"$SUDO_EDITOR\" >~/editor");
    let run = lm(&sandbox, &["config", "edit", "samba"]);
    assert_eq!(run.code, 4);
    assert!(run.stdout.contains("opens with sudo") && sandbox.calls("sudo").is_empty());
    assert_eq!(lm(&sandbox, &["config", "edit", "samba", "--dry-run"]).code, 0);
    assert!(sandbox.calls("sudo").is_empty());
    assert_eq!(lm(&sandbox, &["config", "edit", "samba", "--yes"]).code, 0);
    let file = sandbox.root().join("etc/samba/smb.conf");
    assert_eq!(sandbox.calls("sudo"), [format!("-e {}", file.display())]);
    assert_eq!(sandbox.read("home/editor"), "my-editor --wait\n");
}

#[test]
fn edit_checks_the_config_afterwards() {
    let sandbox = areas();
    sandbox.config("{ broken");
    let run = lm(&sandbox, &["config", "edit"]);
    assert_eq!(run.code, 2, "a broken config still opens");
    assert_eq!(sandbox.calls("my-editor").len(), 1);
    assert!(run.stderr.contains("lomarchy.jsonc:1:"));
    sandbox.fake("my-editor", "echo '{ \"version\": 1 }' >\"$2\"");
    assert_eq!(lm(&sandbox, &["config", "edit"]).code, 0);
    sandbox.fake("my-editor", "exit 3");
    assert_eq!(lm(&sandbox, &["config", "edit"]).code, 1);
}

#[test]
fn get_prints_values_and_defaults() {
    let sandbox = Sandbox::new();
    sandbox.config(r#"{ "version": 1, "files": { "track": [".a"] } }"#);
    for (key, text) in [
        ("save.schedule", "off"),
        ("clean.staleDays", "14"),
        ("files.track.0", ".a"),
        ("windows.appsFile", "null"),
        ("files", "{\n  \"track\": [\n    \".a\"\n  ],\n  \"ignore\": []\n}"),
    ] {
        assert_eq!(lm(&sandbox, &["config", "get", key]).stdout.trim_end(), text);
    }
    assert_eq!(json(&lm(&sandbox, &["config", "get", "save.schedule", "--json"])), "off");
    let run = lm(&sandbox, &["config", "get", "save.nope"]);
    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
}

#[test]
fn set_keeps_comments_and_reads_json() {
    let sandbox = Sandbox::new();
    sandbox.config("{\n  \"version\": 1, // format\n  \"clean\": { \"staleDays\": 14 }\n}\n");
    for args in [["save.message", "hello there"], ["clean.staleDays", "30"], ["files.track", "[\".a\"]"]]
    {
        let run = lm(&sandbox, &["config", "set", args[0], args[1]]);
        assert_eq!(run.code, 0, "{}", run.stderr);
    }
    let text = sandbox.read("repo/lomarchy.jsonc");
    assert!(text.contains("\"version\": 1, // format") && text.contains("\"staleDays\": 30"), "{text}");
    assert_eq!(lm(&sandbox, &["config", "get", "save.message"]).stdout, "hello there\n");
    assert_eq!(lm(&sandbox, &["config", "get", "files.track.0"]).stdout, ".a\n");
    let run = lm(&sandbox, &["config", "set", "save.push", "false", "--json"]);
    assert_eq!(json(&run), serde_json::json!({ "key": "save.push", "value": false }));
}

#[test]
fn a_refused_set_changes_nothing() {
    let sandbox = Sandbox::new();
    let before = sandbox.read("repo/lomarchy.jsonc");
    for (key, value, message) in [
        ("clean.staleDays", "-1", "clean.staleDays"),
        ("clean.staleDays", "soon", "clean.staleDays"),
        ("save.schedule", "yearly", "daily"),
        ("save.nope", "1", "nope"),
        ("files.track", "[\"/etc/x\"]", "must be relative"),
    ] {
        let run = lm(&sandbox, &["config", "set", key, value]);
        assert_eq!(run.code, 2, "{key}");
        assert!(run.stderr.contains(message), "{key}: {}", run.stderr);
    }
    let run = lm(&sandbox, &["-n", "config", "set", "save.schedule", "daily"]);
    assert_eq!(run.code, 0);
    assert!(run.stdout.contains("would set save.schedule"));
    assert_eq!(sandbox.read("repo/lomarchy.jsonc"), before);
}

#[test]
fn path_and_schema() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo().display().to_string();
    assert_eq!(lm(&sandbox, &["config", "path"]).stdout.trim(), repo);
    assert_eq!(json(&lm(&sandbox, &["config", "schema"]))["type"], "object");
    std::fs::remove_file(sandbox.ctx().paths.machine()).unwrap();
    assert_eq!(lm(&sandbox, &["config", "schema"]).code, 0, "it needs no repo");
    for command in ["path", "list", "check", "edit"] {
        let run = lm(&sandbox, &["config", command]);
        assert_eq!(run.code, 2, "{command}");
        assert!(run.stderr.contains("lm init"));
    }
}

fn problems(sandbox: &Sandbox) -> Vec<String> {
    let run = lm(sandbox, &["config", "check", "--json"]);
    let found = json(&run);
    let found = found["problems"].as_array().unwrap();
    assert_eq!(run.code, if found.is_empty() { 0 } else { 3 }, "{}", run.stderr);
    let text = lm(sandbox, &["config", "check"]);
    assert_eq!(text.code, run.code);
    if found.is_empty() {
        assert_eq!(text.stdout.trim(), "No problems found.");
        return vec![];
    }
    text.stdout.lines().map(str::to_owned).collect()
}

#[test]
fn check_reports_an_invalid_config_with_its_lines() {
    let sandbox = Sandbox::new();
    assert!(problems(&sandbox).is_empty());
    sandbox
        .config("{\n  \"version\": 1,\n  \"files\": { \"track\": [\n    \"/a\",\n    \"~/b\"\n  ] }\n}");
    let found = problems(&sandbox);
    assert_eq!(found.len(), 2);
    assert!(found[0].starts_with("lomarchy.jsonc:4: files.track.0:"), "{found:?}");
    let json = json(&lm(&sandbox, &["config", "check", "--json"]));
    assert_eq!(json["problems"][1]["line"], 5);
}

#[test]
fn check_reads_tracked_files_on_both_sides() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1, "save": { "maxFileSize": "1KB" },
             "files": { "track": [".config/app", ".only"], "ignore": ["*.bak.json"] },
             "system": { "track": ["/etc/x.toml"] } }"#,
    );
    sandbox.write("home/.config/app/good.json", "{ \"a\": 1, } // fine\n");
    sandbox.write("home/.config/app/bad.json", "{\n  \"a\" 1\n}");
    sandbox.write("home/.config/app/bad.jsonc", "{");
    sandbox.write("home/.config/app/deep/bad.toml", "a = 1\n\nb =\n");
    sandbox.write("home/.config/app/old.bak.json", "{");
    sandbox.write("home/.config/app/huge.json", &"{".repeat(3000));
    sandbox.write("home/.config/app/notes.txt", "{");
    std::os::unix::fs::symlink("gone", sandbox.home().join(".config/app/link.json")).unwrap();
    // The same mistake in both copies is one problem.
    sandbox.write("repo/home/.config/app/bad.json", "{\n  \"a\" 1\n}");
    sandbox.write("repo/home/.config/app/good.json", "{ \"a\": }");
    sandbox.write("repo/home/.only", "");
    let locked = sandbox.write("root/etc/x.toml", "x");
    std::fs::set_permissions(locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    let found = problems(&sandbox);
    let repo = sandbox.repo().display().to_string();
    let places: Vec<_> = found
        .iter()
        .map(|line| line.splitn(3, ':').take(2).collect::<Vec<_>>().join(":").replace(&repo, "<repo>"))
        .collect();
    assert_eq!(
        places,
        [
            "~/.config/app/bad.json:2",
            "~/.config/app/bad.jsonc:1",
            "~/.config/app/deep/bad.toml:3",
            "<repo>/home/.config/app/good.json:1"
        ],
        "{found:?}"
    );
}

#[test]
fn check_follows_references() {
    let sandbox = Sandbox::new();
    sandbox.config(
        r#"{ "version": 1,
          "files": { "track": [".here", ".saved", ".nowhere"] },
          "system": { "patches": ["whole", "half"] },
          "hosts": { "other": { "files": [".elsewhere"] } },
          "secrets": { "track": [".key", ".locked", ".lost"] },
          "windows": { "appsFile": "~/apps.json" },
          "installers": [{ "name": "a", "check": "true", "run": "installers/a.sh" },
                         { "name": "b", "check": "true", "run": "installers/b.sh" }],
          "scenes": { "work": { "script": "scenes/work" }, "none": { "script": "scenes/none" } } }"#,
    );
    sandbox.write("home/.here", "");
    sandbox.write("repo/home/.saved", "");
    sandbox.write("home/.key", "");
    sandbox.write("repo/secrets/files/.locked.age", "");
    for file in ["usr/local/bin/whole", "etc/pacman.d/hooks/whole.hook", "usr/local/bin/half"] {
        sandbox.write(&format!("root/{file}"), "");
    }
    let good = sandbox.write("repo/installers/a.sh", "");
    std::fs::set_permissions(good, std::fs::Permissions::from_mode(0o755)).unwrap();
    sandbox.write("repo/installers/b.sh", "");
    sandbox.write("repo/scenes/work", "");
    let found = problems(&sandbox);
    let expected = [
        "scenes.none.script: scenes/none is not a file",
        "scenes.work.script: scenes/work is not executable; run chmod +x",
        "installers.1.run: installers/b.sh is not executable",
        ".nowhere is not on this machine and not in the config repo",
        "system.patches: `half` is incomplete: /etc/pacman.d/hooks/half.hook",
        "secrets.track: .lost is not",
        "windows.appsFile: ~/apps.json cannot be read",
    ];
    assert_eq!(found.len(), expected.len(), "{found:#?}");
    for (line, part) in found.iter().zip(expected) {
        assert!(line.starts_with("lomarchy.jsonc: ") && line.contains(part), "{line}");
    }
    sandbox.write("home/apps.json", "[\n{]");
    assert!(problems(&sandbox).iter().any(|line| line.contains("~/apps.json:2:")));
}
