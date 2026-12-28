//! The review: which screen is shown and what was answered. Pure: keys in,
//! state out, so every path can be tested without a terminal.

use std::{cmp::Reverse, collections::BTreeSet, path::PathBuf, time::SystemTime};

use crate::{decide::Group, item::Item, plan, report::in_group, scan::outermost};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Esc,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
}

/// What the program has to do after a key.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    Quit,
    /// Leave the confirm screen of things marked by hand.
    Back,
    /// The confirm screen was accepted.
    Delete,
    /// Call `show_inside` with what is in this item.
    LookInside(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Yes,
    No,
    /// No, and never ask again.
    Never,
}

/// One question, about items that are alike.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub items: Vec<usize>,
    /// One per item, once it is answered.
    pub answer: Option<Vec<Choice>>,
    /// Yes to this, and to everything of the task that would go by itself.
    pub always: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    /// The groups, with the one that `o` opens.
    Summary {
        at: usize,
    },
    Group {
        group: Group,
        items: Vec<usize>,
        at: usize,
    },
    Step,
    /// What is in the item of this step.
    Inside {
        rows: Vec<String>,
        at: usize,
    },
    /// The items of this step, answered one by one.
    Split {
        choices: Vec<Choice>,
        at: usize,
    },
    Confirm {
        at: usize,
    },
}

/// Answers that end up in the config.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answers {
    /// Tasks and rules that go without a question from now on.
    pub go: BTreeSet<String>,
    pub keep: Vec<PathBuf>,
}

pub struct Review {
    pub items: Vec<Item>,
    /// Taken without a question.
    pub goes: Vec<usize>,
    pub steps: Vec<Step>,
    pub screen: Screen,
    pub help: bool,
    /// Said once, below the next screen.
    pub note: Option<String>,
    /// The step that is shown.
    pub at: usize,
    pub permanent: bool,
    pub target: Option<u64>,
    pub now: SystemTime,
    /// What the scan could not do.
    pub notes: Vec<String>,
    /// Whether answers can be saved.
    connected: bool,
    /// Marked by hand, so there is no summary to go back to.
    marked: bool,
    trail: Vec<usize>,
}

/// How a review is set up.
#[derive(Clone, Copy)]
pub struct Setup {
    pub permanent: bool,
    pub target: Option<u64>,
    pub connected: bool,
    pub now: SystemTime,
}

const PAGE: usize = 10;

impl Review {
    pub fn new(items: Vec<Item>, notes: Vec<String>, setup: Setup) -> Self {
        let mut steps = plan::alike(&items, &in_group(&items, Group::YourCall));
        if setup.target.is_some() {
            steps.sort_by_key(|step| plan::cost(&items[step[0]]));
        } else {
            steps.sort_by_key(|step| Reverse(plan::size(&items, step).frees));
        }
        Self {
            goes: plan::goes(&items, setup.target, setup.permanent),
            steps: steps.into_iter().map(|items| Step { items, answer: None, always: false }).collect(),
            items,
            screen: Screen::Summary { at: 0 },
            help: false,
            note: None,
            at: 0,
            permanent: setup.permanent,
            target: setup.target,
            now: setup.now,
            notes,
            connected: setup.connected,
            marked: false,
            trail: vec![],
        }
    }

    /// Only the confirm screen, for things marked by hand.
    pub fn marked(items: Vec<Item>, setup: Setup) -> Self {
        let mut review = Self::new(items, vec![], setup);
        review.goes = (0..review.items.len()).collect();
        review.steps.clear();
        review.screen = Screen::Confirm { at: 0 };
        review.marked = true;
        review
    }

    /// Whether an earlier `Y` already answers a step.
    fn implied(&self, step: &Step) -> bool {
        let task = |step: &Step| &self.items[step.items[0]].found.task;
        step.answer.is_none()
            && self.steps.iter().any(|other| other.always && task(other) == task(step))
            && step.items.iter().all(|index| self.items[*index].would_go)
    }

    fn answered(&self, wanted: Choice) -> Vec<usize> {
        let mut found = vec![];
        for step in &self.steps {
            match &step.answer {
                Some(choices) => {
                    let pairs = step.items.iter().zip(choices);
                    found
                        .extend(pairs.filter(|(_, choice)| **choice == wanted).map(|(index, _)| *index));
                }
                None if wanted == Choice::Yes && self.implied(step) => found.extend(&step.items),
                None => {}
            }
        }
        found
    }

    /// Everything that will be deleted, each thing once.
    pub fn chosen(&self) -> Vec<usize> {
        let never = self.answered(Choice::Never);
        let mut chosen: Vec<_> = self.goes.iter().copied().chain(self.answered(Choice::Yes)).collect();
        // Keeping a folder also keeps what is in it and what it is in.
        chosen.retain(|index| {
            let item = &self.items[*index];
            !never
                .iter()
                .any(|kept| self.items[*kept].contains(item) || item.contains(&self.items[*kept]))
        });
        outermost(&self.items, &chosen)
    }

    pub fn freed(&self) -> u64 {
        plan::freed(&self.items, &self.chosen(), self.permanent)
    }

    /// What `Y` and `N` write to the config.
    pub fn answers(&self) -> Answers {
        if !self.connected {
            return Answers::default();
        }
        let always = self.steps.iter().filter(|step| step.always);
        let never = self.answered(Choice::Never);
        Answers {
            go: always.map(|step| self.items[step.items[0]].found.task.clone()).collect(),
            keep: never.iter().flat_map(|index| self.items[*index].found.paths.clone()).collect(),
        }
    }

    fn reached(&self) -> bool {
        self.target.is_some_and(|target| self.freed() >= target)
    }

    /// Goes to the first unanswered step after `from`, or to the confirm screen.
    fn go_on(&mut self, from: usize) {
        let next = (from..self.steps.len()).find(|index| !self.implied(&self.steps[*index]));
        match next.filter(|_| !self.reached()) {
            Some(next) => {
                self.at = next;
                self.screen = Screen::Step;
            }
            None => self.screen = Screen::Confirm { at: 0 },
        }
    }

    fn answer(&mut self, choices: Vec<Choice>, always: bool) {
        let step = &mut self.steps[self.at];
        step.answer = Some(choices);
        step.always = always;
        self.trail.push(self.at);
        self.go_on(self.at + 1);
    }

    fn back(&mut self) -> Action {
        if self.marked {
            return Action::Back;
        }
        match self.trail.pop() {
            Some(step) => {
                self.at = step;
                self.steps[step].answer = None;
                self.steps[step].always = false;
                self.screen = Screen::Step;
            }
            None => self.screen = Screen::Summary { at: 0 },
        }
        Action::None
    }

    pub fn show_inside(&mut self, rows: Vec<String>) {
        self.screen = Screen::Inside { rows, at: 0 };
    }

    /// Rows of the list on this screen.
    fn rows(&self) -> usize {
        match &self.screen {
            Screen::Summary { .. } => Group::ALL.len(),
            Screen::Group { items, .. } => items.len(),
            Screen::Inside { rows, .. } => rows.len(),
            Screen::Split { choices, .. } => choices.len(),
            Screen::Confirm { .. } => self.chosen().len(),
            Screen::Step => 0,
        }
    }

    fn scroll(&mut self, key: Key) {
        let last = self.rows().saturating_sub(1);
        let (Screen::Summary { at }
        | Screen::Group { at, .. }
        | Screen::Inside { at, .. }
        | Screen::Split { at, .. }
        | Screen::Confirm { at }) = &mut self.screen
        else {
            return;
        };
        *at = match key {
            Key::Up => at.saturating_sub(1),
            Key::Down => *at + 1,
            Key::PageUp => at.saturating_sub(PAGE),
            Key::PageDown => *at + PAGE,
            _ => *at,
        }
        .min(last);
    }

    pub fn press(&mut self, key: Key) -> Action {
        if self.help {
            self.help = false;
            return if key == Key::Char('q') { Action::Quit } else { Action::None };
        }
        self.note = None;
        match key {
            Key::Char('q') => return Action::Quit,
            Key::Char('?') => self.help = true,
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => self.scroll(key),
            _ => {
                return match self.screen.clone() {
                    Screen::Summary { at } => self.on_summary(key, at),
                    Screen::Group { group, .. } => {
                        if matches!(key, Key::Esc | Key::Enter | Key::Char('b' | 'o')) {
                            self.screen = Screen::Summary { at: group as usize };
                        }
                        Action::None
                    }
                    Screen::Step => self.on_step(key),
                    Screen::Inside { .. } => {
                        if matches!(key, Key::Esc | Key::Enter | Key::Char('b' | 'o')) {
                            self.screen = Screen::Step;
                            return Action::None;
                        }
                        self.on_step(key)
                    }
                    Screen::Split { choices, at } => self.on_split(key, choices, at),
                    Screen::Confirm { .. } => match key {
                        Key::Enter => Action::Delete,
                        Key::Char('b') | Key::Esc => self.back(),
                        _ => Action::None,
                    },
                };
            }
        }
        Action::None
    }

    fn on_summary(&mut self, key: Key, at: usize) -> Action {
        match key {
            Key::Enter => self.go_on(0),
            Key::Char('o') => {
                let group = Group::ALL[at];
                let mut items = in_group(&self.items, group);
                items.sort_by_key(|index| Reverse(self.items[*index].bytes.frees));
                self.screen = Screen::Group { group, items, at: 0 };
            }
            _ => {}
        }
        Action::None
    }

    fn on_step(&mut self, key: Key) -> Action {
        let step = &self.steps[self.at];
        let (many, first) = (step.items.len(), step.items[0]);
        let item = &self.items[first];
        match key {
            Key::Char('y') => self.answer(vec![Choice::Yes; many], false),
            Key::Char('n') => self.answer(vec![Choice::No; many], false),
            Key::Char('Y') if item.found.policy.no_task.is_some() => {
                self.note = Some("No task covers this, so it is always asked. Use y or n.".into());
            }
            Key::Char('Y') => {
                self.answer(vec![Choice::Yes; many], true);
                self.warn_unsaved();
            }
            Key::Char('N') if item.found.paths.is_empty() => {
                let task = item.found.task.clone();
                self.answer(vec![Choice::No; many], false);
                self.note = Some(format!(
                    "That has no path to keep. To never see it, turn the task {task} off."
                ));
            }
            Key::Char('N') => {
                self.answer(vec![Choice::Never; many], false);
                self.warn_unsaved();
            }
            Key::Char('b') => return self.back(),
            Key::Char('s') => {
                self.trail.push(self.at);
                self.screen = Screen::Confirm { at: 0 };
            }
            Key::Char('o') if many > 1 => {
                self.screen = Screen::Split { choices: vec![Choice::No; many], at: 0 };
            }
            Key::Char('o') => return Action::LookInside(first),
            _ => {}
        }
        Action::None
    }

    fn on_split(&mut self, key: Key, mut choices: Vec<Choice>, at: usize) -> Action {
        let choice = match key {
            Key::Char('y') => Choice::Yes,
            Key::Char('n') => Choice::No,
            Key::Char('N') => {
                let index = self.steps[self.at].items[at];
                if self.items[index].found.paths.is_empty() {
                    self.note = Some("That has no path to keep. It counts as no.".into());
                    Choice::No
                } else {
                    Choice::Never
                }
            }
            Key::Enter => {
                self.answer(choices, false);
                return Action::None;
            }
            Key::Esc | Key::Char('b' | 'o') => {
                self.screen = Screen::Step;
                return Action::None;
            }
            _ => return Action::None,
        };
        choices[at] = choice;
        let at = (at + 1).min(choices.len() - 1);
        self.screen = Screen::Split { choices, at };
        Action::None
    }

    fn warn_unsaved(&mut self) {
        if !self.connected {
            self.note = Some("No config is connected, so this only counts for this run.".into());
        }
    }
}

#[cfg(test)]
mod tests;
