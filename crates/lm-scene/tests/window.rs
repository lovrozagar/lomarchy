mod common;

use std::time::{Duration, Instant};

use common::{Desktop, moved, window, with};
use serde_json::json;

#[test]
fn lists_windows_with_their_app() {
    let desktop = Desktop::new(&[
        window("0x3", "mystery", "What is this", 2, 0),
        window("0x1", "editor", "a.txt", 1, 1),
        with(window("0x2", "browser", "Inbox", 1, 2), "tags", json!(["work*"])),
        with(window("0x4", "editor", "gone", 1, 3), "mapped", json!(false)),
        with(window("0x5", "editor", "swallowed", 1, 4), "hidden", json!(true)),
    ]);
    let run = desktop.run(&["window", "list"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert_eq!(
        run.stdout,
        "Editor        1  a.txt\nWork Browser  1  Inbox\nmystery       2  What is this\n"
    );
    let list = desktop.json(&["window", "list"]);
    assert_eq!(list.as_array().unwrap().len(), 3);
    assert_eq!(
        list[2],
        json!({ "app": null, "class": "mystery", "title": "What is this", "workspace": "2",
                "address": "0x3", "focused": true })
    );
}

#[test]
fn an_open_window_is_brought_to_the_workspace_without_a_launch() {
    let desktop = Desktop::new(&[
        window("0x1", "editor", "old", 2, 5),
        window("0x2", "editor", "recent", 3, 1),
        window("0x3", "other", "front", 1, 0),
    ]);
    let result = desktop.json(&["window", "open", "editor", "--workspace", "4"]);
    assert_eq!(result["action"], "moved");
    assert_eq!(result["window"]["address"], "0x2", "the most recently focused one");
    assert_eq!(result["window"]["workspace"], "4");
    assert_eq!(desktop.dispatched(), [moved("0x2", "4")]);
    assert!(desktop.sandbox.calls("example-editor").is_empty());
}

#[test]
fn without_a_workspace_it_comes_to_the_active_one() {
    let desktop = Desktop::new(&[window("0x1", "editor", "a", 2, 1)]);
    assert_eq!(desktop.run(&["window", "open", "Editor"]).code, 0);
    assert_eq!(desktop.dispatched(), [moved("0x1", "1")]);
}

#[test]
fn a_window_already_there_is_left_alone() {
    let desktop = Desktop::new(&[window("0x1", "editor", "a", 4, 1)]);
    let result = desktop.json(&["window", "open", "Editor", "--workspace", "4"]);
    assert_eq!(result["action"], "unchanged");
    let left = desktop.json(&["window", "open", "Editor", "--workspace", "9", "--running", "leave"]);
    assert_eq!(left["action"], "unchanged");
    assert!(desktop.dispatched().is_empty());
}

#[test]
fn opens_waits_and_places_a_new_window() {
    let desktop = Desktop::new(&[window("0x9", "other", "x", 1, 0)]);
    desktop.wait_seconds(5);
    let after = [window("0x9", "other", "x", 1, 1), window("0x1", "editor", "a", 1, 0)];
    desktop.starts("example-editor", 0.4, &after);
    let result = desktop.json(&["window", "open", "Editor", "--workspace", "special:notes"]);
    assert_eq!(result["action"], "opened");
    assert_eq!(result["window"]["address"], "0x1");
    assert_eq!(desktop.sandbox.calls("example-editor"), ["--flag"]);
    assert_eq!(desktop.dispatched(), [moved("0x1", "special:notes")]);
}

#[test]
fn a_new_window_stays_where_it_opened_without_a_workspace() {
    let desktop = Desktop::new(&[]);
    desktop.starts("example-editor", 0.0, &[window("0x1", "editor", "a", 7, 0)]);
    assert_eq!(desktop.run(&["window", "open", "Editor"]).code, 0);
    assert!(desktop.dispatched().is_empty());
}

#[test]
fn new_wants_another_window() {
    let old = window("0x1", "editor", "a", 1, 1);
    let desktop = Desktop::new(std::slice::from_ref(&old));
    let run = desktop.run(&["window", "open", "Editor", "--running", "new"]);
    assert_eq!(run.code, 1, "the old window is not a new one");
    assert!(run.stderr.contains("no new window of Editor appeared within 1 second"), "{}", run.stderr);

    desktop.starts("example-editor", 0.0, &[old, window("0x2", "editor", "b", 1, 0)]);
    let result = desktop.json(&["window", "open", "Editor", "--running", "new", "--workspace", "3"]);
    assert_eq!(result["window"]["address"], "0x2");
    assert_eq!(desktop.dispatched(), [moved("0x2", "3")]);
}

#[test]
fn arguments_always_launch_and_reach_the_app_unchanged() {
    let desktop = Desktop::new(&[window("0x1", "browser", "a", 2, 1)]);
    let args = [
        "window",
        "open",
        "Browser",
        "--workspace",
        "3",
        "--",
        "https://example.com/?a=1&b=$HOME",
        "--x y",
    ];
    let result = desktop.json(&args);
    assert_eq!(result["action"], "moved", "a tab in the window that was open");
    assert_eq!(desktop.sandbox.calls("example-browser"), ["https://example.com/?a=1&b=$HOME --x y"]);
    assert_eq!(desktop.dispatched(), [moved("0x1", "3")]);
}

#[test]
fn leave_with_arguments_launches_but_does_not_move() {
    let desktop = Desktop::new(&[window("0x1", "browser", "a", 2, 1)]);
    let args = ["window", "open", "Browser", "--workspace", "3", "--running", "leave", "--", "x"];
    assert_eq!(desktop.json(&args)["action"], "unchanged");
    assert_eq!(desktop.sandbox.calls("example-browser"), ["x"]);
    assert!(desktop.dispatched().is_empty());
}

#[test]
fn a_new_window_wins_over_the_one_that_was_open() {
    let old = window("0x1", "editor", "other project", 2, 0);
    let desktop = Desktop::new(std::slice::from_ref(&old));
    desktop.wait_seconds(5);
    desktop.starts("example-editor", 0.5, &[old, window("0x2", "editor", "project", 1, 1)]);
    let result = desktop.json(&["window", "open", "Editor", "--workspace", "3", "--", "project"]);
    assert_eq!(result["window"]["address"], "0x2");
    assert_eq!(result["action"], "opened");
}

#[test]
fn the_title_picks_the_window() {
    let one = window("0x1", "editor", "one", 2, 0);
    let two = window("0x2", "editor", "two", 2, 1);
    let desktop = Desktop::new(&[one.clone(), two]);
    assert_eq!(desktop.run(&["window", "open", "Editor", "--title", "^tw"]).code, 0);
    assert_eq!(desktop.dispatched(), [moved("0x2", "1")]);

    // The open window changes its title, as a browser does for a new tab.
    desktop.starts("example-editor", 0.3, &[with(one, "title", json!("three"))]);
    let result = desktop.json(&["window", "open", "Editor", "--title", "three", "--workspace", "5"]);
    assert_eq!(result["action"], "moved");
    assert_eq!(result["window"]["address"], "0x1");

    let run = desktop.run(&["window", "open", "Editor", "--title", "four"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("three"), "names the titles that are open: {}", run.stderr);
    assert_eq!(desktop.run(&["window", "open", "Editor", "--title", "("]).code, 2);
}

#[test]
fn a_window_that_never_comes_is_an_error() {
    let desktop = Desktop::new(&[]);
    let unrelated = [window("0x8", "other", "x", 1, 0)];
    desktop.starts("example-editor", 0.0, &unrelated);
    let started = Instant::now();
    let run = desktop.run(&["window", "open", "Editor", "--workspace", "2"]);
    assert_eq!(run.code, 1);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(run.stderr.contains("no window of Editor appeared within 1 second"), "{}", run.stderr);
    assert!(run.stderr.contains("example-editor --flag"), "names the launch command: {}", run.stderr);
    assert!(desktop.dispatched().is_empty());
}

#[test]
fn the_app_outlives_lm_and_its_output_stays_out() {
    let desktop = Desktop::new(&[]);
    let done = desktop.sandbox.dir().join("done");
    desktop.starts("example-editor", 0.0, &[window("0x1", "editor", "a", 1, 0)]);
    let next = desktop.sandbox.dir().join("example-editor.json");
    let shown = desktop.sandbox.dir().join("clients.json");
    desktop.sandbox.fake(
        "example-editor",
        &format!(
            "echo noise; echo noise >&2; mv '{}' '{}'; sleep 1.5; ps -o sid= -p $$ >'{}'",
            next.display(),
            shown.display(),
            done.display()
        ),
    );
    let started = Instant::now();
    let run = desktop.run(&["window", "open", "Editor"]);
    assert_eq!(run.code, 0);
    assert!(started.elapsed() < Duration::from_millis(1400), "does not wait for the app to end");
    assert!(!run.stdout.contains("noise") && !run.stderr.contains("noise"));
    for _ in 0..50 {
        if std::fs::read_to_string(&done).is_ok_and(|text| !text.is_empty()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("the app was stopped with lm");
}

#[test]
fn a_dry_run_only_tells() {
    let desktop = Desktop::new(&[window("0x1", "browser", "a", 2, 1)]);
    let run = desktop.run(&["--dry-run", "window", "open", "Editor", "--workspace", "2"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("would run") && run.stdout.contains("example-editor"), "{}", run.stdout);
    assert_eq!(desktop.run(&["--dry-run", "window", "open", "Browser"]).code, 0);
    assert_eq!(desktop.run(&["--dry-run", "window", "focus", "Browser"]).code, 0);
    let there = desktop.run(&["--dry-run", "window", "open", "Browser", "--workspace", "2"]);
    assert!(there.stdout.contains("already open on workspace 2"), "{}", there.stdout);
    assert!(desktop.dispatched().is_empty() && desktop.sandbox.calls("example-editor").is_empty());
}

#[test]
fn tags_tell_windows_of_one_class_apart() {
    let desktop = Desktop::new(&[
        with(window("0x1", "browser", "a", 2, 0), "tags", json!(["dark*"])),
        with(window("0x2", "browser", "b", 2, 1), "tags", json!(["work"])),
        with(window("0x3", "browser", "c", 2, 2), "tags", json!(["other"])),
    ]);
    assert_eq!(desktop.json(&["window", "focus", "Browser"])["window"]["address"], "0x3");
    assert_eq!(desktop.json(&["window", "focus", "Work Browser"])["window"]["address"], "0x2");
}

#[test]
fn a_window_in_the_back_of_a_group_counts_as_open() {
    let grouped = with(window("0x1", "editor", "a", 2, 3), "hidden", json!(true));
    let desktop = Desktop::new(&[with(grouped, "grouped", json!(["0x1", "0x2"]))]);
    assert_eq!(desktop.json(&["window", "focus", "Editor"])["window"]["address"], "0x1");
}

#[test]
fn focus() {
    let desktop =
        Desktop::new(&[window("0x1", "editor", "one", 2, 0), window("0x2", "editor", "two", 2, 1)]);
    assert_eq!(desktop.run(&["window", "focus", "Editor", "--title", "two"]).code, 0);
    assert_eq!(desktop.dispatched(), [r#"hl.dsp.focus({ window = "address:0x2" })"#]);
    let run = desktop.run(&["window", "focus", "Notes"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("Notes is not open"), "{}", run.stderr);
    let run = desktop.run(&["window", "focus", "Editor", "--title", "three"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("three"), "{}", run.stderr);
}

#[test]
fn an_unknown_app_is_wrong_usage_with_the_closest_names() {
    let desktop = Desktop::new(&[]);
    desktop.desktop_entry("org.example.Edited", "Name=Edited\nExec=edited");
    desktop.desktop_entry("org.example.Hidden", "Name=Editox\nExec=editox\nNoDisplay=true");
    for command in ["open", "focus"] {
        let run = desktop.run(&["window", command, "editr"]);
        assert_eq!(run.code, 2);
        assert!(run.stderr.contains("Editor, Edited"), "{}", run.stderr);
        assert!(!run.stderr.contains("Editox"), "{}", run.stderr);
    }
    assert_eq!(desktop.run(&["window", "open", ""]).code, 2);
}

#[test]
fn an_installed_app_opens_by_its_name() {
    let desktop = Desktop::new(&[]);
    desktop.desktop_entry(
        "org.example.Files",
        "Name=Files\nExec=files %U\n[Desktop Action new]\nName=Other\nExec=files --other",
    );
    desktop.starts("uwsm-app", 0.0, &[window("0x1", "org.example.Files", "home", 1, 0)]);
    let result = desktop.json(&["window", "open", "files", "--workspace", "2", "--", "/tmp"]);
    assert_eq!(result["app"], "Files");
    let entry = desktop.sandbox.root().join("usr/share/applications/org.example.Files.desktop");
    assert_eq!(desktop.sandbox.calls("uwsm-app"), [format!("-- {} /tmp", entry.display())]);
    assert_eq!(desktop.dispatched(), [moved("0x1", "2")]);
    assert_eq!(desktop.json(&["window", "list"])[0]["app"], "Files");
    assert_eq!(desktop.run(&["window", "focus", "org.example.files"]).code, 0, "its id works too");
}

#[test]
fn an_installed_app_that_takes_no_arguments_says_so() {
    let desktop = Desktop::new(&[]);
    desktop.desktop_entry("clock", "Name=Clock\nExec=clock");
    let run = desktop.run(&["window", "open", "Clock", "--", "x"]);
    assert_eq!(run.code, 2);
    assert!(run.stderr.contains("takes no arguments"), "{}", run.stderr);
    assert!(desktop.sandbox.calls("uwsm-app").is_empty());
}

#[test]
fn a_new_window_under_another_class_is_taken_for_an_installed_app() {
    let desktop = Desktop::new(&[]);
    desktop.wait_seconds(6);
    desktop.desktop_entry("monitor", "Name=Monitor\nExec=monitor\nTerminal=true");
    desktop.starts("uwsm-app", 0.0, &[window("0x1", "terminal", "monitor", 1, 0)]);
    let result = desktop.json(&["window", "open", "Monitor", "--workspace", "2"]);
    assert_eq!(result["window"]["address"], "0x1");
}

#[test]
fn installed_web_apps_are_told_apart_by_their_address() {
    let desktop = Desktop::new(&[
        window("0x1", "chrome-docs.example.com__sheets_new-Default", "Sheet", 1, 0),
        window("0x2", "brave-docs.example.com__-Default", "Docs", 1, 1),
        window("0x3", "chrome", "Browser", 1, 2),
    ]);
    desktop
        .desktop_entry("Docs", "Name=Docs\nExec=omarchy-launch-webapp \"https://docs.example.com?x=1\"");
    desktop.desktop_entry(
        "Sheets",
        "Name=Sheets\nExec=chrome --app=https://docs.example.com:443/sheets/new#a",
    );
    desktop.desktop_entry("chrome", "Name=Chrome\nExec=/usr/bin/chrome %U");
    desktop.desktop_entry("a-private", "Name=Private\nExec=chrome --private\nStartupWMClass=chrome");
    let apps: Vec<_> = desktop.json(&["window", "list"]).as_array().unwrap().to_owned();
    let names: Vec<_> = apps.iter().map(|app| app["app"].as_str().unwrap()).collect();
    assert_eq!(names, ["Sheets", "Docs", "Chrome"]);
}

#[test]
fn a_personal_entry_replaces_or_hides_the_shared_one() {
    let desktop = Desktop::new(&[]);
    desktop.desktop_entry("one", "Name=One\nExec=one");
    desktop.desktop_entry("two", "Name=Two\nExec=two");
    let personal = "home/.local/share/applications";
    desktop.sandbox.write(
        &format!("{personal}/one.desktop"),
        "[Desktop Entry]\nType=Application\nName=Uno\nExec=uno\n",
    );
    desktop.sandbox.write(&format!("{personal}/two.desktop"), "[Desktop Entry]\nHidden=true\n");
    assert_eq!(desktop.run(&["window", "focus", "One"]).code, 1, "still found by its id");
    assert_eq!(desktop.run(&["window", "focus", "Uno"]).code, 1);
    assert_eq!(desktop.run(&["window", "focus", "Two"]).code, 2);
}

#[test]
fn wrong_input_is_wrong_usage() {
    let desktop = Desktop::new(&[window("0x1", "editor", "a", 1, 0)]);
    for bad in ["0", "-1", "", "work", "special:a\"b", "name:"] {
        let words = ["lm", "window", "open", "Editor", "--workspace", bad];
        let app = lm_core::cli::app(&lm_scene::commands());
        assert!(app.try_get_matches_from(words).is_err(), "{bad:?}");
    }
    for good in ["12", "name:work", "special", "special:notes"] {
        assert_eq!(desktop.run(&["window", "open", "Editor", "--workspace", good]).code, 0, "{good}");
    }
    assert!(desktop.dispatched().contains(&moved("0x1", "special:special")));
}

#[test]
fn a_broken_apps_file_is_explained() {
    let desktop = Desktop::new(&[]);
    let error = |text: &str, args: &[&str]| {
        desktop.sandbox.write("home/.config/apps.json", text);
        let run = desktop.run(args);
        assert_eq!(run.code, 2, "{}", run.stderr);
        run.stderr
    };
    let list = ["window", "list"];
    assert!(error("{", &list).contains("~/.config/apps.json"));
    assert!(error(r#"[{ "name": "A", "class": "(" }]"#, &list).contains("A"));
    let open = ["window", "open", "A"];
    assert!(error(r#"[{ "name": "A", "class": "a" }]"#, &open).contains("launch"));
    assert!(error(r#"[{ "name": "A", "launch": "a" }]"#, &open).contains("class"));
    std::fs::remove_file(desktop.sandbox.home().join(".config/apps.json")).unwrap();
    assert!(desktop.run(&list).stderr.contains("windows.appsFile"));
}

#[test]
fn works_without_a_config_repo() {
    let desktop = Desktop::new(&[window("0x1", "clock", "a", 1, 0)]);
    std::fs::remove_file(desktop.sandbox.ctx().paths.machine()).unwrap();
    assert_eq!(desktop.run(&["window", "list"]).stdout, "clock  1  a\n");
}

#[test]
fn hyprland_problems_are_reported() {
    let desktop = Desktop::new(&[window("0x1", "editor", "a", 2, 0)]);
    let dir = desktop.sandbox.dir().display().to_string();
    desktop.sandbox.fake(
        "hyprctl",
        &format!("if [[ $2 == clients ]]; then cat '{dir}/clients.json'; else echo 'error: no such window'; exit 7; fi"),
    );
    let run = desktop.run(&["window", "focus", "Editor"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("no such window"), "{}", run.stderr);
    desktop.sandbox.fake("hyprctl", "echo 'HYPRLAND_INSTANCE_SIGNATURE not set!'; exit 1");
    let run = desktop.run(&["window", "list"]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("inside your desktop session"), "{}", run.stderr);
}
