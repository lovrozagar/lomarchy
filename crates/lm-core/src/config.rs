//! `lomarchy.jsonc`. The doc comments become the editor help in the schema.

use std::{collections::BTreeMap, path::Path};

use anyhow::Result;
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{config_file::part, failure::Failure, size::Size};

/// Declares a settings struct whose missing properties take these defaults.
macro_rules! settings {
    ($(#[$meta:meta])* $name:ident { $($(#[$field_meta:meta])* $field:ident: $type:ty = $default:expr,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = "camelCase", deny_unknown_fields, default)]
        pub struct $name { $($(#[$field_meta])* pub $field: $type,)* }
        impl Default for $name {
            fn default() -> Self { Self { $($field: $default,)* } }
        }
    };
}

/// A fixed set of allowed words.
macro_rules! words {
    ($(#[$meta:meta])* $name:ident($case:literal) { $($(#[$variant_meta:meta])* $variant:ident,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema)]
        #[serde(rename_all = $case)]
        pub enum $name { $($(#[$variant_meta])* $variant,)* }
        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];
            /// The word as written in the config.
            pub fn word(self) -> String {
                match serde_json::to_value(self) {
                    Ok(serde_json::Value::String(word)) => word,
                    _ => unreachable!("a unit variant is a string"),
                }
            }
        }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.pad(&self.word()) }
        }
        impl std::str::FromStr for $name {
            type Err = String;
            fn from_str(text: &str) -> Result<Self, String> {
                Self::ALL.iter().copied().find(|item| item.word() == text).ok_or_else(|| {
                    let all: Vec<_> = Self::ALL.iter().map(|item| item.word()).collect();
                    format!("`{text}` is not one of: {}", all.join(", "))
                })
            }
        }
    };
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(ToString::to_string).collect()
}

/// Everything `lm` keeps in sync and manages. Every property except `version`
/// is optional.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    /// Schema used by editors for validation and autocomplete.
    #[serde(rename = "$schema", default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<String>,
    /// Config format version.
    pub version: Version,
    /// Machine to config repo.
    #[serde(default)]
    pub save: Save,
    /// Config repo to machine.
    #[serde(default)]
    pub apply: Apply,
    /// What `lm save` records into `state/`.
    #[serde(default)]
    pub capture: Capture,
    /// Files copied exactly, relative to `~`.
    #[serde(default)]
    pub files: Files,
    /// Root-owned files, installed with sudo.
    #[serde(default)]
    pub system: System,
    /// Additions for one hostname, stored under `hosts/<name>/`.
    #[serde(default)]
    pub hosts: BTreeMap<String, Host>,
    /// Packages to leave out or take away.
    #[serde(default)]
    pub packages: Packages,
    /// Git repos cloned into `~` on apply.
    #[serde(default)]
    pub clones: Vec<Clone_>,
    /// Apps from outside pacman, in order.
    #[serde(default)]
    pub installers: Vec<Installer>,
    /// Files stored encrypted.
    #[serde(default)]
    pub secrets: Secrets,
    /// Printed after apply: what it cannot do for you.
    #[serde(default)]
    pub reminders: Vec<String>,
    /// Where scripts that describe themselves with `# lm:` lines are found.
    #[serde(default)]
    pub commands: Commands,
    /// Disk cleaning.
    #[serde(default)]
    pub clean: Clean,
    /// Torrent search and downloads.
    #[serde(default)]
    pub torrent: Torrent,
    /// How `lm window` finds and waits for apps.
    #[serde(default)]
    pub windows: Windows,
    /// Scripts in the config repo, run with `start` or `stop`.
    #[serde(default)]
    pub scenes: BTreeMap<String, Scene>,
}

/// Config format version. Only 1 exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(with = "u8", extend("minimum" = 1, "maximum" = 1))]
pub struct Version(u8);

impl<'de> Deserialize<'de> for Version {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match u64::deserialize(deserializer)? {
            1 => Ok(Self(1)),
            other => Err(serde::de::Error::custom(format!(
                "version {other} is not supported by this lm; the only version is 1"
            ))),
        }
    }
}

settings! {
    /// Machine to config repo.
    Save {
        /// Commit after copying.
        commit: bool = true,
        /// Pull with rebase, then push.
        push: bool = true,
        /// Commit message when none is given. `{host}` and `{time}` are filled in.
        message: String = "save from {host} {time}".into(),
        /// Automatic save, as a systemd user timer `lm` manages.
        schedule: Schedule = Schedule::Off,
        /// Larger files are skipped and listed.
        max_file_size: Size = Size(5 << 20),
        /// Refuse to commit credentials.
        secret_scan: bool = true,
        /// Extra regular expressions, added to the built-in ones.
        secret_patterns: Vec<String> = vec![],
        /// Files the credential scan skips.
        secret_allow: Vec<String> = vec![],
    }
}

words! {
    Schedule("lowercase") { Off, Hourly, Daily, Weekly, }
}

settings! {
    /// Config repo to machine.
    Apply {
        /// Pull the config repo first.
        pull: bool = true,
        /// What to do when a file changed here since the last sync.
        local_changes: LocalChanges = LocalChanges::Ask,
        /// Back up each replaced file.
        backup: bool = true,
        /// Where backups go.
        backup_dir: String = "~/.local/state/lomarchy/backup".into(),
        /// Number of backups kept.
        backup_keep: u32 = 10,
        /// Reload Hyprland and report config errors.
        reload_hyprland: bool = true,
    }
}

words! {
    LocalChanges("lowercase") { Ask, Overwrite, Stop, }
}

settings! {
    /// Lists recorded by save and restored by apply. `false` does neither.
    Capture {
        packages: bool = true,
        aur: bool = true,
        services: bool = true,
        units: bool = true,
        groups: bool = true,
        flatpaks: bool = true,
        vscode_extensions: bool = true,
        theme: bool = true,
        background: bool = true,
    }
}

settings! {
    /// Files copied exactly, relative to `~`.
    Files {
        /// Files and directories. A directory is copied whole.
        track: Vec<String> = vec![],
        /// rsync-style patterns never copied. A leading `/` anchors a pattern to each tracked directory.
        ignore: Vec<String> = vec![],
    }
}

settings! {
    /// Root-owned files, installed with sudo.
    System {
        /// Absolute paths.
        track: Vec<String> = vec![],
        /// Each name is `/usr/local/bin/<name>` plus `/etc/pacman.d/hooks/<name>.hook`, run on apply.
        patches: Vec<String> = vec![],
    }
}

settings! {
    /// Additions for one hostname.
    Host {
        /// Files relative to `~`.
        files: Vec<String> = vec![],
        /// Absolute paths of root-owned files.
        system: Vec<String> = vec![],
        /// Packages installed on this host only, such as graphics drivers.
        packages: Vec<String> = vec![],
    }
}

settings! {
    /// Packages to leave out or take away.
    Packages {
        /// AUR installer.
        aur_helper: AurHelper = AurHelper::Yay,
        /// Never recorded in `state/`.
        ignore: Vec<String> = vec![],
        /// Omarchy defaults to uninstall.
        remove: Vec<RemovePackage> = vec![],
        /// `.desktop` files to delete, with their icons.
        remove_launchers: Vec<String> = vec![],
    }
}

words! {
    AurHelper("lowercase") { Yay, Paru, }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RemovePackage {
    /// Package to uninstall.
    pub name: String,
    /// Runs instead of `pacman -Rns`.
    #[serde(default)]
    pub command: Option<String>,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(rename = "Clone")]
pub struct Clone_ {
    /// Destination under `~`.
    pub path: String,
    /// Git URL.
    pub url: String,
    /// Shell command run once inside a new clone.
    #[serde(default)]
    pub setup: Option<String>,
    /// Save warns about uncommitted or unpushed work.
    #[serde(default = "yes")]
    pub warn_unpushed: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Installer {
    /// Unique name.
    pub name: String,
    /// Shell command; success means already installed.
    pub check: String,
    /// Install script, relative to the config repo.
    pub run: String,
}

settings! {
    /// Files stored encrypted and restored with mode 0600.
    Secrets {
        /// Files relative to `~`.
        track: Vec<String> = vec![],
    }
}

settings! {
    /// Your own commands.
    Commands {
        /// Folders searched for scripts with `# lm:` lines.
        paths: Vec<String> = strings(&["~/.local/bin"]),
    }
}

settings! {
    /// Disk cleaning.
    Clean {
        /// Untouched for this many days counts as stale.
        stale_days: u32 = 14,
        /// Folders holding your projects, searched one and two levels deep.
        project_dirs: Vec<String> = vec![],
        /// Globs whose stale children are offered. `{project}` is each project.
        scratch_dirs: Vec<String> = vec![],
        /// Patterns never removed from scratch dirs.
        scratch_keep: Vec<String> = vec![],
        /// Package versions kept in the pacman cache.
        pacman_keep: u32 = 2,
        /// Journal size limit.
        journal_max: Size = Size(500 << 20),
        /// Ask about larger items that no task covers.
        report_over: Size = Size(1 << 30),
        /// Ask about Downloads items older than this many days.
        report_downloads_days: u32 = 90,
        /// Paths never offered or deleted by any task.
        keep: Vec<String> = vec![],
        /// Your own cleaning tasks.
        rules: Vec<CleanRule> = vec![],
        /// When each built-in task runs.
        #[serde(deserialize_with = "tasks")]
        tasks: BTreeMap<CleanTask, TaskSetting> = BTreeMap::new(),
    }
}

impl Clean {
    /// The setting of a task, with the built-in default filled in.
    pub fn task(&self, id: CleanTask) -> TaskSetting {
        self.tasks.get(&id).copied().unwrap_or(TaskSetting {
            run: id.default_run(),
            stale_days: None,
            decide: Decide::Auto,
        })
    }
}

words! {
    CleanTask("kebab-case") {
        Scratch, Npm, Pnpm, Bun, Uv, Pip, GoCache, GoModules, CargoSources, CargoCrates,
        NodeCompileCache, Thumbnails, NextOutput, BrowserOffline, BrowserHttp, Yay,
        AgentSessions, MiseVersions, MiseStaleDownloads, MiseAllDownloads, Trash, Pacman,
        Snapshots, Journal, Docker, Flatpak,
    }
}

/// Reads the names as text first, so an error can name the task it is in.
fn tasks<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<CleanTask, TaskSetting>, D::Error> {
    let named = BTreeMap::<String, TaskSetting>::deserialize(deserializer)?;
    named
        .into_iter()
        .map(|(name, setting)| {
            let all: Vec<_> = CleanTask::ALL.iter().map(|task| task.word()).collect();
            let unknown = || format!("unknown field `{name}`, expected one of {}", all.join(", "));
            let task = name.parse().map_err(|_| serde::de::Error::custom(unknown()))?;
            Ok((task, setting))
        })
        .collect()
}

impl CleanTask {
    pub fn default_run(self) -> TaskRun {
        match self {
            Self::GoModules | Self::CargoCrates | Self::AgentSessions | Self::MiseAllDownloads => {
                TaskRun::Deep
            }
            _ => TaskRun::On,
        }
    }
}

words! {
    /// `on`: every run. `deep`: only with `--deep`. `off`: never.
    TaskRun("lowercase") { On, Deep, Off, }
}

words! {
    /// `auto`: decided per item. `go`: stale items go without a question. `ask`: always ask.
    Decide("lowercase") { Auto, Go, Ask, }
}

words! {
    /// What deleting costs. `itself`: a cache that refills. `rebuild`: a rebuild or large download. `never`: gone for good.
    ComesBack("lowercase") { Itself, Rebuild, Never, }
}

/// `"on"`, `"deep"` or `"off"`, or an object with more settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[schemars(with = "TaskSettingSchema")]
pub struct TaskSetting {
    pub run: TaskRun,
    pub stale_days: Option<u32>,
    pub decide: Decide,
}

#[derive(JsonSchema)]
#[serde(untagged)]
#[allow(dead_code)]
enum TaskSettingSchema {
    Run(TaskRun),
    More(TaskSettingObject),
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskSettingObject {
    #[serde(default = "on")]
    run: TaskRun,
    /// Age limit for this task; `clean.staleDays` when left out.
    #[serde(default)]
    stale_days: Option<u32>,
    #[serde(default = "auto")]
    decide: Decide,
}

fn on() -> TaskRun {
    TaskRun::On
}

fn auto() -> Decide {
    Decide::Auto
}

impl<'de> Deserialize<'de> for TaskSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = TaskSetting;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("\"on\", \"deep\", \"off\" or an object")
            }

            fn visit_str<E: serde::de::Error>(self, word: &str) -> Result<TaskSetting, E> {
                let run = word.parse().map_err(E::custom)?;
                Ok(TaskSetting { run, stale_days: None, decide: Decide::Auto })
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, map: A) -> Result<TaskSetting, A::Error> {
                let object =
                    TaskSettingObject::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(TaskSetting { run: object.run, stale_days: object.stale_days, decide: object.decide })
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// A cleaning task of your own.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CleanRule {
    /// Shown like a built-in task name.
    pub name: String,
    /// Globs it covers.
    pub paths: Vec<String>,
    /// Own age limit; `clean.staleDays` when null.
    #[serde(default)]
    pub stale_days: Option<u32>,
    #[serde(default = "on")]
    pub run: TaskRun,
    /// Shell command run instead of deleting the paths.
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default = "auto")]
    pub decide: Decide,
    #[serde(default = "never")]
    pub comes_back: ComesBack,
}

fn never() -> ComesBack {
    ComesBack::Never
}

settings! {
    /// Torrent search and downloads.
    Torrent {
        /// Where downloads go.
        download_dir: String = "~/Downloads".into(),
        /// Sources searched.
        sources: Vec<TorrentSource> = TorrentSource::ALL.to_vec(),
        /// Tab opened first.
        category: TorrentCategory = TorrentCategory::All,
        /// Result order.
        sort: TorrentSort = TorrentSort::Seeders,
        /// Hide results with no seeders.
        hide_dead: bool = false,
        /// Ask trackers for current counts.
        live_counts: bool = true,
        /// Player used by `lm torrent play`.
        player: String = "mpv".into(),
    }
}

words! { TorrentSource("lowercase") { Tpb, Nyaa, Bitsearch, Limetorrents, Torrentdownload, } }
words! { TorrentCategory("lowercase") { All, Audio, Video, Apps, Games, Other, } }
words! { TorrentSort("lowercase") { Seeders, Leechers, Size, Date, } }

settings! {
    /// How `lm window` finds and waits for apps.
    Windows {
        /// JSON list of apps with `name`, `launch`, `class`, and optional `title`, `tag`, `excludeTag`.
        apps_file: Option<String> = None,
        /// Seconds `lm window open` waits for the window.
        wait_seconds: u32 = 15,
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scene {
    /// Shown by `lm scene list`.
    #[serde(default)]
    pub description: String,
    /// Executable in the config repo, called with `start` or `stop`.
    pub script: String,
}

/// A problem in the values themselves, at a dotted key such as `files.track.2`.
pub struct Problem {
    pub key: String,
    pub message: String,
}

impl Config {
    /// The JSON Schema published as `schema/v1.json`.
    pub fn json_schema() -> serde_json::Value {
        schemars::schema_for!(Config).to_value()
    }

    /// Reads and checks the text of a `lomarchy.jsonc`.
    pub fn parse(text: &str, name: &str) -> Result<Self> {
        crate::config_file::parse(text, name)
    }

    /// Checks that types alone cannot express.
    pub fn problems(&self) -> Vec<Problem> {
        let mut found = Vec::new();
        let mut check = |key: String, error: Option<String>| {
            if let Some(message) = error {
                found.push(Problem { key, message });
            }
        };
        let lists = [
            ("files.track", &self.files.track, true),
            ("secrets.track", &self.secrets.track, true),
            ("system.track", &self.system.track, false),
        ];
        for (key, paths, relative) in lists {
            for (index, path) in paths.iter().enumerate() {
                check(format!("{key}.{index}"), path_problem(path, relative));
            }
        }
        for (name, host) in &self.hosts {
            check(format!("hosts.{}", part(name)), name_problem(name));
            for (index, path) in host.files.iter().enumerate() {
                check(format!("hosts.{}.files.{index}", part(name)), path_problem(path, true));
            }
            for (index, path) in host.system.iter().enumerate() {
                check(format!("hosts.{}.system.{index}", part(name)), path_problem(path, false));
            }
        }
        for (index, name) in self.system.patches.iter().enumerate() {
            check(format!("system.patches.{index}"), name_problem(name));
        }
        for (index, clone) in self.clones.iter().enumerate() {
            check(format!("clones.{index}.path"), path_problem(&clone.path, true));
        }
        for (index, installer) in self.installers.iter().enumerate() {
            check(format!("installers.{index}.run"), path_problem(&installer.run, true));
            let twice = self.installers[..index].iter().any(|other| other.name == installer.name);
            check(
                format!("installers.{index}.name"),
                twice.then(|| format!("installer `{}` is listed twice", installer.name)),
            );
        }
        for (name, scene) in &self.scenes {
            check(format!("scenes.{}.script", part(name)), path_problem(&scene.script, true));
        }
        for (index, pattern) in self.save.secret_patterns.iter().enumerate() {
            check(
                format!("save.secretPatterns.{index}"),
                regex::Regex::new(pattern)
                    .err()
                    .map(|_| format!("`{pattern}` is not a valid regular expression")),
            );
        }
        for (index, rule) in self.clean.rules.iter().enumerate() {
            let taken = self.clean.rules[..index].iter().any(|other| other.name == rule.name)
                || rule.name.parse::<CleanTask>().is_ok();
            check(
                format!("clean.rules.{index}.name"),
                taken.then(|| format!("a clean task named `{}` already exists", rule.name)),
            );
        }
        found
    }
}

/// Tracked paths end up joined to `~`, `/` or the repo, so they may not escape.
fn path_problem(path: &str, relative: bool) -> Option<String> {
    use std::path::Component;
    let parts = Path::new(path);
    if path.is_empty() {
        return Some("the path is empty".into());
    }
    if parts.components().any(|part| matches!(part, Component::ParentDir | Component::CurDir)) {
        return Some(format!("`{path}` may not contain `..` or start with `.` as a folder"));
    }
    match (relative, parts.is_absolute()) {
        (true, true) => Some(format!("`{path}` must be relative, without a leading `/`")),
        (false, false) => Some(format!("`{path}` must be absolute, starting with `/`")),
        _ if path.starts_with('~') => Some(format!("write `{path}` without `~/`")),
        _ => None,
    }
}

fn name_problem(name: &str) -> Option<String> {
    let bad = name.is_empty() || name.starts_with('.') || name.contains('/');
    bad.then(|| format!("`{name}` is not a valid name"))
}

/// The error every load ends in: exit code 2, one line per problem.
pub(crate) fn invalid(name: &str, problems: &[(usize, String)]) -> anyhow::Error {
    let lines: Vec<_> =
        problems.iter().map(|(line, message)| format!("{name}:{line}: {message}")).collect();
    Failure::usage(lines.join("\n"))
}
