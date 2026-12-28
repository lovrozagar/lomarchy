//! Every task, against a made-up home folder and fake tools.

use std::{fs, os::unix::fs::symlink};

use crate::{
    settings::Options,
    testing::{age, found, line, look, machine, old, only},
};

const GOES: &str = "Goes | Untouched for 30 days, refills by itself";
const REBUILDS: &str = "Goes | Untouched for 30 days, can be made again";

#[test]
fn scratch_folders_give_up_what_is_old_and_not_kept() {
    let sandbox = machine(
        r#""projectDirs": ["~/code"], "scratchKeep": ["plans", "*.md", "run/notes.txt"],
           "scratchDirs": ["~/.cache/*-tmp", "{project}/.tmp", "{project}/.tmp/work"]"#,
    );
    let files = [
        ".cache/a-tmp/.hidden",
        ".cache/a-tmp/old/x",
        ".cache/other/x",
        "code/one/.tmp/junk/x",
        "code/one/.tmp/work/plans/x",
        "code/one/.tmp/work/run/notes.txt",
        "code/one/.tmp/work/run2/x",
        "code/one/.tmp/work/read.md",
        "code/group/two/.tmp/deeper",
        "code/one/src/x",
    ];
    old(&sandbox, &files);
    sandbox.write("home/.cache/a-tmp/new/x", "x");
    assert_eq!(
        found(&sandbox, "scratch"),
        [
            format!("~/.cache/a-tmp/.hidden | {REBUILDS}"),
            "~/.cache/a-tmp/new | Stays | Used in the last day".into(),
            format!("~/.cache/a-tmp/old | {REBUILDS}"),
            format!("~/code/group/two/.tmp/deeper | {REBUILDS}"),
            format!("~/code/one/.tmp/junk | {REBUILDS}"),
            "~/code/one/.tmp/work/plans | Stays | Named in clean.scratchKeep".into(),
            "~/code/one/.tmp/work/read.md | Stays | Named in clean.scratchKeep".into(),
            "~/code/one/.tmp/work/run | Stays | Holds something named in clean.scratchKeep".into(),
            format!("~/code/one/.tmp/work/run2 | {REBUILDS}"),
        ]
    );
}

#[test]
fn caches_of_package_managers() {
    let sandbox = machine("");
    sandbox.fake("pnpm", r#"[[ $1$2 == storepath ]] && echo "$HOME/packages"; exit 0"#);
    sandbox.fake("go", r#"[[ $1 == env ]] && echo "$HOME/$2"; exit 0"#);
    let files = [
        ".npm/_cacache/x",
        "packages/x",
        ".bun/install/cache/a@1/x",
        ".cache/uv/x",
        ".cache/pip/http/x",
        "GOCACHE/x",
        "GOMODCACHE/x",
        ".cargo/registry/src/index/a-1/x",
        ".cargo/registry/cache/index/a-1.crate",
        ".cache/tool/node-compile-cache/v1/x",
        ".cache/thumbnails/large/x.png",
    ];
    old(&sandbox, &files);
    let deep = "Your call | Part of a deep clean, which costs more to undo";
    let pnpm = "Goes | No project uses these packages, they download again when needed";
    let uv = "Goes | uv no longer uses these entries, they come back when needed";
    for (task, path, expected) in [
        ("npm", "~/.npm/_cacache", GOES),
        ("pnpm", "~/packages", pnpm),
        ("bun", "~/.bun/install/cache/a@1", GOES),
        ("uv", "~/.cache/uv", uv),
        ("pip", "~/.cache/pip/http/x", GOES),
        ("go-cache", "~/GOCACHE", GOES),
        ("go-modules", "~/GOMODCACHE", deep),
        ("cargo-sources", "~/.cargo/registry/src/index/a-1", GOES),
        ("cargo-crates", "~/.cargo/registry/cache/index/a-1.crate", deep),
        ("node-compile-cache", "~/.cache/tool/node-compile-cache/v1", GOES),
        ("thumbnails", "~/.cache/thumbnails/large/x.png", GOES),
    ] {
        assert_eq!(found(&sandbox, task), [format!("{path} | {expected}")], "{task}");
    }
    let scan = look(&sandbox, only(&["uv"]));
    assert!(!scan.items[0].bytes.exact, "uv decides what goes, so its size is only a limit");
}

#[test]
fn a_running_browser_keeps_its_caches() {
    let sandbox = machine("");
    let site = ".config/browser/Default/Service Worker/CacheStorage/site/x";
    let http = ".cache/browser/Default/Cache/x";
    old(&sandbox, &[".config/browser/Local State", site, http, ".cache/chromium/x"]);
    let lock = sandbox.home().join(".config/browser/SingletonLock");
    let check = |expected: &str| {
        let site = "~/.config/browser/Default/Service Worker/CacheStorage/site";
        assert_eq!(found(&sandbox, "browser-offline"), [format!("{site} | {expected}")]);
        assert_eq!(
            found(&sandbox, "browser-http"),
            [format!("~/.cache/browser | {expected}"), format!("~/.cache/chromium | {GOES}")]
        );
    };
    check(GOES);
    symlink("testhost-1", &lock).unwrap();
    check("Stays | The browser with the profile ~/.config/browser is running");
    fs::remove_file(&lock).unwrap();
    symlink("testhost-4000000", &lock).unwrap();
    check(GOES);
    fs::remove_file(&lock).unwrap();
    symlink("nonsense", &lock).unwrap();
    check("Your call | Not certain: the browser lock in ~/.config/browser cannot be read");
}

#[test]
fn build_output_of_old_projects() {
    let sandbox = machine(r#""projectDirs": ["~/code"]"#);
    old(&sandbox, &["code/a/.next/x", "code/a/node_modules/b/.next/x", "code/b/web/.next/x"]);
    sandbox.write("home/code/b/web/.next/x", "new");
    assert_eq!(
        found(&sandbox, "next-output"),
        [
            format!("~/code/a/.next | {REBUILDS}"),
            "~/code/b/web/.next | Stays | Used in the last day".into()
        ]
    );
}

#[test]
fn aur_folders_and_agent_sessions() {
    let sandbox = machine("");
    old(&sandbox, &[".cache/yay/pkg/x", ".codex/sessions/2020/a.jsonl", ".grok/sessions/b"]);
    assert_eq!(found(&sandbox, "yay"), [format!("~/.cache/yay/pkg | {REBUILDS}")]);
    let sessions = found(&sandbox, "agent-sessions");
    assert_eq!(sessions.len(), 2);
    assert!(sessions.iter().all(|line| line.contains("| Your call |")), "{sessions:?}");
    let scan = look(&sandbox, Options::default());
    assert!(scan.items.iter().all(|item| item.found.task != "agent-sessions"), "only with --deep");
}

#[test]
fn tool_versions_that_nothing_names() {
    let sandbox = machine(r#""projectDirs": ["~/code"]"#);
    old(&sandbox, &["m/18.1.0/x", "m/20.2.0/x", "m/22.3.0/x", ".cache/mise/node/a"]);
    let entry = |version: &str| {
        let path = sandbox.home().join("m").join(version);
        format!(r#"{{"version":"{version}","install_path":"{}"}}"#, path.display())
    };
    let all = ["18.1.0", "20.2.0", "22.3.0"].map(entry);
    let list = |versions: &[String]| format!(r#"echo '{{"node":[{}]}}'"#, versions.join(","));
    let script = format!("[[ $2 == --prunable ]] && {} || {}", list(&all[..2]), list(&all));
    sandbox.fake("mise", &script);
    assert_eq!(
        found(&sandbox, "mise-versions"),
        [
            format!("node@18.1.0 | {REBUILDS}"),
            format!("node@20.2.0 | {REBUILDS}"),
            "node@22.3.0 | Stays | mise says a config or a program still uses it".into(),
        ]
    );
    // mise never saw this project, but it still needs the version.
    sandbox.write("home/code/a/.nvmrc", "v20\n");
    assert_eq!(
        found(&sandbox, "mise-versions")[1],
        "node@20.2.0 | Stays | ~/code/a/.nvmrc names this version"
    );
    sandbox.write("home/code/a/.tool-versions", "node 18.1.0 # old\n");
    assert_eq!(
        found(&sandbox, "mise-versions")[0],
        "node@18.1.0 | Stays | ~/code/a/.tool-versions names this version"
    );
    sandbox.write("home/code/a/mise.toml", "not toml [");
    assert_eq!(
        found(&sandbox, "mise-versions")[0],
        "node@18.1.0 | Your call | Not certain: ~/code/a/mise.toml cannot be read"
    );
    sandbox.write("home/code/a/.tool-versions", "");
    sandbox.write("home/code/a/mise.toml", "[tools]\nnode = [\"18\", \"22\"]\n");
    assert_eq!(
        found(&sandbox, "mise-versions")[0],
        "node@18.1.0 | Stays | ~/code/a/mise.toml names this version"
    );
    assert_eq!(found(&sandbox, "mise-stale-downloads"), [format!("~/.cache/mise/node/a | {GOES}")]);
    assert!(found(&sandbox, "mise-all-downloads")[0].starts_with("~/.cache/mise | Your call |"));
}

#[test]
fn the_trash_goes_by_its_deletion_date() {
    let sandbox = machine("");
    let trash = "home/.local/share/Trash";
    let now = chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string();
    for (name, date) in [("old", "2020-01-02T03:04:05"), ("new", now.as_str()), ("odd", "?")] {
        sandbox.write(&format!("{trash}/files/{name}"), "x");
        sandbox.write(&format!("{trash}/info/{name}.trashinfo"), &format!("DeletionDate={date}\n"));
    }
    assert_eq!(
        found(&sandbox, "trash"),
        [
            "Trash: new | Stays | Used in the last day",
            "Trash: odd | Your call | Not certain: it has no deletion date",
            "Trash: old | Your call | These do not come back by themselves",
        ]
    );
}

#[test]
fn package_files_over_the_limit() {
    let sandbox = machine(r#""pacmanKeep": 3"#);
    let file = sandbox.write("root/cache/a-1.pkg", "12345");
    sandbox.fake("paccache", &format!("[[ $2 == -dvk3 ]] && echo {}; exit 0", file.display()));
    let scan = look(&sandbox, only(&["pacman"]));
    assert_eq!(
        line(&scan.items[0]),
        "1 package file in the pacman cache | Goes | \
         Over your limit (pacmanKeep, 3 versions) or no longer installed"
    );
    assert_eq!(scan.items[0].bytes.frees, 5);
    sandbox.write("root/var/lib/pacman/db.lck", "");
    assert!(found(&sandbox, "pacman")[0].ends_with("| Stays | In use by pacman"));
    sandbox.fake("paccache", "echo '==> no candidate packages found for pruning'; exit 1");
    assert!(found(&sandbox, "pacman")[0].contains("| Stays |"));
    sandbox.fake("paccache", "echo broken >&2; exit 1");
    let scan = look(&sandbox, only(&["pacman"]));
    assert_eq!(scan.items.len(), 0);
    assert_eq!(scan.notes, ["pacman was not checked: paccache failed: broken"]);
}

#[test]
fn snapshots_over_the_limit_of_snapper() {
    let sandbox = machine("");
    let limits = "NUMBER_LIMIT=\"1\"\nNUMBER_LIMIT_IMPORTANT=\"1\"\n";
    sandbox.write("root/etc/snapper/configs/root", limits);
    let one = r#"{"number":1,"cleanup":"number","userdata":null}"#;
    let list = |all: &str| sandbox.fake("snapper", &format!(r#"echo '{{"root":[{all}]}}'"#));
    list(one);
    let lines = found(&sandbox, "snapshots");
    assert!(lines[0].starts_with("snapshots of root | Stays | "), "{lines:?}");
    list(&format!("{one},{}", one.replace(":1,", ":2,")));
    assert!(found(&sandbox, "snapshots")[0].contains("| Your call | These do not come back"));
    sandbox.fake("snapper", "exit 1");
    assert!(found(&sandbox, "snapshots")[0].contains("| Your call | Not certain: snapper does not"));
    let asked = sandbox.calls("sudo");
    assert!(!asked.is_empty() && asked.iter().all(|call| call.starts_with("-n ")), "never a password");
}

#[test]
fn logs_over_the_limit() {
    let sandbox = machine(r#""journalMax": "100MB""#);
    assert!(found(&sandbox, "journal")[0].contains("| Stays |"));
    sandbox.fake("journalctl", "echo 'Archived and active journals take up 300M in the file system.'");
    let scan = look(&sandbox, only(&["journal"]));
    assert!(line(&scan.items[0]).starts_with("system logs | Goes | 300"), "{}", line(&scan.items[0]));
    assert_eq!(scan.items[0].bytes.frees, 200 << 20);
}

#[test]
fn what_needs_root_is_not_even_looked_at_without_sudo() {
    let sandbox = machine("");
    let scan = look(&sandbox, Options { no_sudo: true, ..Options::default() });
    assert!(scan.items.iter().all(|item| !item.found.needs_root()));
    for program in ["sudo", "paccache", "snapper", "journalctl"] {
        assert!(sandbox.calls(program).is_empty(), "{program}");
    }
}

const DOCKER: &str = r#"{
  "Containers": [
    {"ID":"c1","Names":"web","State":"running","Size":"1kB"},
    {"ID":"c2","Names":"done","State":"exited","Size":"2kB","CreatedAt":"DATE"},
    {"ID":"c3","Names":"odd","State":"","Size":"0B","CreatedAt":"DATE"}],
  "Images": [
    {"ID":"sha256:aaaaaaaaaaaaaaaa","Repository":"<none>","Tag":"<none>","Containers":"0","UniqueSize":"5MB","CreatedAt":"DATE"},
    {"ID":"sha256:bbbbbbbbbbbbbbbb","Repository":"<none>","Tag":"<none>","Containers":"2","UniqueSize":"5MB","CreatedAt":"DATE"},
    {"ID":"sha256:cccccccccccccccc","Repository":"app","Tag":"1","Containers":"0","UniqueSize":"5MB"}],
  "Volumes": [{"Name":"data","Size":"9GB"}],
  "BuildCache": [
    {"InUse":"false","Shared":"false","Size":"3MB","LastUsedAt":"DATE"},
    {"InUse":"true","Shared":"false","Size":"7MB","LastUsedAt":"DATE"}]
}"#;

#[test]
fn docker_keeps_what_runs_and_never_looks_at_volumes() {
    let sandbox = machine("");
    let usage = sandbox.write("usage", &DOCKER.replace("DATE", "2020-01-02 03:04:05 +0200 CEST"));
    sandbox.fake("docker", &format!("[[ $1 == system ]] && cat {}; exit 0", usage.display()));
    let lines = found(&sandbox, "docker");
    let starts = [
        "container done | Your call | These do not",
        "container odd | Your call | Not certain: Docker does not say",
        "container web | Stays | The container web is running",
        "image aaaaaaaaaaaa | Goes | Untouched",
        "image bbbbbbbbbbbb | Stays | Used by 2 containers",
        "old build cache | Goes | Untouched",
    ];
    assert_eq!(lines.len(), starts.len(), "{lines:#?}");
    for (line, start) in lines.iter().zip(starts) {
        assert!(line.starts_with(start), "{line}");
    }
    let scan = look(&sandbox, only(&["docker"]));
    let cache = scan.items.iter().find(|item| item.name == "old build cache").unwrap();
    assert_eq!(cache.bytes.frees, 3_000_000, "what is in use does not count");
    sandbox.fake("docker", "echo 'no daemon' >&2; exit 1");
    assert_eq!(look(&sandbox, only(&["docker"])).notes.len(), 1);
}

#[test]
fn flatpak_runtimes_without_an_app() {
    let sandbox = machine("");
    let script = r#"case "$*" in
        "list --app --columns=ref --system") echo org.example.App/x86_64/stable ;;
        "list --runtime --columns=ref,size --user")
          for ref in Platform/x86_64/1 Platform/x86_64/2 Platform.Locale/x86_64/2 GL.mesa/x86_64/24 \
            GL.mesa/x86_64/25 GLOther/x86_64/25 Sdk/x86_64/2 Pinned/x86_64/1 Theme/x86_64/1
          do printf 'org.example.%s\t1.5 GB\n' $ref; done ;;
        "pin --user") echo runtime/org.example.Pinned/x86_64/1 ;;
        "info --system --show-metadata org.example.App/x86_64/stable")
          printf '[Application]\nruntime=org.example.Platform/x86_64/2\nsdk=org.example.Sdk/x86_64/2\n' ;;
        "info --user --show-metadata org.example.Platform/x86_64/2")
          printf '[Runtime]\nruntime = org.example.Platform/x86_64/2\n'
          printf '[Extension org.example.Platform.Locale]\ndirectory = share\n'
          printf '[Extension org.example.GL@new]\nversions = 25;25-extra\nversion = 1.4\n' ;;
        "info --user --show-metadata org.example.Theme/x86_64/1")
          printf '[ExtensionOf]\nref=runtime/org.example.Platform/x86_64/2\n' ;;
        "info "*) echo '[Runtime]' ;;
        esac"#;
    sandbox.fake("flatpak", script);
    let gone = |name: &str| {
        format!("org.example.{name} | Goes | No installed app needs it, it downloads again when needed")
    };
    assert_eq!(
        found(&sandbox, "flatpak"),
        [gone("GL.mesa/x86_64/24"), gone("GLOther/x86_64/25"), gone("Platform/x86_64/1")]
    );
}

#[test]
fn flatpak_that_cannot_say_what_an_app_needs_offers_nothing() {
    let sandbox = machine("");
    let script = r#"case "$*" in
        "list --app --columns=ref --user") echo org.example.App/x86_64/stable ;;
        "list --runtime --columns=ref,size --user") printf 'org.example.Platform/x86_64/1\t1 GB\n' ;;
        "info "*) exit 1 ;;
        esac"#;
    sandbox.fake("flatpak", script);
    assert_eq!(found(&sandbox, "flatpak"), [""; 0]);
}

#[test]
fn large_and_old_things_that_no_task_covers() {
    let sandbox = machine(r#""projectDirs": ["~/code"], "reportOver": "100KB""#);
    let files = [
        ".cache/app/x",
        ".cache/uv/x",
        "code/a/.worktrees/w/x",
        "code/b/target/x",
        "code/c/node_modules/x",
        "Downloads/disk.iso",
    ];
    for file in files {
        sandbox.write(&format!("home/{file}"), &"x".repeat(200_000));
    }
    old(&sandbox, &["code/a/.worktrees/w/.git", ".cache/small/x", "code/b/Cargo.toml", "Downloads/a"]);
    sandbox.write("home/code/c/src.js", "edited today");
    age(&sandbox.home().join("Downloads/disk.iso"), 100);
    let scan = look(&sandbox, Options::default());
    let alone = scan.items.iter().filter(|item| item.found.policy.no_task.is_some());
    let large = "Your call | Larger than 100 KB, and no task covers it";
    let mut lines: Vec<_> = alone.map(line).collect();
    lines.sort();
    assert_eq!(
        lines,
        [
            format!("~/.cache/app | {large}"),
            "~/Downloads/a | Stays | Used 30 days ago".into(),
            "~/Downloads/disk.iso | Your call | \
             In Downloads for over 90 days; these do not come back"
                .into(),
            "~/code/a/.worktrees/w | Your call | \
             Not certain: git cannot read the checkout ~/code/a/.worktrees/w"
                .into(),
            format!("~/code/b/target | {large}"),
            "~/code/c/node_modules | Stays | Used in the last day".into(),
        ]
    );
}

#[test]
fn your_own_rules_work_like_tasks_but_not_on_protected_folders() {
    let sandbox = machine(
        r#""rules": [
            { "name": "builds", "paths": ["~/b/*", "~/.config", "~/.ssh/*"], "comesBack": "rebuild" },
            { "name": "tool", "paths": ["~/t/*"], "command": "tool clean",
              "comesBack": "itself", "staleDays": 40 },
            { "name": "exports", "paths": ["~/e/*"], "decide": "go" }
        ]"#,
    );
    old(&sandbox, &["b/one/x", ".config/x", ".ssh/key", "t/a", "t/b", "e/x"]);
    assert_eq!(
        found(&sandbox, "builds"),
        [
            "~/.config | Stays | It is a protected folder".into(),
            "~/.ssh/key | Stays | It belongs to a protected folder".into(),
            format!("~/b/one | {REBUILDS}"),
        ]
    );
    assert_eq!(found(&sandbox, "tool"), ["~/t/a | Stays | Used 30 days ago"], "one command, one item");
    assert_eq!(
        found(&sandbox, "exports"),
        ["~/e/x | Goes | You set this task to go without a question"]
    );
    assert!(look(&sandbox, only(&["exports"])).items[0].goes_to_trash(false));
}
