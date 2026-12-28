//! `lm init`: connects an existing config repo or creates a new one.

use std::{
    fs,
    path::{Path, PathBuf},
};

use clap::{Arg, ArgAction, ArgMatches, Command};
use lm_apply::{ApplyOptions, Report};
use lm_core::{
    Config, ConfigFile, Context, Ctx, Exit, Failure, Result, bail, config_file::NAME, ctx::Machine,
};
use lm_sync::SaveOptions;
use serde_json::json;

use crate::{
    access, create,
    link::{Link, Place},
    progress::{Progress, Step},
    remote, repo,
    scan::Lists,
    support::{folder, is_free, is_refused, refused},
};

const QUESTION: &str = "Link to your config repo (Enter to create a new one):";

/// The commands of other crates that `lm init` runs.
pub struct Neighbors {
    pub save: fn(&Ctx, &SaveOptions) -> Result<()>,
    pub apply: fn(&Ctx, &ApplyOptions) -> Result<Report>,
    pub capture: fn(&Ctx, &Config) -> Result<Lists>,
}

const REAL: Neighbors =
    Neighbors { save: lm_sync::save, apply: lm_apply::apply, capture: lm_sync::capture };

pub fn command() -> Command {
    Command::new("init")
        .about("Connect your config repo to this machine, or create one")
        .arg(
            Arg::new("source")
                .value_name("git-url|owner/repo|path")
                .help("Your config repo; owner/repo means GitHub. Asked for when left out"),
        )
        .arg(
            Arg::new("new")
                .long("new")
                .action(ArgAction::SetTrue)
                .conflicts_with("source")
                .help("Create a config from this machine without asking"),
        )
        .arg(
            Arg::new("path")
                .long("path")
                .value_name("dir")
                .help("Folder for the config repo [default: ~/.local/share/lomarchy/config]"),
        )
        .arg(
            Arg::new("remote")
                .long("remote")
                .value_name("git-url")
                .requires("new")
                // Named here too: clap drops `requires` when `new` conflicts with something given.
                .conflicts_with("source")
                .help("With --new: push the config to this empty repo"),
        )
        .after_help(
            "Run the same line again after an interruption; finished steps are skipped.\n\n\
             Examples:\n  lm init\n  lm init me/setup\n  lm init git@example.com:me/setup.git --yes\n  \
             lm init --new --remote git@example.com:me/setup.git",
        )
}

pub fn run(ctx: &Ctx, matches: &ArgMatches) -> Result<Exit> {
    start(ctx, &REAL, matches)
}

pub fn start(ctx: &Ctx, neighbors: &Neighbors, matches: &ArgMatches) -> Result<Exit> {
    if ctx.opts.repo.is_some() {
        return Err(Failure::usage("lm init takes the folder as --path, not --repo"));
    }
    let text = |name: &str| matches.get_one::<String>(name).cloned();
    let new = matches.get_flag("new");
    let mut source = text("source").map(|source| Link::parse(ctx, &source));
    let init = Init {
        ctx,
        neighbors,
        repo: text("path").map_or_else(|| Ok(ctx.paths.default_repo()), |path| folder(ctx, &path))?,
        host: ctx.opts.host.clone().map_or_else(|| ctx.hostname(), Ok)?,
        ask: !new && !ctx.opts.yes,
    };

    if let Some(progress) = Progress::load(ctx).filter(|progress| progress.repo.join(NAME).is_file()) {
        if let Some(source) = source {
            init.must_be(&progress.repo, &source?)?;
        }
        ctx.ui.title(format!("Continuing with {}", ctx.paths.tilde(&progress.repo)));
        return init.go_on(progress);
    }
    if let Some(machine) = ctx.machine()? {
        if machine.repo.is_dir() {
            if let Some(source) = source {
                init.must_be(&machine.repo, &source?)?;
            }
            ctx.ui.title("This machine is already connected. lm repo changes that.");
            repo::show(ctx, &machine.repo)?;
            return Ok(Exit::Ok);
        }
        let place = ctx.paths.tilde(&machine.repo);
        ctx.ui.warn(format!(
            "The config repo folder {place} is gone, so this machine is connected again."
        ));
    }

    if new {
        return init.create(false, text("remote"));
    }
    loop {
        let link = match source.take() {
            Some(link) => link,
            None if !ctx.ui.has_terminal() => {
                return Err(Failure::needs_terminal(
                    "a terminal is needed to ask for your config repo; pass its link, or --new to create one",
                ));
            }
            None => match ctx.ui.ask(QUESTION)?.as_str() {
                "" => return init.create(false, None),
                text => Link::parse(ctx, text),
            },
        };
        match link.and_then(|link| init.connect(link)) {
            // A link that does not work leads back to the question.
            Err(error) if is_refused(&error) && ctx.ui.has_terminal() && !ctx.opts.yes => {
                ctx.ui.warn(format!("{error:#}"));
            }
            result => return result,
        }
    }
}

struct Init<'a> {
    ctx: &'a Ctx,
    neighbors: &'a Neighbors,
    repo: PathBuf,
    host: String,
    ask: bool,
}

impl Init<'_> {
    /// Refuses to continue when the user named another repo than the one here.
    fn must_be(&self, repo: &Path, source: &Link) -> Result<()> {
        if self.is_clone_of(repo, source) {
            return Ok(());
        }
        bail!(
            "this machine is connected to {}, which does not come from {}; lm repo show and lm repo remote \
             show and change that",
            self.ctx.paths.tilde(repo),
            source.url
        );
    }

    fn is_clone_of(&self, repo: &Path, source: &Link) -> bool {
        if let Place::Folder(folder) = &source.place
            && fs::canonicalize(folder).ok() == fs::canonicalize(repo).ok()
        {
            return true;
        }
        let address = remote::address(&self.ctx.git_at(repo));
        address.and_then(|url| Link::parse(self.ctx, &url).ok()).is_some_and(|here| here.same(source))
    }

    fn create(&self, into_clone: bool, remote: Option<String>) -> Result<Exit> {
        let plan =
            create::Plan { repo: &self.repo, host: &self.host, into_clone, remote, ask: self.ask };
        match create::start(self.ctx, self.neighbors, plan)? {
            Some(progress) => self.go_on(progress),
            None => self.not_connected(),
        }
    }

    fn not_connected(&self) -> Result<Exit> {
        self.ctx.ui.json(&json!({ "folder": self.repo, "connected": false }))?;
        Ok(Exit::Ok)
    }

    fn connect(&self, mut link: Link) -> Result<Exit> {
        let ctx = self.ctx;
        let place = ctx.paths.tilde(&self.repo);
        let fresh = is_free(&self.repo)?;
        if !fresh && !(ctx.git_at(&self.repo).is_repo() && self.is_clone_of(&self.repo, &link)) {
            bail!("{place} already exists and holds something else; choose another folder with --path");
        }
        if ctx.opts.dry_run {
            remote::branches(ctx, &mut link)?;
            ctx.ui
                .info(format!("would connect {} in {place}, show what apply changes and ask", link.url));
            return self.not_connected();
        }
        if fresh {
            self.clone_repo(&mut link)?;
        } else {
            ctx.ui.info(format!("{place} already has it."));
            self.update();
        }
        remote::accept_pushes(ctx, &link)?;
        set_identity(ctx, &self.repo)?;

        let file = self.repo.join(NAME);
        if !file.is_file() {
            let result = self.add_config();
            // Nothing of it was used, so the next run starts over.
            if fresh && !file.is_file() {
                fs::remove_dir_all(&self.repo)?;
            }
            return result;
        }
        ConfigFile::load(&file)?.config().with_context(|| {
            format!("not connected; fix {} and run the same line again", ctx.paths.tilde(&file))
        })?;
        let progress = Progress {
            repo: self.repo.clone(),
            host: self.host.clone(),
            step: Step::Apply,
            remote: None,
            secrets: vec![],
        };
        progress.write(ctx)?;
        self.go_on(progress)
    }

    /// For a repo without `lomarchy.jsonc`.
    fn add_config(&self) -> Result<Exit> {
        let ui = &self.ctx.ui;
        if self.ctx.git_at(&self.repo).head().is_none() {
            ui.info("The repo is empty, so a new config is made in it.");
            return self.create(true, None);
        }
        ui.info(format!("The repo has files but no {NAME}."));
        if ui.confirm("Add one, made from this machine?")? {
            return self.create(true, None);
        }
        self.not_connected()
    }

    /// Clones next to the final place, so that only a complete clone gets there.
    fn clone_repo(&self, link: &mut Link) -> Result<()> {
        let ctx = self.ctx;
        let parent = self.repo.parent().context("the config repo cannot be /")?;
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot make {}", ctx.paths.tilde(parent)))?;
        let temporary = tempfile::Builder::new().prefix(".lm-init-").tempdir_in(parent)?;
        let clone = temporary.path().join("repo");
        ctx.ui.title(format!("Cloning {}", link.url));
        access::reach(ctx, link, |link| {
            let args = ["clone", "-q", "-o", "origin", "--", &link.url];
            access::git(ctx, parent).args(args).arg(&clone).change()
        })?;
        self.choose_branch(&clone, link)?;
        fs::rename(&clone, &self.repo)
            .with_context(|| format!("cannot make {}", ctx.paths.tilde(&self.repo)))
    }

    /// A server can name a default branch that nobody ever pushed, often
    /// `master`. Its clone looks empty although the config is on another branch.
    fn choose_branch(&self, clone: &Path, link: &Link) -> Result<()> {
        let git = self.ctx.git_at(clone);
        if git.head().is_some() {
            return Ok(());
        }
        let names =
            git.text(&["for-each-ref", "--format=%(refname:lstrip=3)", "refs/remotes/origin"])?;
        let names: Vec<_> = names.lines().filter(|name| *name != "HEAD").collect();
        let name = match names[..] {
            [] => return Ok(()),
            [name] => name,
            _ => *names.iter().find(|name| ["main", "master"].contains(name)).ok_or_else(|| {
                refused(format!(
                    "{} has no default branch; set it on the server to one of: {}",
                    link.url,
                    names.join(", ")
                ))
            })?,
        };
        git.cmd()
            .args(["checkout", "-q", "-B", name, "--track", &format!("origin/{name}")])
            .change()
            .run()
    }

    /// Brings a clone that was already here up to date when that is simple. It
    /// may fail, for example without a network.
    fn update(&self) {
        let pull = access::git(self.ctx, &self.repo).args(["pull", "-q", "--ff-only"]).change();
        if self.ctx.git_at(&self.repo).upstream().is_some() && !pull.ok() {
            self.ctx.ui.warn("The newest version could not be fetched, so the one here is used.");
        }
    }

    /// The remaining steps, also after an interruption.
    fn go_on(&self, progress: Progress) -> Result<Exit> {
        let ctx = self.ctx;
        if progress.step == Step::Apply {
            return self.apply(&progress);
        }
        if ctx.opts.dry_run {
            ctx.ui.info("would save the new config and set its upstream");
            return self.not_connected();
        }
        create::finish(ctx, self.neighbors, progress, self.ask)
    }

    fn apply(&self, progress: &Progress) -> Result<Exit> {
        let ctx = self.ctx;
        if !ctx.opts.dry_run {
            ctx.write_machine(&Machine { repo: progress.repo.clone(), host: progress.host.clone() })?;
        }
        let place = ctx.paths.tilde(&progress.repo);
        ctx.ui.title(format!("Connected {place} as {}", progress.host));
        // With `yes`, the preview includes what the one question below decides.
        let preview = ctx.with_opts(|opts| {
            opts.repo = Some(progress.repo.clone());
            opts.host = Some(progress.host.clone());
            opts.yes = true;
            opts.dry_run = true;
        })?;
        let planned = (self.neighbors.apply)(&preview, &ApplyOptions::default())?;
        if ctx.opts.dry_run {
            return self.not_connected();
        }
        // Without changes it still runs, which records that both sides are equal.
        if planned.changed > 0 && !self.agreed()? {
            Progress::clear(ctx)?;
            ctx.ui.info("Connected, and nothing was changed. lm apply does it later.");
            return self.applied(progress, None);
        }
        let agreed = ctx.with_opts(|opts| opts.yes = true)?;
        let report = (self.neighbors.apply)(&agreed, &ApplyOptions::default())?;
        Progress::clear(ctx)?;
        if report.failed.is_empty() {
            ctx.ui.title("This machine is set up");
        } else {
            ctx.ui.warn("Some parts failed. lm apply tries them again.");
        }
        self.applied(progress, Some(report))
    }

    fn agreed(&self) -> Result<bool> {
        let ctx = self.ctx;
        if !ctx.ui.has_terminal() && !ctx.opts.yes {
            return Err(Failure::needs_terminal(
                "connected, but nothing was applied; a terminal or --yes is needed to agree to the changes",
            ));
        }
        let kept = if ctx.config()?.apply.backup {
            "Your versions of these files are backed up."
        } else {
            "Your versions of these files are lost, because apply.backup is off."
        };
        ctx.ui.info(kept);
        ctx.ui.confirm("Apply these changes?")
    }

    /// The result. No report means the user said no.
    fn applied(&self, progress: &Progress, report: Option<Report>) -> Result<Exit> {
        let applied = report.is_some();
        let report = report.unwrap_or_default();
        self.ctx.ui.json(&json!({
            "folder": progress.repo,
            "host": progress.host,
            "upstream": remote::address(&self.ctx.git_at(&progress.repo)),
            "connected": true,
            "applied": applied,
            "changed": report.changed,
            "failed": report.failed,
        }))?;
        Ok(if report.failed.is_empty() { Exit::Ok } else { Exit::Code(1) })
    }
}

/// Commits need a name. When git has none, the user and host names are used, in
/// this repo only.
pub fn set_identity(ctx: &Ctx, repo: &Path) -> Result<()> {
    let git = ctx.git_at(repo);
    if git.capture(&["var", "GIT_AUTHOR_IDENT"])?.ok()
        && git.capture(&["var", "GIT_COMMITTER_IDENT"])?.ok()
    {
        return Ok(());
    }
    let user = ctx.env("USER").unwrap_or("user");
    let email = format!("{user}@{}", ctx.hostname()?);
    for (key, value) in [("user.name", user), ("user.email", &email)] {
        git.cmd().args(["config", key, value]).change().text()?;
    }
    Ok(())
}
