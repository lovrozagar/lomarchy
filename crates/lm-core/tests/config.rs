use lm_core::{Config, ConfigFile, Size, config::*, config_file, failure};
use serde_json::json;
use std::path::Path;

const EXAMPLE: &str = include_str!("../../../examples/lomarchy.jsonc");

fn error(text: &str) -> String {
    let error = Config::parse(text, "lomarchy.jsonc").expect_err("should be refused");
    assert_eq!(failure::code(&error), failure::USAGE);
    error.to_string()
}

fn file(text: &str) -> ConfigFile {
    ConfigFile::from_text(Path::new("lomarchy.jsonc"), text)
}

#[test]
fn defaults_match_the_spec() {
    let config = Config::parse(r#"{ "version": 1 }"#, "x").unwrap();
    assert!(config.save.commit && config.save.push && config.save.secret_scan);
    assert_eq!(config.save.message, "save from {host} {time}");
    assert_eq!(config.save.schedule, Schedule::Off);
    assert_eq!(config.save.max_file_size, Size(5 << 20));
    assert!(config.apply.pull && config.apply.backup && config.apply.reload_hyprland);
    assert_eq!(config.apply.local_changes, LocalChanges::Ask);
    assert_eq!(config.apply.backup_dir, "~/.local/state/lomarchy/backup");
    assert_eq!(config.apply.backup_keep, 10);
    let capture = serde_json::to_value(&config.capture).unwrap();
    assert_eq!(capture.as_object().unwrap().len(), 9);
    assert!(capture.as_object().unwrap().values().all(|on| on == true));
    assert_eq!(config.packages.aur_helper, AurHelper::Yay);
    assert_eq!(config.commands.paths, ["~/.local/bin"]);
    assert_eq!((config.clean.stale_days, config.clean.pacman_keep), (14, 2));
    assert_eq!((config.clean.journal_max, config.clean.report_over), (Size(500 << 20), Size(1 << 30)));
    assert_eq!(config.clean.report_downloads_days, 90);
    assert_eq!(CleanTask::ALL.len(), 26);
    let deep: Vec<_> =
        CleanTask::ALL.iter().filter(|t| t.default_run() == TaskRun::Deep).map(|t| t.word()).collect();
    assert_eq!(deep, ["go-modules", "cargo-crates", "agent-sessions", "mise-all-downloads"]);
    assert_eq!(config.torrent.download_dir, "~/Downloads");
    assert_eq!(config.torrent.sources.len(), 5);
    assert!(!config.torrent.hide_dead && config.torrent.live_counts);
    assert_eq!((config.windows.apps_file, config.windows.wait_seconds), (None, 15));
}

#[test]
fn problems_name_their_line() {
    let cases = [
        ("{\n  \"version\": 1,\n  \"savee\": {}\n}", ":3: savee: unknown field"),
        (
            "{\n  \"version\": 1,\n  \"save\": {\n    \"pus\": true\n  }\n}",
            ":4: save.pus: unknown field",
        ),
        (
            "{\n  \"version\": 1,\n  \"save\": {\n    \"push\": \"yes\"\n  }\n}",
            ":4: save.push: invalid type",
        ),
        (
            "{\n  \"version\": 1,\n  \"save\": {\n    \"schedule\": \"often\"\n  }\n}",
            ":4: save.schedule: unknown variant",
        ),
        (
            "{\n  \"version\": 1,\n  \"save\": {\n    \"maxFileSize\": \"5\"\n  }\n}",
            ":4: save.maxFileSize: `5` is not a size",
        ),
        ("{\n  \"version\": 2\n}", ":2: version: version 2 is not supported"),
        ("{\n  \"files\": {}\n}", "missing field `version`"),
        (
            "{\n  \"version\": 1,\n  \"clones\": [\n    { \"path\": \"a\" }\n  ]\n}",
            ":4: clones.0: missing field `url`",
        ),
        (
            "{\n  \"version\": 1,\n  \"clean\": { \"tasks\": {\n    \"npmm\": \"on\"\n  } }\n}",
            ":4: clean.tasks.npmm: unknown field",
        ),
        (
            "{\n  \"version\": 1,\n  \"clean\": { \"tasks\": {\n    \"npm\": \"often\"\n  } }\n}",
            ":4: clean.tasks.npm: `often` is not one of",
        ),
        (
            "{\n  \"version\": 1,\n  \"clean\": { \"tasks\": {\n    \"npm\": { \"days\": 3 }\n  } }\n}",
            ":4: clean.tasks.npm.days: unknown field",
        ),
        (
            "{\n  \"version\": 1,\n  \"files\": { \"track\": [\n    \"ok\",\n    \"/etc/x\"\n  ] }\n}",
            ":5: files.track.1: `/etc/x` must be relative",
        ),
        ("{\n  \"version\": 1,\n  \"files\": { \"track\": [\"../x\"] }\n}", ":3: files.track.0:"),
        // Spelled like this, a secret would not be recognized as one.
        ("{\n  \"version\": 1,\n  \"secrets\": { \"track\": [\"./x\"] }\n}", ":3: secrets.track.0:"),
        ("{\n  \"version\": 1,\n  \"system\": { \"track\": [\"etc/x\"] }\n}", "must be absolute"),
        ("{\n  \"version\": 1,\n  \"version\": 1\n}", ":3: `version` is written twice"),
        ("{\n  \"version\": 1,\n  \"files\": [\n}", ":4:"),
        ("", "empty"),
    ];
    for (text, expected) in cases {
        let message = error(text);
        assert!(message.contains(expected), "expected `{expected}` in `{message}`");
    }
}

#[test]
fn a_task_is_a_word_or_an_object() {
    let config = Config::parse(EXAMPLE, "x").unwrap();
    assert_eq!(config.clean.task(CleanTask::Npm).run, TaskRun::Off);
    let docker = config.clean.task(CleanTask::Docker);
    assert_eq!((docker.run, docker.decide, docker.stale_days), (TaskRun::Deep, Decide::Ask, None));
    assert_eq!(config.clean.task(CleanTask::Bun).run, TaskRun::On);
}

#[test]
fn edits_keep_comments() {
    let mut config = file(EXAMPLE);
    config.set("save.schedule", &json!("weekly")).unwrap();
    config.set("clean.tasks.docker.decide", &json!("go")).unwrap();
    config.set("torrent.hideDead", &json!(true)).unwrap();
    assert!(config.push("files.track", &json!(".profile")).unwrap());
    assert!(!config.push("files.track", &json!(".profile")).unwrap());
    assert!(config.push("clean.keep", &json!("~/Games")).unwrap());
    assert!(config.pull("files.ignore", &json!("*.log")).unwrap());
    assert!(!config.pull("files.ignore", &json!("*.log")).unwrap());
    assert!(config.remove("hosts.laptop").unwrap());
    let text = config.text();
    for comment in ["// Machine -> this repo.", "// Hyprland"] {
        assert!(text.contains(comment), "{text}");
    }
    let config = config.config().unwrap();
    assert_eq!(config.save.schedule, Schedule::Weekly);
    assert_eq!(config.clean.task(CleanTask::Docker).decide, Decide::Go);
    assert_eq!(config.files.track, [".config/hypr", ".bashrc", ".profile"]);
    assert_eq!(config.clean.keep, ["~/Games"]);
    assert!(config.torrent.hide_dead && config.files.ignore.is_empty() && config.hosts.is_empty());
}

#[test]
fn an_edit_changes_only_its_line() {
    let mut config = file(EXAMPLE);
    config.set("files.track.1", &json!(".zshrc")).unwrap();
    let changed: Vec<_> = EXAMPLE.lines().zip(config.text().lines()).filter(|(a, b)| a != b).collect();
    assert_eq!(changed, [("      \".bashrc\"", "      \".zshrc\"")]);
}

#[test]
fn a_word_task_becomes_an_object() {
    let mut config = file(EXAMPLE);
    config.set("clean.tasks.npm", &json!({ "run": "on", "decide": "go" })).unwrap();
    assert_eq!(config.config().unwrap().clean.task(CleanTask::Npm).decide, Decide::Go);
}

#[test]
fn an_invalid_edit_changes_nothing() {
    let mut config = file(EXAMPLE);
    for (key, value) in [("save.push", json!("yes")), ("save.nope", json!(1)), ("version.x", json!(1))] {
        let error = config.set(key, &value).expect_err(key);
        assert_eq!(failure::code(&error), failure::USAGE, "{key}: {error}");
    }
    assert_eq!(config.text(), EXAMPLE);
}

#[test]
fn get_fills_in_defaults() {
    let config = file(EXAMPLE);
    assert_eq!(config.get("save.schedule").unwrap(), json!("daily"));
    assert_eq!(config.get("save.push").unwrap(), json!(true));
    assert_eq!(config.get("save.maxFileSize").unwrap(), json!("5MB"));
    assert_eq!(config.written("save.push").unwrap(), None);
    assert!(config.get("save.nope").is_err());
}

#[test]
fn a_quoted_part_may_have_dots() {
    let mut config = file(r#"{ "version": 1, "hosts": { "pc.example.com": { "files": ["a"] } } }"#);
    let key = format!("hosts.{}.files", config_file::part("pc.example.com"));
    assert_eq!(key, r#"hosts."pc.example.com".files"#);
    assert_eq!(config.get(&key).unwrap(), json!(["a"]));
    assert!(config.push(&key, &json!("b")).unwrap() && config.pull(&key, &json!("a")).unwrap());
    config.set(r#"hosts."new.host".files"#, &json!(["c"])).unwrap();
    let hosts = config.config().unwrap().hosts;
    assert_eq!(
        (&hosts["pc.example.com"].files, &hosts["new.host"].files),
        (&vec!["b".into()], &vec!["c".into()])
    );
    for key in ["a..b", ".a", "a.", "\"a", "\"a\"b"] {
        assert_eq!(failure::code(&config.written(key).expect_err(key)), failure::USAGE);
    }
    let message = error("{ \"version\": 1, \"hosts\": {\n \"a.b\": { \"files\": [\n\"/x\"] } } }");
    assert!(message.contains(r#":3: hosts."a.b".files.0:"#), "{message}");
    let message = error("{ \"version\": 1, \"hosts\": {\n \"a.b\": {\n \"nope\": 1 } } }");
    assert!(message.contains(r#":3: hosts."a.b".nope:"#), "{message}");
}

#[test]
fn only_comments_and_trailing_commas_are_added_to_json() {
    assert!(Config::parse("{ // a\n \"version\": 1, /* b */ }", "x").is_ok());
    for text in [
        "{ version: 1 }",
        "{ 'version': 1 }",
        "{ \"version\": 0x1 }",
        "{ \"version\": +1 }",
        "{ \"version\": 1 \"files\": {} }",
    ] {
        error(text);
    }
}

/// `LM_UPDATE_SCHEMA=1 cargo test -p lm-core` rewrites the file.
#[test]
fn the_published_schema_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schema/v1.json");
    let text = serde_json::to_string_pretty(&Config::json_schema()).unwrap() + "\n";
    if std::env::var_os("LM_UPDATE_SCHEMA").is_some() {
        std::fs::create_dir_all(Path::new(path).parent().unwrap()).unwrap();
        std::fs::write(path, &text).unwrap();
    }
    assert!(std::fs::read_to_string(path).unwrap_or_default() == text, "run with LM_UPDATE_SCHEMA=1");
}

/// A real config can be kept in the untracked `tests/private/`.
#[test]
fn a_private_config_loads_and_survives_edits() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/private/lomarchy.jsonc");
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let mut config = file(&text);
    config.config().unwrap();
    config.set("save.schedule", &json!("weekly")).unwrap();
    assert!(config.push("files.track", &json!(".config/new")).unwrap());
    assert!(config.pull("files.track", &json!(".config/new")).unwrap());
    config.set("save.schedule", &json!("daily")).unwrap();
    let changed = text.lines().zip(config.text().lines()).filter(|(a, b)| a != b).count();
    assert!(changed <= 1, "{changed} lines changed");
}
