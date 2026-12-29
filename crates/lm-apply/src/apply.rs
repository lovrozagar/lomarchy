//! `lm apply`: plan every part, ask once, do it, and record the result.

use clap::{Arg, ArgAction, ArgMatches, Command, builder::EnumValueParser};
use lm_core::{
    Ctx, Exit, Result, Side, bail,
    config::LocalChanges,
    fsx,
    tracked::{self, Entry, Scan, Scope},
};
use serde::Serialize;

use crate::{
    ApplyOptions, Part, Report,
    backup::{self, Area, Backup, Item},
    clones, files, installers, lists, packages,
    plan::{Answer, Plan},
    settle, system, theme,
    work::Work,
};

#[derive(Serialize)]
pub struct Outcome {
    #[serde(flatten)]
    pub report: Report,
    #[serde(rename = "dryRun")]
    dry_run: bool,
    plan: Plan,
    /// Changed on both sides, and not decided by the config or `--yes`.
    undecided: Vec<String>,
}

pub fn command() -> Command {
    let parts = |name: &'static str, help: &'static str| {
        Arg::new(name)
            .long(name)
            .value_name("part")
            .value_parser(EnumValueParser::<Part>::new())
            .value_delimiter(',')
            .action(ArgAction::Append)
            .help(help)
    };
    Command::new("apply")
        .about("Bring this machine up to date with the config repo")
        .arg(parts("only", "Only these parts, separated by commas"))
        .arg(parts("skip", "Leave these parts out"))
        .after_help(
            "Examples:\n  lm apply\n  lm apply --dry-run\n  lm apply --only files,theme\n  \
             lm apply --skip installers",
        )
}

pub fn main(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    let parts = |name: &str| matches.get_many::<Part>(name).into_iter().flatten().copied().collect();
    let outcome = run(ctx, &ApplyOptions { only: parts("only"), skip: parts("skip") })?;
    ctx.ui.json(&outcome)?;
    Ok(if outcome.report.failed.is_empty() { Exit::Ok } else { Exit::Code(1) })
}

/// Files that changed on both sides.
#[derive(Default)]
struct Undecided {
    files: Vec<Entry>,
    secrets: Vec<String>,
}

impl Undecided {
    fn is_empty(&self) -> bool {
        self.files.is_empty() && self.secrets.is_empty()
    }

    fn shown(&self) -> Vec<String> {
        let secrets = self.secrets.iter().map(|path| format!("~/{path} (secret)"));
        self.files.iter().map(files::describe).chain(secrets).collect()
    }
}

/// The answer: what takes the repo's version, and what stays as it is here.
#[derive(Default)]
struct Decided {
    files: Vec<Entry>,
    secrets: Vec<String>,
    kept: Undecided,
}

pub fn run(ctx: &Ctx, options: &ApplyOptions) -> Result<Outcome> {
    let _lock = ctx.lock()?;
    let mut work = prepare(ctx)?;
    let has = |part| options.has(part);
    let wanted = |scope| match scope {
        Scope::Home => has(Part::Files),
        Scope::System => has(Part::System),
    };
    let mut plan = Plan::default();
    let Scan { entries, unreadable, .. } = tracked::scan(ctx, &work.config, &work.record)
        .unwrap_or_else(|error| {
            work.fail(format!("files were not compared: {error:#}"));
            Scan::default()
        });
    for item in unreadable.iter().filter(|item| wanted(item.scope)) {
        let path = tracked::shown(item.scope, &item.path);
        plan.notes.push(format!("{path} cannot be read, so it is left alone: {}", item.reason));
    }
    let found = files::sort(ctx, &entries, wanted);
    plan.problems.extend(found.blocked.iter().cloned());
    let (mut ready, mut both) = (found.ready, Undecided { files: found.both, secrets: vec![] });
    let mut secrets = vec![];
    if has(Part::Files) {
        let changes = lm_secret::changes(ctx, &work.config, &work.record).unwrap_or_else(|error| {
            work.fail(format!("secrets were not compared: {error:#}"));
            vec![]
        });
        for change in changes {
            match change.side {
                Side::Repo => secrets.push(change.path),
                Side::Both => both.secrets.push(change.path),
                Side::Same | Side::Here => {}
            }
        }
    }
    let agreed = ctx.opts.yes && work.config.apply.local_changes == LocalChanges::Ask;
    if agreed || work.config.apply.local_changes == LocalChanges::Overwrite {
        ready.append(&mut both.files);
        secrets.append(&mut both.secrets);
    }

    let unsettled = system::unsettled(&work, &entries);
    files::plan(&mut plan, &ready);
    plan.add("Decrypt secrets", secrets.iter().map(|path| format!("~/{path}")).collect());
    if has(Part::System) {
        let installed = system_paths(&ready).chain(unsettled.iter().cloned()).collect::<Vec<_>>();
        plan.step("system", |plan| system::plan(&work, plan, &installed));
    }
    if has(Part::Packages) {
        let coming = packages::plan(&work, &mut plan);
        let mise = ready.iter().any(|entry| entry.path.starts_with(".config/mise/"));
        lists::plan(&work, &mut plan, coming, mise);
    }
    if has(Part::Clones) {
        clones::plan(&work, &mut plan);
    }
    if has(Part::Installers) {
        installers::plan(&work, &mut plan);
    }
    if has(Part::Theme) {
        theme::plan(&work, &mut plan, |path| ready.iter().any(|entry| entry.here == path));
    }

    plan.show(ctx)?;
    let undecided = both.shown();
    if ctx.opts.dry_run {
        return dry_run(work, plan, undecided);
    }
    let decided = decide(&work, both)?;
    // Choosing the repo's version of a file is a yes in itself.
    let asks = !plan.is_empty();
    files::plan(&mut plan, &decided.files);
    if !asks {
        plan.explain_sudo(ctx);
    } else if plan.ask(ctx, "Apply these changes?")? == Answer::No {
        return Ok(Outcome { report: work.report, dry_run: false, plan, undecided });
    }
    let Decided { files, secrets: chosen, kept } = decided;
    ready.extend(files);
    secrets.extend(chosen);
    let failing = !plan.problems.is_empty() || !work.report.failed.is_empty();
    if plan.is_empty() && secrets.is_empty() && !failing {
        ctx.ui.title("Nothing to apply: this machine is up to date");
    }

    keep_mine(&mut work, &kept);
    let doomed = doomed(&work, &ready, has(Part::Packages));
    let backup = if work.config.apply.backup {
        Backup::create(ctx, &work.config, &doomed, !secrets.is_empty())
    } else {
        Backup::default()
    };
    if has(Part::Files) {
        apply_files(&mut work, &ready, &found.blocked, &kept.secrets, !secrets.is_empty(), &backup);
    }
    if has(Part::System) {
        if ready.iter().any(|entry| entry.scope == Scope::System) {
            ctx.ui.title("Installing system files");
        }
        let changed = files::put(&mut work, &ready, Scope::System, &backup);
        let installed = system_paths(&changed).chain(unsettled).collect::<Vec<_>>();
        system::run(&mut work, &installed);
    }
    if has(Part::Packages) {
        packages::run(&mut work, &backup);
        lists::run(&mut work);
    }
    if has(Part::Clones) {
        files::guard(&mut work, &entries, clones::run);
    }
    if has(Part::Installers) {
        files::guard(&mut work, &entries, installers::run);
    }
    if has(Part::Theme) {
        files::guard(&mut work, &entries, |work| work.step("theme", theme::run));
    }
    work.step("sync record", |work| {
        settle::all(work, has(Part::System), has(Part::Files))?;
        work.record.write()
    });
    work.step("backup", |work| {
        backup.finish(work.ctx)?;
        backup::prune(work.ctx, &work.config).map(drop)
    });
    work.step("Hyprland", reload_hyprland);
    finish(&work);
    Ok(Outcome { report: work.report, dry_run: false, plan, undecided: vec![] })
}

/// Reads the config, pulls, and reads it again.
fn prepare(ctx: &Ctx) -> Result<Work<'_>> {
    let config = ctx.config()?;
    let git = ctx.git()?;
    let mut failure = None;
    if config.apply.pull {
        if !ctx.opts.dry_run {
            failure = lm_sync::pull(ctx).err();
        } else if let Some(upstream) = git.upstream() {
            ctx.ui.info(format!("lm apply first pulls {upstream}; this shows what is here already."));
        }
    }
    if git.is_repo() {
        let conflicts = git.text(&["diff", "--name-only", "--diff-filter=U"])?;
        if !conflicts.is_empty() {
            bail!("the config repo has unsolved merge conflicts, so nothing was changed:\n{conflicts}");
        }
    }
    let config = ctx.config()?;
    let (repo, host) = (ctx.repo()?, ctx.host()?);
    ctx.ui.title(format!("Applying {} to {host}", ctx.paths.tilde(&repo)));
    if !config.hosts.is_empty() && !config.hosts.contains_key(&host) {
        ctx.ui
            .info(format!("The config has nothing under hosts.{host}, so only shared files are used."));
    }
    let record = ctx.record()?;
    let mut work =
        Work { ctx, config, repo, record, report: Report::default(), held: Default::default() };
    if let Some(error) = failure {
        work.fail(format!("not pulled, so the local copy of the repo is used: {error:#}"));
    }
    Ok(work)
}

fn system_paths(entries: &[Entry]) -> impl Iterator<Item = String> {
    entries.iter().filter(|entry| entry.scope == Scope::System).map(|entry| entry.path.clone())
}

fn dry_run(mut work: Work, plan: Plan, undecided: Vec<String>) -> Result<Outcome> {
    let ui = &work.ctx.ui;
    if !undecided.is_empty() {
        ui.print(ui.bold(&format!("Different here and in the repo ({})", undecided.len())));
        undecided.iter().for_each(|file| ui.print(format!("  {file}")));
        ui.print(match work.config.apply.local_changes {
            LocalChanges::Stop => "lm apply stops because of these (apply.localChanges is stop).",
            _ => "lm apply asks whether to use the repo's version of these or keep yours.",
        });
    } else if plan.is_empty() {
        ui.print("Nothing to apply: this machine is up to date.");
    }
    work.report.changed = plan.count();
    work.report.failed.extend(plan.problems.iter().cloned());
    Ok(Outcome { report: work.report, dry_run: true, plan, undecided })
}

/// Asks about the files that changed on both sides, before anything is written.
fn decide(work: &Work, both: Undecided) -> Result<Decided> {
    let mut decided = Decided::default();
    if both.is_empty() {
        return Ok(decided);
    }
    let ui = &work.ctx.ui;
    let shown = both.shown();
    let list = format!("Different here and in the repo:\n  {}", shown.join("\n  "));
    if work.config.apply.local_changes == LocalChanges::Stop {
        bail!("nothing was changed, because apply.localChanges is stop. {list}");
    }
    let theirs = if work.config.apply.backup {
        "Use the repo's versions; yours are backed up"
    } else {
        "Use the repo's versions; yours are lost, because apply.backup is off"
    };
    let answer = ui.choose(&list, &[theirs, "Keep mine", "Decide for each file"])?;
    let mut names = shown.iter();
    let mut use_repo = || -> Result<bool> {
        let name = names.next().map_or("", String::as_str);
        Ok(match answer {
            0 => true,
            1 => false,
            _ => ui.choose(name, &["Use the repo's version", "Keep mine"])? == 0,
        })
    };
    for entry in both.files {
        if use_repo()? { decided.files.push(entry) } else { decided.kept.files.push(entry) }
    }
    for path in both.secrets {
        if use_repo()? { decided.secrets.push(path) } else { decided.kept.secrets.push(path) }
    }
    Ok(decided)
}

/// Remembers that the user saw the repo's version and preferred the one here.
/// From now on it counts as changed here, so save records it and apply does not
/// ask again.
fn keep_mine(work: &mut Work, kept: &Undecided) {
    for entry in &kept.files {
        match &entry.repo_print {
            Some(print) => drop(work.record.files.insert(entry.key.clone(), print.clone())),
            None => drop(work.record.files.remove(&entry.key)),
        }
    }
}

/// Everything here that this apply replaces or deletes.
fn doomed(work: &Work, ready: &[Entry], packages: bool) -> Vec<Item> {
    let item = |entry: &Entry| match entry.scope {
        Scope::Home => Item::new(Area::Home, &entry.path),
        Scope::System => Item::new(Area::System, &entry.path),
    };
    let mut items: Vec<_> = ready.iter().map(item).collect();
    if packages {
        items.extend(packages::doomed(work));
    }
    items
}

fn apply_files(
    work: &mut Work,
    ready: &[Entry],
    blocked: &[String],
    kept_secrets: &[String],
    secrets: bool,
    backup: &Backup,
) {
    let ctx = work.ctx;
    blocked.iter().for_each(|problem| work.fail(problem));
    if ready.iter().any(|entry| entry.scope == Scope::Home) {
        ctx.ui.title("Copying files");
    }
    let changed = files::put(work, ready, Scope::Home, backup);
    work.step("sync record", |work| {
        for entry in &changed {
            let here = fsx::fingerprint(&entry.here)?;
            work.record.settle(&entry.key, here.as_ref(), entry.repo_print.as_ref());
        }
        work.record.write()
    });
    if secrets || !kept_secrets.is_empty() {
        work.step("secrets", |work| decrypt(work, kept_secrets, backup));
    }
    if changed.iter().any(|entry| entry.path.starts_with(".config/systemd/user/")) {
        work.step("user units", |work| {
            work.ctx.cmd("systemctl").args(["--user", "daemon-reload"]).change().text().map(drop)
        });
    }
    work.step("save timer", |work| lm_sync::sync_timer(work.ctx, &work.config));
    if ctx.have("omarchy-agent-instructions") {
        work.step("agent instructions", |work| {
            work.ctx.cmd("omarchy-agent-instructions").change().text().map(drop)
        });
    }
}

fn decrypt(work: &mut Work, kept: &[String], backup: &Backup) -> Result<()> {
    if work.config.apply.backup && backup.dir.is_none() {
        bail!("left alone, because no backup could be made");
    }
    let folder = backup.secrets();
    let done = lm_secret::apply(work.ctx, &work.config, &mut work.record, kept, folder.as_deref())?;
    work.report.changed += done.restored.len() + done.removed.len();
    for (path, reason) in done.skipped {
        work.fail(format!("secret ~/{path}: {reason}"));
    }
    if !done.declined.is_empty() {
        work.ctx.ui.info("Secrets were skipped. The next lm apply asks for the passphrase again.");
    }
    // At once, or an interruption would leave the secrets as changed on both sides.
    work.record.write()
}

fn reload_hyprland(work: &mut Work) -> Result<()> {
    let ctx = work.ctx;
    let inside = ctx.env("HYPRLAND_INSTANCE_SIGNATURE").is_some_and(|value| !value.is_empty());
    let wanted = work.config.apply.reload_hyprland && work.report.changed > 0;
    if !inside || !wanted || !ctx.have("hyprctl") {
        return Ok(());
    }
    ctx.cmd("hyprctl").arg("reload").change().text()?;
    let errors = ctx.cmd("hyprctl").arg("configerrors").text()?;
    if !errors.trim().is_empty() && !errors.contains("no errors") {
        bail!("its config has errors:\n{errors}");
    }
    Ok(())
}

/// Failures once more, then what is left to do by hand.
fn finish(work: &Work) {
    let ui = &work.ctx.ui;
    let failed = &work.report.failed;
    if !failed.is_empty() {
        ui.warn(format!("{} failed; run lm apply again after fixing:", failed.len()));
        failed.iter().for_each(|failure| ui.warn(failure));
    } else if work.report.changed > 0 {
        ui.title("Applied. Open a new terminal to pick up shell changes.");
    }
    if !work.config.reminders.is_empty() {
        ui.title("Left for you to do");
        work.config.reminders.iter().for_each(|reminder| ui.info(format!("- {reminder}")));
    }
}
