//! `lm save`: this machine to the config repo.

use std::path::Path;

use lm_core::{
    Config, Ctx, Record, Result, Side, bail,
    tracked::{self, Scan, shown},
};
use lm_secret::Change as SecretChange;
use serde::Serialize;

use crate::{
    SaveOptions,
    files::{self, FileChange, TooLarge},
    lists::{ListChange, Lists},
    repo::{self, Push},
    timer,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    files: Vec<FileChange>,
    /// Encrypted into the repo.
    secrets: Vec<String>,
    lists: Vec<ListChange>,
    too_large: Vec<TooLarge>,
    /// Changed in the repo and left for `lm apply`.
    waiting_for_apply: usize,
    commit: Option<String>,
    push: Push,
    push_problem: Option<String>,
}

/// Saves. A scheduled save has no one watching, so it reports trouble as a
/// notification.
pub fn run(ctx: &Ctx, options: &SaveOptions) -> Result<Report> {
    let result = save(ctx, options);
    if ctx.env(timer::SCHEDULED).is_some() {
        match &result {
            Ok(Report { push_problem: Some(problem), .. }) => {
                notify(ctx, "Setup saved, push is waiting", problem);
            }
            Err(error) => notify(ctx, "Setup not saved", &format!("{error:#}")),
            Ok(_) => {}
        }
    }
    result
}

fn notify(ctx: &Ctx, title: &str, text: &str) {
    let first = text.lines().next().unwrap_or_default().trim_end_matches([':', '.']);
    let text = format!("{first}. Run lm save to see more.");
    let _ = ctx.cmd("notify-send").args(["--app-name=lm", title, &text]).change().capture();
}

fn save(ctx: &Ctx, options: &SaveOptions) -> Result<Report> {
    let config = ctx.config()?;
    let git = ctx.git()?;
    let commit = config.save.commit && !options.no_commit;
    if commit {
        repo::check(&git)?;
    }
    let with_secrets = lm_secret::check(ctx, &config)?;
    let _lock = ctx.lock()?;
    if !ctx.opts.dry_run {
        files::remove_leftovers(&git.dir)?;
    }
    let mut record = ctx.record()?;
    let found = tracked::scan(ctx, &config, &record)?;
    let secrets = if with_secrets { lm_secret::changes(ctx, &config, &record)? } else { vec![] };
    stop_on_conflicts(&found, &secrets)?;

    let host = ctx.host()?;
    ctx.ui.title(format!("Saving {host} to {}", ctx.paths.tilde(&git.dir)));
    warn_about(ctx, &config, &found)?;
    let mut report = Report {
        files: files::changes(&found, |side| side == Side::Here),
        secrets: secrets.iter().filter(|s| s.side == Side::Here).map(|s| s.path.clone()).collect(),
        lists: vec![],
        too_large: files::too_large(&found),
        waiting_for_apply: 0,
        commit: None,
        push: Push::Off,
        push_problem: None,
    };

    let lists = if ctx.opts.dry_run {
        Lists::compare(ctx, &config, &record)?
    } else {
        let copied = copy(ctx, &config, &git.dir, &found, &mut record, &mut report);
        // Also after a failure: what was copied counts as synced, or the next
        // change of those files would look like a change on both sides.
        record.write()?;
        copied?
    };
    report.lists = lists.changes.iter().filter(|item| item.side == Side::Here).cloned().collect();
    report.waiting_for_apply = found.entries.iter().filter(|entry| entry.side == Side::Repo).count()
        + secrets.iter().filter(|secret| secret.side == Side::Repo).count()
        + lists.changes.iter().filter(|item| item.side == Side::Repo).count();
    tell(ctx, &report, &lists);
    if let Err(error) = timer::sync(ctx, &config) {
        ctx.ui.warn(format!("the automatic save could not be set up: {error:#}"));
    }
    warn_about_clones(ctx, &config);

    if ctx.opts.dry_run || !commit {
        ctx.ui.info(if commit { "would commit, pull and push" } else { "copied, not committed" });
        return Ok(report);
    }
    report.commit = repo::commit(ctx, &git, &config, &message(&config, options, &host))?;
    ctx.ui.info(if report.commit.is_some() { "committed" } else { "nothing new to commit" });
    let synced = git.head();
    if config.save.push && !options.no_push {
        // The commit counts even if pulling stops on a conflict.
        remember(&mut record, synced)?;
        (report.push, report.push_problem) = repo::publish(ctx, &git)?;
        if report.commit.is_some() {
            report.commit = git.head();
        }
        match (&report.push, &report.push_problem) {
            (Push::Pushed, _) => ctx.ui.info("pushed"),
            (_, Some(problem)) => {
                ctx.ui.warn(format!("saved here but not pushed; the next save tries again: {problem}"));
            }
            _ => {}
        }
    } else {
        remember(&mut record, synced)?;
    }
    Ok(report)
}

fn remember(record: &mut Record, commit: Option<String>) -> Result<()> {
    if record.commit != commit {
        record.commit = commit;
        record.write()?;
    }
    Ok(())
}

fn message(config: &Config, options: &SaveOptions, host: &str) -> String {
    let given = options.message.as_deref().map(str::trim).filter(|text| !text.is_empty());
    let default = Some(config.save.message.trim()).filter(|text| !text.is_empty());
    given.map_or_else(
        || {
            let time = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
            default.unwrap_or("save from {host} {time}").replace("{host}", host).replace("{time}", &time)
        },
        str::to_owned,
    )
}

fn stop_on_conflicts(found: &Scan, secrets: &[SecretChange]) -> Result<()> {
    let files = files::conflicts(found);
    let secrets: Vec<_> = secrets.iter().filter(|s| s.side == Side::Both).map(|s| &s.path).collect();
    if files.is_empty() && secrets.is_empty() {
        return Ok(());
    }
    let mut text = "nothing was saved, because these differ here and in the repo, and lm cannot tell \
                    which version you want:\n"
        .to_owned();
    for path in &files {
        text += &format!("  {path}\n");
    }
    for path in &secrets {
        text += &format!("  ~/{path} (encrypted)\n");
    }
    text += "See the difference with lm diff. Then run lm apply to take the version in the repo";
    if !files.is_empty() {
        text += ", or lm track <path> to save the version here";
    }
    if !secrets.is_empty() {
        text += ", or lm secret add <path> to save an encrypted one from here";
    }
    bail!("{text}.")
}

/// Everything that writes to the repo before the commit.
fn copy(
    ctx: &Ctx,
    config: &Config,
    repo: &Path,
    found: &Scan,
    record: &mut Record,
    report: &mut Report,
) -> Result<Lists> {
    for stale in &found.stale {
        files::delete(repo, &stale.repo)?;
    }
    record.files.retain(|key, _| found.entries.iter().any(|entry| entry.key == *key));
    for entry in found.entries.iter().filter(|entry| entry.side == Side::Same && !entry.skipped()) {
        record.settle(&entry.key, entry.here_print.as_ref(), entry.repo_print.as_ref());
    }
    let changed: Vec<_> = found.entries.iter().filter(|entry| entry.side == Side::Here).collect();
    files::copy(repo, &changed, record)?;
    report.secrets = lm_secret::save(ctx, config, record)?;
    let lists = Lists::compare(ctx, config, record)?;
    lists.save(repo, record)?;
    Ok(lists)
}

fn warn_about(ctx: &Ctx, config: &Config, found: &Scan) -> Result<()> {
    for (scope, path) in &found.checkouts {
        let path = shown(*scope, path);
        ctx.ui.warn(format!(
            "{path} is a git repo: its files are saved, its history is not; clones can restore it"
        ));
    }
    for file in files::too_large(found) {
        let (size, max) = (lm_core::Size(file.size), config.save.max_file_size);
        ctx.ui.warn(format!("{} is not saved: {size} is over save.maxFileSize, {max}", file.path));
    }
    for item in files::unreadable(found) {
        ctx.ui.warn(format!("{} cannot be read, so it is not saved: {}", item.path, item.reason));
    }
    let gone = found.entries.iter().filter(|e| e.side == Side::Here && e.here_print.is_none());
    let gone: Vec<_> = gone.collect();
    for item in tracked::list(ctx, config)? {
        let emptied = gone.iter().any(|entry| entry.repo.starts_with(&item.repo));
        if emptied && item.here.symlink_metadata().is_err() {
            let path = shown(item.scope, &item.path);
            ctx.ui.warn(format!(
                "{path} is gone here, so it leaves the repo too; lm untrack {path} takes it off the list"
            ));
        }
    }
    Ok(())
}

fn tell(ctx: &Ctx, report: &Report, lists: &Lists) {
    let mut lines: Vec<_> =
        report.files.iter().map(|file| format!("{:<8} {}", file.change.word(), file.path)).collect();
    lines.extend(report.secrets.iter().map(|path| format!("secret   ~/{path}")));
    lines.extend(report.lists.iter().map(ListChange::text));
    let more = lines.len().saturating_sub(40);
    lines.truncate(40);
    for line in &lines {
        ctx.ui.info(line);
    }
    if more > 0 {
        ctx.ui.info(format!("and {more} more"));
    }
    for item in lists.changes.iter().filter(|item| item.side == Side::Both) {
        ctx.ui.warn(format!(
            "{} is set here, but the repo has another one, which stays; lm apply takes that one",
            item.text()
        ));
    }
    if report.waiting_for_apply > 0 {
        let count = report.waiting_for_apply;
        ctx.ui.info(format!("{count} changed in the repo and not here yet; lm apply brings them"));
    }
}

/// Work in a clone that a new machine would not get.
fn warn_about_clones(ctx: &Ctx, config: &Config) {
    for clone in config.clones.iter().filter(|clone| clone.warn_unpushed) {
        let git = ctx.git_at(&ctx.paths.home.join(&clone.path));
        if !git.is_repo() {
            continue;
        }
        let path = format!("~/{}", clone.path);
        let warning = match (git.is_dirty(), git.unpushed()) {
            (Ok(true), _) => format!("{path} has uncommitted changes"),
            (Ok(false), Ok(0)) => continue,
            (Ok(false), Ok(1)) => format!("{path} has 1 commit that is not pushed"),
            (Ok(false), Ok(count)) => format!("{path} has {count} commits that are not pushed"),
            (Err(error), _) | (_, Err(error)) => {
                ctx.ui.warn(format!("{path} could not be checked for unsaved work: {error:#}"));
                continue;
            }
        };
        ctx.ui.warn(format!("{warning}: a new machine gets only what is pushed"));
    }
}
