//! What a command is about to do: shown in groups, then confirmed once.

use lm_core::{Ctx, Result};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Group {
    pub title: String,
    pub items: Vec<String>,
    #[serde(skip)]
    sudo: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Plan {
    pub groups: Vec<Group>,
    /// What cannot be done, and why.
    pub problems: Vec<String>,
    /// Good to know, but nothing to do about it.
    pub notes: Vec<String>,
}

/// Before a question, a longer group shows only its first items, so that the
/// whole plan stays readable. A dry run shows everything.
const SHOWN: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Go,
    No,
    DryRun,
}

impl Plan {
    pub fn add(&mut self, title: &str, items: Vec<String>) {
        self.push(title, items, false);
    }

    /// The same for something that needs sudo.
    pub fn add_sudo(&mut self, title: &str, items: Vec<String>) {
        self.push(title, items, true);
    }

    fn push(&mut self, title: &str, items: Vec<String>, sudo: bool) {
        if items.is_empty() {
            return;
        }
        match self.groups.iter_mut().find(|group| group.title == title) {
            Some(group) => group.items.extend(items),
            None => self.groups.push(Group { title: title.into(), items, sudo }),
        }
    }

    /// Says what stays as it is because the user changed it here.
    pub fn note_kept(&mut self, what: &str, items: &[String]) {
        if !items.is_empty() {
            self.notes.push(format!(
                "{what} here since the last sync stay that way: {}. lm save records this.",
                items.join(" ")
            ));
        }
    }

    /// Adds what a step plans, or the reason it cannot be planned.
    pub fn step(&mut self, what: &str, step: impl FnOnce(&mut Self) -> Result<()>) {
        if let Err(error) = step(self) {
            self.problems.push(format!("{what}: {error:#}"));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn count(&self) -> usize {
        self.groups.iter().map(|group| group.items.len()).sum()
    }

    /// Shows the plan. It is the answer of a dry run; before a question it is
    /// shown even when normal output is off.
    pub fn show(&self, ctx: &Ctx) -> Result<()> {
        let mut lines = vec![];
        let mut shortened = false;
        for group in &self.groups {
            lines.push(ctx.ui.bold(&format!("{} ({})", group.title, group.items.len())));
            let (shown, rest) =
                if ctx.opts.dry_run { (&group.items[..], 0) } else { first(&group.items) };
            lines.extend(shown.iter().map(|item| format!("  {item}")));
            if rest > 0 {
                lines.push(format!("  and {rest} more"));
                shortened = true;
            }
        }
        if shortened {
            lines.push("Note: add --dry-run to see every item without changing anything.".into());
        }
        lines.extend(self.notes.iter().map(|note| format!("Note: {note}")));
        if ctx.opts.dry_run || !(ctx.opts.quiet || ctx.ui.is_json()) {
            lines.iter().for_each(|line| ctx.ui.print(line));
        } else if !ctx.opts.yes && !self.is_empty() {
            ctx.ui.tell(&lines.join("\n"))?;
        }
        if ctx.opts.dry_run {
            self.problems.iter().for_each(|problem| ctx.ui.warn(problem));
        }
        Ok(())
    }

    /// Shows the plan and asks once.
    pub fn agree(&self, ctx: &Ctx, question: &str) -> Result<Answer> {
        self.show(ctx)?;
        self.ask(ctx, question)
    }

    pub fn ask(&self, ctx: &Ctx, question: &str) -> Result<Answer> {
        if ctx.opts.dry_run {
            return Ok(Answer::DryRun);
        }
        if !self.is_empty() && !ctx.ui.confirm(question)? {
            ctx.ui.info("Nothing was changed.");
            return Ok(Answer::No);
        }
        self.explain_sudo(ctx);
        Ok(Answer::Go)
    }

    /// Says why a password is needed, before sudo asks for it.
    pub fn explain_sudo(&self, ctx: &Ctx) {
        let reasons: Vec<_> =
            self.groups.iter().filter(|group| group.sudo).map(|group| lower(&group.title)).collect();
        if !reasons.is_empty() {
            ctx.ui.title("Your password may be needed");
            ctx.ui.info(format!("sudo is used to {}.", reasons.join(", ")));
        }
    }
}

/// The items to show, and how many are left out. Never just one, which would
/// save no line.
fn first(items: &[String]) -> (&[String], usize) {
    let shown = if items.len() > SHOWN + 1 { SHOWN } else { items.len() };
    (&items[..shown], items.len() - shown)
}

fn lower(title: &str) -> String {
    let mut letters = title.chars();
    letters.next().map_or(String::new(), |first| first.to_lowercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_groups_are_shortened() {
        let items = |count| vec![String::new(); count];
        let shown = |count| {
            let items = items(count);
            let (shown, rest) = first(&items);
            (shown.len(), rest)
        };
        assert_eq!(shown(3), (3, 0));
        assert_eq!(shown(SHOWN), (SHOWN, 0));
        assert_eq!(shown(SHOWN + 1), (SHOWN + 1, 0));
        assert_eq!(shown(SHOWN + 2), (SHOWN, 2));
        assert_eq!(shown(404), (SHOWN, 404 - SHOWN));
    }
}
