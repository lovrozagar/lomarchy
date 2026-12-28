//! `lm config`

mod areas;
mod check;
mod edit;
mod syntax;

pub use areas::files;
pub use check::problems;

use clap::{Arg, ArgMatches, Command};
use lm_core::{Config, Ctx, Def, Exit, Result, Section, config_file::NAME};
use serde_json::{Value, json};

pub fn def() -> Def {
    Def { section: Section::Config, build, run }
}

fn build() -> Command {
    let key =
        || Arg::new("key").required(true).help("Dotted name, such as save.schedule or files.track.0");
    Command::new("config")
        .about("Your settings and the files that hold them")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("list")
                .about("List every settings area, its real file and purpose")
                .after_help("Example:\n  lm config list"),
        )
        .subcommand(
            Command::new("get")
                .about("Print a value, or its default when it is not set")
                .arg(key())
                .after_help("Examples:\n  lm config get save.schedule\n  lm config get files.track"),
        )
        .subcommand(
            Command::new("set")
                .about("Check and write a value; comments and formatting stay")
                .arg(key())
                .arg(
                    Arg::new("value")
                        .required(true)
                        .allow_hyphen_values(true)
                        .help("JSON, or plain text"),
                )
                .after_help(
                    "Examples:\n  lm config set save.schedule daily\n  lm config set clean.staleDays 30\n  \
                     lm config set files.ignore '[\"*.log\", \"cache/\"]'",
                ),
        )
        .subcommand(
            Command::new("edit")
                .about("Open lomarchy.jsonc, or the file of an area, in your editor")
                .arg(Arg::new("area").help("Area from lm config list, or a file name"))
                .after_help("Examples:\n  lm config edit\n  lm config edit hypr\n  lm config edit hypr/bindings.lua"),
        )
        .subcommand(
            Command::new("check")
                .about("Check lomarchy.jsonc, the syntax of tracked files, and what they refer to")
                .after_help("Example:\n  lm config check"),
        )
        .subcommand(
            Command::new("schema")
                .about("Print the JSON Schema of lomarchy.jsonc")
                .after_help("Example:\n  lm config schema > v1.json"),
        )
        .subcommand(
            Command::new("path")
                .about("Print the folder of your config repo")
                .after_help("Example:\n  cd \"$(lm config path)\""),
        )
}

fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let Some((name, matches)) = matches.subcommand() else {
        return Err(lm_core::Failure::usage("say what to do; see lm config --help"));
    };
    let text = |id: &str| matches.get_one::<String>(id).map_or("", String::as_str);
    match name {
        "list" => areas::list(ctx)?,
        "get" => {
            let value = ctx.config_file()?.get(text("key"))?;
            ctx.ui.print(match &value {
                Value::String(text) => text.clone(),
                other => serde_json::to_string_pretty(other)?,
            });
            ctx.ui.json(&value)?;
        }
        "set" => set(ctx, text("key"), text("value"))?,
        "edit" => edit::run(ctx, matches.get_one::<String>("area").map(String::as_str))?,
        "check" => return check::run(ctx),
        "schema" => {
            let schema = Config::json_schema();
            ctx.ui.print(serde_json::to_string_pretty(&schema)?);
            ctx.ui.json(&schema)?;
        }
        _ => {
            let repo = ctx.repo()?;
            ctx.ui.print(repo.display().to_string());
            ctx.ui.json(&repo)?;
        }
    }
    Ok(Exit::Ok)
}

fn set(ctx: &Ctx, key: &str, text: &str) -> Result<()> {
    let value = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
    let mut file = ctx.config_file()?;
    let before = file.config()?;
    file.set(key, &value)?;
    if ctx.opts.dry_run {
        ctx.ui.info(format!("would set {key} to {value} in {NAME}"));
    } else {
        file.write()?;
        ctx.ui.info(format!("{key} is now {value}"));
        after_change(ctx, &before, &file.config()?)?;
    }
    ctx.ui.json(&json!({ "key": key, "value": value }))
}

/// The save timer follows `save.schedule`. With `--repo` the change is not
/// about this machine.
fn after_change(ctx: &Ctx, before: &Config, now: &Config) -> Result<()> {
    if before.save.schedule != now.save.schedule && ctx.opts.repo.is_none() {
        lm_sync::sync_timer(ctx, now)?;
    }
    Ok(())
}
