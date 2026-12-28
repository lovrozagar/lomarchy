//! A desktop made of files: `clients.json` is what Hyprland shows, and fake
//! apps change it when they start.

#![allow(dead_code, reason = "each test file uses its own part")]

use lm_core::testkit::{Run, Sandbox};
use serde_json::{Value, json};

pub struct Desktop {
    pub sandbox: Sandbox,
}

pub const APPS: &str = r#"[
  { "name": "Editor", "icon": "x.png", "class": "^editor$", "launch": "example-editor --flag" },
  { "name": "Browser", "class": "^browser$", "excludeTag": "work, dark", "launch": "example-browser" },
  { "name": "Work Browser", "class": "^browser$", "tag": "work", "launch": "example-browser --work" },
  { "name": "Notes", "title": "^Notes", "launch": "example-notes 'two words'" }
]"#;

/// A window in the shape `hyprctl -j clients` prints.
pub fn window(address: &str, class: &str, title: &str, workspace: i64, focus: i64) -> Value {
    json!({
        "address": address,
        "mapped": true,
        "hidden": false,
        "visible": true,
        "at": [0, 0],
        "size": [800, 600],
        "workspace": { "address": "1", "id": workspace, "type": "normal", "name": workspace.to_string() },
        "floating": false,
        "monitor": 0,
        "class": class,
        "title": title,
        "initialClass": class,
        "initialTitle": title,
        "pid": 100,
        "xwayland": false,
        "pinned": false,
        "grouped": [],
        "tags": [],
        "focusHistoryID": focus,
        "stableId": "1"
    })
}

pub fn with(mut window: Value, key: &str, value: Value) -> Value {
    window[key] = value;
    window
}

impl Desktop {
    /// An apps file, workspace 1 in front, and these windows.
    pub fn new(windows: &[Value]) -> Self {
        let desktop = Self { sandbox: Sandbox::new() };
        desktop.wait_seconds(1);
        desktop.sandbox.write("home/.config/apps.json", APPS);
        desktop.sandbox.write(
            "active.json",
            &json!({ "address": "1", "id": 1, "type": "normal", "name": "1", "monitor": "DP-1" })
                .to_string(),
        );
        desktop.windows(windows);
        let dir = desktop.sandbox.dir().display().to_string();
        desktop.sandbox.fake(
            "hyprctl",
            &format!(
                r#"case "$*" in
  "-j clients") cat "{dir}/clients.json" ;;
  "-j activeworkspace") cat "{dir}/active.json" ;;
  "dispatch "*) echo ok ;;
  *) exit 1 ;;
esac"#
            ),
        );
        for name in ["example-editor", "example-browser", "example-notes", "uwsm-app"] {
            desktop.sandbox.fake(name, "");
        }
        desktop
    }

    pub fn wait_seconds(&self, seconds: u32) {
        self.sandbox.config(&format!(
            r#"{{ "version": 1, "windows": {{ "appsFile": "~/.config/apps.json", "waitSeconds": {seconds} }} }}"#
        ));
    }

    pub fn windows(&self, windows: &[Value]) {
        self.sandbox.write("clients.json", &Value::from(windows).to_string());
    }

    /// The fake program changes what is open after `delay` seconds.
    pub fn starts(&self, program: &str, delay: f32, windows: &[Value]) {
        let next = self.sandbox.write(&format!("{program}.json"), &Value::from(windows).to_string());
        let shown = self.sandbox.dir().join("clients.json");
        let script = format!("sleep {delay}; mv '{}' '{}'", next.display(), shown.display());
        self.sandbox.fake(program, &script);
    }

    pub fn desktop_entry(&self, id: &str, text: &str) {
        let path = format!("root/usr/share/applications/{id}.desktop");
        self.sandbox.write(&path, &format!("[Desktop Entry]\nType=Application\n{text}\n"));
    }

    pub fn run(&self, args: &[&str]) -> Run {
        run(&self.sandbox, args)
    }

    pub fn json(&self, args: &[&str]) -> Value {
        let run = self.run(&[&["--json"], args].concat());
        assert_eq!(run.code, 0, "{}", run.stderr);
        serde_json::from_str(&run.stdout).unwrap()
    }

    pub fn dispatched(&self) -> Vec<String> {
        let calls = self.sandbox.calls("hyprctl").into_iter();
        calls.filter_map(|call| call.strip_prefix("dispatch ").map(str::to_owned)).collect()
    }
}

/// The program from `examples/`, which cargo builds with the tests. How deep the
/// tests are below that folder depends on the cargo version.
pub fn program() -> String {
    let test = std::env::current_exe().unwrap();
    let mut programs = test.ancestors().map(|folder| folder.join("examples/lm-scene"));
    programs.find(|program| program.is_file()).unwrap().display().to_string()
}

pub fn run(sandbox: &Sandbox, args: &[&str]) -> Run {
    sandbox.output(&program(), args)
}

pub fn moved(address: &str, workspace: &str) -> String {
    format!(
        r#"hl.dsp.window.move({{ workspace = "{workspace}", follow = false, window = "address:{address}" }})"#
    )
}
