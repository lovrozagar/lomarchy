//! One thing that could be deleted: as found by a task, and with its facts.

use std::{path::PathBuf, time::SystemTime};

use lm_core::{
    Ctx, Size,
    config::{ComesBack, Decide},
    exec::Cmd,
};

use crate::{
    checkout::Checkouts,
    decide::{Age, Check, Facts, Group, Policy, Why},
    settings::Setting,
};

/// A program that deletes for us.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub root: bool,
    words: Vec<String>,
}

impl Line {
    pub fn new(words: &[&str]) -> Self {
        Self { root: false, words: words.iter().map(ToString::to_string).collect() }
    }

    pub fn root(words: &[&str]) -> Self {
        Self { root: true, ..Self::new(words) }
    }

    pub fn cmd<'a>(&self, ctx: &'a Ctx) -> Cmd<'a> {
        let (program, args) = self.words.split_first().map_or(("", &[][..]), |(p, a)| (p.as_str(), a));
        let cmd = if self.root { ctx.sudo(program) } else { ctx.cmd(program).change() };
        cmd.args(args).cwd(&ctx.paths.home)
    }

    /// The command line as shown to the user.
    pub fn shown(&self) -> String {
        let sudo = if self.root { "sudo " } else { "" };
        format!("{sudo}{}", self.words.join(" "))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum How {
    /// Delete the paths, or move them to the Trash.
    Delete,
    /// Run these in order.
    Run(Vec<Line>),
}

/// Where the size of an item comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sizing {
    /// Its files.
    Files,
    /// Its files are the most it can be, because the tool picks among them.
    AtMost,
    /// The tool says so.
    Known(u64),
    Unknown,
}

/// What a task found. Everything here is known without looking at the files.
#[derive(Clone, Debug)]
pub struct Found {
    /// Task id, rule name, or `large`, `downloads` and `explore`.
    pub task: String,
    /// Heading of a group of these, such as "Old downloads".
    pub title: String,
    /// What to call this one; its path when None.
    pub label: Option<String>,
    pub paths: Vec<PathBuf>,
    pub how: How,
    pub policy: Policy,
    pub sizing: Sizing,
    pub checkouts: Checkouts,
    /// Cannot go to the Trash.
    pub permanent: bool,
    /// Said by the tool, instead of the file dates.
    pub last_use: Option<Result<SystemTime, String>>,
    /// Said by the tool, besides `/proc`.
    pub in_use: Check,
    pub kept: Option<String>,
    /// A folder whose use counts as use of this item.
    pub used_with: Option<PathBuf>,
    /// Smaller ones are not worth a question.
    pub at_least: u64,
    /// Running the task again tells whether it changed.
    pub from_tool: bool,
}

impl Found {
    pub fn new(task: &str, title: &str, cost: ComesBack, setting: Setting) -> Self {
        Self {
            task: task.into(),
            title: title.into(),
            label: None,
            paths: vec![],
            how: How::Delete,
            policy: Policy {
                age: Age::Days(setting.days),
                decide: setting.decide,
                deep: setting.deep,
                cost,
                no_task: None,
            },
            sizing: Sizing::Files,
            checkouts: Checkouts::Yours,
            permanent: false,
            last_use: None,
            in_use: Check::No,
            kept: None,
            used_with: None,
            at_least: 0,
            from_tool: false,
        }
    }

    pub fn path(mut self, path: impl Into<PathBuf>) -> Self {
        self.paths.push(path.into());
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn age(mut self, age: Age) -> Self {
        self.policy.age = age;
        self
    }

    pub fn sizing(mut self, sizing: Sizing) -> Self {
        self.sizing = sizing;
        self
    }

    pub fn checkouts(mut self, checkouts: Checkouts) -> Self {
        self.checkouts = checkouts;
        self
    }

    /// Deleted by a tool, which keeps its own files in order.
    pub fn run(mut self, lines: impl Into<Vec<Line>>) -> Self {
        self.how = How::Run(lines.into());
        self.checkouts = Checkouts::Ignore;
        self
    }

    /// Only asked about, because no task covers it.
    pub fn no_task(mut self, reason: impl Into<String>) -> Self {
        self.policy.no_task = Some(reason.into());
        self.policy.decide = Decide::Auto;
        self
    }

    pub fn needs_root(&self) -> bool {
        matches!(&self.how, How::Run(lines) if lines.iter().any(|line| line.root))
    }

    pub fn name(&self, ctx: &Ctx) -> String {
        match (&self.label, self.paths.first()) {
            (Some(label), _) => label.clone(),
            (None, Some(path)) => ctx.paths.tilde(path),
            (None, None) => self.title.clone(),
        }
    }
}

/// The size of an item, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bytes {
    pub frees: u64,
    /// Stays on disk, because other folders use the same files.
    pub shared: u64,
    pub exact: bool,
}

impl Bytes {
    pub fn text(&self) -> String {
        match (self.exact, self.frees) {
            (true, bytes) => Size(bytes).to_string(),
            (false, 0) => "size unknown".into(),
            (false, bytes) => format!("up to {}", Size(bytes)),
        }
    }

    /// What a total may count.
    pub fn sure(&self) -> u64 {
        if self.exact { self.frees } else { 0 }
    }
}

/// An item with its facts and its group.
#[derive(Clone, Debug)]
pub struct Item {
    pub found: Found,
    pub name: String,
    pub facts: Facts,
    pub bytes: Bytes,
    /// Drive and number of each path, to notice when one is swapped.
    pub ids: Vec<(u64, u64)>,
    pub why: Why,
    /// Whether it would go without a question if its task said so.
    pub would_go: bool,
    /// None when it is not a file or folder.
    pub is_dir: Option<bool>,
    /// Main repos of the worktrees in it.
    pub worktree_of: Vec<PathBuf>,
}

impl Item {
    pub fn group(&self) -> Group {
        self.why.group()
    }

    pub fn goes_to_trash(&self, permanent: bool) -> bool {
        self.found.how == How::Delete
            && self.found.policy.cost == ComesBack::Never
            && !self.found.permanent
            && !permanent
    }

    /// Bytes it adds to the total when it is deleted.
    pub fn freed(&self, permanent: bool) -> u64 {
        if self.goes_to_trash(permanent) { 0 } else { self.bytes.sure() }
    }

    pub fn if_deleted(&self, permanent: bool) -> String {
        let cost = match self.found.policy.cost {
            ComesBack::Itself => "comes back by itself when needed",
            ComesBack::Rebuild => "comes back by a rebuild or a large download",
            ComesBack::Never => "gone for good",
        };
        if self.goes_to_trash(permanent) {
            return "Moved to Trash; space is freed when you empty it".into();
        }
        format!("Deleted permanently; {cost}")
    }

    /// Whether everything in `other` is inside this item.
    pub fn contains(&self, other: &Self) -> bool {
        !other.found.paths.is_empty()
            && other
                .found
                .paths
                .iter()
                .all(|path| self.found.paths.iter().any(|mine| path.starts_with(mine)))
    }
}
