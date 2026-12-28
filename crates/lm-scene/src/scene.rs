//! `lm scene`.

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use clap::{Arg, ArgAction, ArgMatches, Command};
use lm_core::{Config, Context, Ctx, Def, Exit, Failure, Result, Section, bail, config::Scene, fsx};
use serde_json::json;

use crate::{
    apps::Apps,
    names::{closest, quote},
    template, window,
};

pub fn def() -> Def {
    Def { section: Section::Tools, build, run }
}

fn build() -> Command {
    let command = |name: &'static str, about: &'static str, example: &'static str| {
        Command::new(name)
            .about(about)
            .arg(Arg::new("name").required(true).help("Scene name"))
            .after_help(format!("Example:\n  lm scene {example}"))
    };
    Command::new("scene")
        .about("Start and stop your own setups, such as work")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("Scenes and descriptions")
                .after_help("Example:\n  lm scene list"),
        )
        .subcommand(command("show", "Its description and script", "show work"))
        .subcommand(
            command("add", "Create a script and register it", "add work --from-desktop").arg(
                Arg::new("from-desktop")
                    .long("from-desktop")
                    .action(ArgAction::SetTrue)
                    .help("Fill in the windows open now"),
            ),
        )
        .subcommand(command("edit", "Open the script in your editor", "edit work"))
        .subcommand(command("start", "Run the script with start", "start work"))
        .subcommand(command("stop", "Run the script with stop", "stop work"))
        .subcommand(command("remove", "Unregister it and delete the script", "remove work"))
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let config = ctx.config()?;
    let Some((command, matches)) = matches.subcommand() else { return list(ctx, &config) };
    if command == "list" {
        return list(ctx, &config);
    }
    let name = matches.get_one::<String>("name").map_or("", String::as_str);
    if command == "add" {
        return add(ctx, &config, name, matches.get_flag("from-desktop"));
    }
    let target = Target::find(ctx, &config, name)?;
    match command {
        "show" => show(ctx, &target),
        "edit" => edit(ctx, &target),
        "remove" => remove(ctx, &config, &target),
        word => call(ctx, &target, word),
    }
}

/// A registered scene and where its script is.
struct Target<'a> {
    name: &'a str,
    scene: &'a Scene,
    repo: PathBuf,
    path: PathBuf,
}

impl<'a> Target<'a> {
    fn find(ctx: &Ctx, config: &'a Config, name: &'a str) -> Result<Self> {
        let Some(scene) = config.scenes.get(name) else {
            let near = closest(name, config.scenes.keys().map(String::as_str));
            return Err(Failure::usage(if near.is_empty() {
                format!("there is no scene named `{name}`; lm scene list shows them")
            } else {
                format!("there is no scene named `{name}`; the closest are: {}", near.join(", "))
            }));
        };
        let repo = std::path::absolute(ctx.repo()?)?;
        let path = repo.join(&scene.script);
        Ok(Self { name, scene, repo, path })
    }

    fn check_exists(&self) -> Result<()> {
        if self.path.is_file() {
            return Ok(());
        }
        bail!(
            "the script of {name} does not exist: {path}\n  Put it back, or run: lm scene remove {name}",
            name = self.name,
            path = self.path.display()
        )
    }

    fn not_executable(&self) -> Option<String> {
        (!fsx::is_executable(&self.path)).then(|| {
            let path = self.path.to_string_lossy();
            format!("the script of {} is not executable; run: chmod +x {}", self.name, quote(&path))
        })
    }
}

fn list(ctx: &Ctx, config: &Config) -> Result<Exit> {
    if config.scenes.is_empty() {
        ctx.ui.info("No scenes yet. Create one with: lm scene add <name>");
    }
    let rows: Vec<_> = config
        .scenes
        .iter()
        .map(|(name, scene)| vec![name.clone(), scene.description.clone()])
        .collect();
    ctx.ui.table(&rows);
    let scenes: Vec<_> = config
        .scenes
        .iter()
        .map(|(name, scene)| json!({ "name": name, "description": scene.description, "script": scene.script }))
        .collect();
    ctx.ui.json(&scenes)?;
    Ok(Exit::Ok)
}

fn show(ctx: &Ctx, target: &Target) -> Result<Exit> {
    target.check_exists()?;
    let bytes =
        fs::read(&target.path).with_context(|| format!("cannot read {}", target.path.display()))?;
    let text = String::from_utf8_lossy(&bytes);
    let Scene { description, script } = target.scene;
    ctx.ui.title(target.name);
    if !description.is_empty() {
        ctx.ui.info(description);
    }
    ctx.ui.info(ctx.ui.dim(script));
    ctx.ui.print(format!("\n{}", text.trim_end()));
    ctx.ui.json(&json!({
        "name": target.name, "description": description, "script": script, "text": text
    }))?;
    Ok(Exit::Ok)
}

/// Runs the script with `start` or `stop`.
fn call(ctx: &Ctx, target: &Target, word: &str) -> Result<Exit> {
    target.check_exists()?;
    if let Some(problem) = target.not_executable() {
        bail!(problem);
    }
    // Its own folder first, so a scene calls the same `lm`.
    let path = match ctx.program_folder() {
        Some(folder) => format!("{}:{}", folder.display(), ctx.env("PATH").unwrap_or_default()),
        None => ctx.env("PATH").unwrap_or_default().to_owned(),
    };
    let name = target.name;
    let command = ctx.cmd(&target.path.to_string_lossy()).arg(word).cwd(&target.repo).env("PATH", &path);
    match command.change().status()? {
        0 => {}
        code if code > 128 => bail!("{name} {word} was stopped by a signal"),
        code => bail!("{name} {word} failed with exit code {code}"),
    }
    ctx.ui.json(&json!({ "scene": name, "action": word }))?;
    Ok(Exit::Ok)
}

fn edit(ctx: &Ctx, target: &Target) -> Result<Exit> {
    target.check_exists()?;
    let set = |key: &str| ctx.env(key).filter(|value| !value.trim().is_empty());
    let editor = set("VISUAL").or_else(|| set("EDITOR")).unwrap_or("omarchy-launch-editor --inline");
    ctx.shell(&format!("{editor} \"$1\"")).arg("lm").arg(&target.path).change().run()?;
    if let Some(problem) = target.not_executable() {
        ctx.ui.warn(problem);
    }
    ctx.ui.json(&json!({ "scene": target.name, "script": target.scene.script }))?;
    Ok(Exit::Ok)
}

fn add(ctx: &Ctx, config: &Config, name: &str, from_desktop: bool) -> Result<Exit> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if !name.starts_with(|c: char| c.is_ascii_alphanumeric()) || !name.chars().all(allowed) {
        return Err(Failure::usage(format!(
            "`{name}` cannot be a scene name; use letters, digits, - and _, and start with a letter or digit"
        )));
    }
    if config.scenes.contains_key(name) {
        return Err(Failure::usage(format!(
            "{name} already exists; change it with: lm scene edit {name}"
        )));
    }
    let script = format!("scenes/{name}");
    let path = ctx.repo()?.join(&script);
    if path.symlink_metadata().is_ok() {
        return Err(Failure::usage(format!(
            "{script} already exists but is not registered; use it with: \
             lm config set scenes.{name}.script {script}"
        )));
    }
    let start = if from_desktop { open_windows(ctx, config)? } else { vec![] };
    let mut file = ctx.config_file()?;
    file.set(&format!("scenes.{name}"), &json!({ "description": "", "script": script }))?;
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would create {script} and register it as {name}"));
        for line in &start {
            ctx.ui.info(line);
        }
    } else {
        fsx::write_atomic(&path, template::script(name, &start).as_bytes(), Some(0o755))?;
        if let Err(error) = file.write() {
            let _ = fs::remove_file(&path);
            return Err(error);
        }
        ctx.ui.title(format!("Created {script}"));
        ctx.ui.info(format!("Change it with: lm scene edit {name}"));
    }
    ctx.ui.json(&json!({ "name": name, "script": script, "windows": start.len() }))?;
    Ok(Exit::Ok)
}

/// One `lm window open` line for each window open now.
fn open_windows(ctx: &Ctx, config: &Config) -> Result<Vec<String>> {
    let apps = Apps::load(ctx, &config.windows)?;
    let windows = window::in_order(ctx)?;
    let mut seen = HashSet::new();
    let mut lines = vec![];
    for window in &windows {
        let Some(app) = apps.name_of(window) else {
            ctx.ui.warn(format!(
                "skipped a window of an unknown app: {} \"{}\"",
                window.class, window.title
            ));
            continue;
        };
        // Without this, the first window would be moved instead.
        let another = if seen.insert(app) { "" } else { " --running new" };
        let workspace = quote(&window.workspace.selector());
        lines.push(format!("lm window open {} --workspace {workspace}{another}", quote(app)));
    }
    Ok(lines)
}

fn remove(ctx: &Ctx, config: &Config, target: &Target) -> Result<Exit> {
    let Target { name, scene, path, .. } = target;
    let mut file = ctx.config_file()?;
    if !file.remove(&format!("scenes.{name}"))? {
        bail!(
            "lm cannot edit a scene with a dot in its name; remove `{name}` from lomarchy.jsonc yourself"
        );
    }
    let keep = keep_script(config, target);
    ctx.ui.title(format!("Remove {name}"));
    ctx.ui.info(format!("unregister {name} in lomarchy.jsonc"));
    match &keep {
        Some(reason) => ctx.ui.info(format!("keep {}: {reason}", scene.script)),
        None => ctx.ui.info(format!("delete {}", scene.script)),
    }
    let mut removed = false;
    if !ctx.opts.dry_run && ctx.ui.confirm(&format!("Remove {name}?"))? {
        file.write()?;
        if keep.is_none() {
            fs::remove_file(path).with_context(|| format!("cannot delete {}", path.display()))?;
        }
        removed = true;
    }
    ctx.ui.json(
        &json!({ "name": name, "removed": removed, "scriptDeleted": removed && keep.is_none() }),
    )?;
    Ok(Exit::Ok)
}

/// Why the script must not be deleted with its scene.
fn keep_script(config: &Config, target: &Target) -> Option<&'static str> {
    let Ok(meta) = target.path.symlink_metadata() else { return Some("it does not exist") };
    if meta.is_dir() {
        return Some("it is a folder");
    }
    // Only the folder is resolved: deleting a link deletes the link itself.
    let folder = target.path.parent().and_then(|folder| folder.canonicalize().ok());
    let repo = target.repo.canonicalize().ok();
    if !folder.zip(repo).is_some_and(|(folder, repo)| folder.starts_with(repo)) {
        return Some("it is outside the config repo");
    }
    let shared = config.scenes.iter().any(|(name, scene)| {
        name != target.name && Path::new(&scene.script) == Path::new(&target.scene.script)
    });
    shared.then_some("another scene uses it")
}
