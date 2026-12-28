//! What each screen looks like.

use std::time::SystemTime;

use lm_core::Size;
use ratatui::{
    Frame,
    layout::{Constraint, Layout},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::{
    decide::{Group, count, days_since},
    delete::{Done, Outcome},
    item::Item,
    plan,
    review::{Choice, Review, Screen},
    scan::Progress,
};

const BAR: usize = 19;

/// Colors, or none.
#[derive(Clone, Copy)]
pub struct Theme {
    pub color: bool,
}

impl Theme {
    fn paint(self, color: Color) -> Style {
        if self.color { Style::new().fg(color) } else { Style::new() }
    }

    fn choice(self, choice: Choice) -> Span<'static> {
        match choice {
            Choice::Yes => Span::styled("yes  ", self.paint(Color::Red)),
            Choice::No => Span::raw("no   "),
            Choice::Never => Span::styled("never", self.paint(Color::Green)),
        }
    }
}

/// One screen: a heading, lines that scroll to `focus`, and the keys.
#[derive(Default)]
pub struct Page {
    pub head: Line<'static>,
    /// Stays above the list.
    pub top: Vec<Line<'static>>,
    pub list: Vec<Line<'static>>,
    pub focus: Option<usize>,
    pub note: Option<String>,
    pub keys: &'static [(&'static str, &'static str)],
    pub ask: Option<&'static str>,
}

/// The text cut in the middle, so the end of a path stays readable.
pub fn fit(text: &str, width: usize) -> String {
    let chars: Vec<char> = text.chars().map(|c| if c.is_control() { '?' } else { c }).collect();
    if chars.len() <= width {
        return chars.into_iter().collect();
    }
    let keep = width.saturating_sub(1);
    let (start, end) = (keep / 2, keep - keep / 2);
    chars[..start].iter().chain(&['…']).chain(&chars[chars.len() - end..]).collect()
}

/// `left` and `right` at both edges.
fn edges(left: &str, right: &str, width: usize) -> String {
    let room = width.saturating_sub(right.chars().count() + 2);
    format!("{:<room$}  {right}", fit(left, room))
}

pub fn bar(done: usize, all: usize) -> String {
    let full = (done * BAR).checked_div(all).unwrap_or(BAR).min(BAR);
    format!("{}{}", "█".repeat(full), "░".repeat(BAR - full))
}

pub fn page(frame: &mut Frame<'_>, theme: Theme, page: Page) {
    let area = frame.area();
    let width = usize::from(area.width);
    let note = u16::from(page.note.is_some()) * 2;
    // A narrow window needs the text wrapped by hand to know its height.
    let top: Vec<Line<'static>> = page.top.into_iter().flat_map(|line| wrap(line, width)).collect();
    let rows = [
        Constraint::Length(2),
        Constraint::Length(top.len() as u16),
        Constraint::Min(0),
        Constraint::Length(note),
        Constraint::Length(1),
    ];
    let [head, above, list, said, keys] = Layout::vertical(rows).areas(area);
    frame.render_widget(Paragraph::new(page.head.bold()), head);
    frame.render_widget(Paragraph::new(top), above);

    let height = usize::from(list.height);
    let last = page.list.len().saturating_sub(height);
    let from = page.focus.unwrap_or(0).saturating_sub(height / 2).min(last);
    let mut lines = page.list;
    if let Some(line) = page.focus.and_then(|focus| lines.get_mut(focus)) {
        *line = std::mem::take(line).reversed();
    }
    let lines: Vec<_> = lines.into_iter().skip(from).take(height).collect();
    frame.render_widget(Paragraph::new(lines), list);

    if let Some(note) = page.note {
        let note = Line::styled(
            format!("  {}", fit(&note, width.saturating_sub(2))),
            theme.paint(Color::Yellow),
        );
        frame.render_widget(Paragraph::new(vec![Line::default(), note]), said);
    }
    let mut line = vec![Span::raw(page.ask.map_or("  ".into(), |ask| format!("  {ask}  "))).bold()];
    for (key, does) in page.keys {
        line.push(Span::styled(*key, theme.paint(Color::Cyan)).bold());
        line.push(Span::raw(format!(" {does}   ")));
    }
    frame.render_widget(Paragraph::new(Line::from(line)), keys);
}

/// Breaks a line at spaces and indents what follows below the text column.
fn wrap(line: Line<'static>, width: usize) -> Vec<Line<'static>> {
    const INDENT: usize = 14;
    if line.width() <= width || width <= INDENT + 10 {
        return vec![line];
    }
    let text: String = line.spans.iter().map(|span| span.content.as_ref()).collect();
    let style = line.spans.last().map(|span| span.style).unwrap_or_default();
    let mut rows = vec![String::new()];
    for word in text.split_inclusive(' ') {
        let row = rows.last().map_or(0, |row| row.chars().count());
        if row + word.trim_end().chars().count() > width && row > INDENT {
            rows.push(" ".repeat(INDENT));
        }
        if let Some(row) = rows.last_mut() {
            row.push_str(word);
        }
    }
    rows.into_iter().map(|row| Line::styled(row, style)).collect()
}

fn row(item: &Item, reason: &str, width: usize) -> String {
    let size = item.bytes.text();
    let room = width.saturating_sub(18);
    let reason = fit(reason, room / 2);
    let name = fit(&item.name, room.saturating_sub(reason.chars().count() + 2));
    let gap = room.saturating_sub(reason.chars().count());
    format!("  {size:>14}  {name:<gap$}{reason}")
}

pub fn scanning(progress: &Progress, width: u16) -> Page {
    let width = usize::from(width);
    let mut top = vec![Line::raw(format!("  {}", fit(&progress.now, width.saturating_sub(4))))];
    if progress.all > 0 {
        let text = format!("{} of {}, {} so far", progress.done, progress.all, Size(progress.bytes));
        top.push(Line::raw(format!("  {}  {text}", bar(progress.done, progress.all))));
    }
    Page { head: Line::raw("Looking for what can go"), top, keys: &[("q", "stop")], ..Page::default() }
}

/// "143 days ago", or the range of several items.
fn last_used(items: &[Item], which: &[usize], now: SystemTime) -> String {
    let days =
        |index: &usize| items[*index].facts.last_use.as_ref().ok().map(|time| days_since(*time, now));
    let Some(days) = which.iter().map(days).collect::<Option<Vec<_>>>() else {
        return "Not known".into();
    };
    match (days.iter().min(), days.iter().max()) {
        (Some(0), Some(0)) => "In the last day".into(),
        (Some(first), Some(last)) if first == last => format!("{} ago", count(*first, "day")),
        (Some(first), Some(last)) => format!("{first} to {last} days ago"),
        _ => "Not known".into(),
    }
}

fn if_deleted(items: &[Item], which: &[usize], permanent: bool) -> String {
    let shared: u64 = which.iter().map(|index| items[*index].bytes.shared).sum();
    let text = items[which[0]].if_deleted(permanent);
    if shared == 0 { text } else { format!("{text}; {} more stays, used elsewhere", Size(shared)) }
}

pub fn review(review: &Review, theme: Theme, width: u16) -> Page {
    if review.help {
        return help();
    }
    let width = usize::from(width);
    let mut page = match &review.screen {
        Screen::Summary { at } => summary(review, *at, width),
        Screen::Group { group, items, at } => Page {
            head: Line::raw(format!("{}, {}", group.title(), count(items.len() as u64, "item"))),
            list: items
                .iter()
                .map(|index| {
                    Line::raw(row(&review.items[*index], &review.items[*index].why.text(), width))
                })
                .collect(),
            focus: Some(*at),
            // The list has no room for a long reason.
            note: items.get(*at).map(|index| review.items[*index].why.text()),
            keys: &[("Up Down", "scroll"), ("Esc", "back"), ("?", "help"), ("q", "quit")],
            ..Page::default()
        },
        Screen::Step => step(review, width),
        Screen::Inside { rows, at } => Page {
            head: Line::raw(fit(&plan::names(&review.items, &review.steps[review.at].items), width)),
            list: rows
                .iter()
                .map(|row| Line::raw(format!("  {}", fit(row, width.saturating_sub(2)))))
                .collect(),
            focus: Some(*at),
            keys: &[("y", "yes"), ("n", "no"), ("Up Down", "scroll"), ("Esc", "back"), ("?", "more")],
            ask: Some("Delete?"),
            ..Page::default()
        },
        Screen::Split { choices, at } => split(review, theme, choices, *at, width),
        Screen::Confirm { at } => confirm(review, *at, width),
    };
    page.note = page.note.or_else(|| review.note.clone());
    page
}

fn summary(review: &Review, at: usize, width: usize) -> Page {
    let row = |group: Group| {
        let which = crate::report::in_group(&review.items, group);
        let what = match group {
            Group::Goes => "safe to delete".into(),
            Group::YourCall => format!("asked in {}", count(review.steps.len() as u64, "step")),
            Group::Stays => "never deleted".into(),
        };
        let size = plan::size(&review.items, &which).text();
        let items = count(which.len() as u64, "item");
        Line::raw(format!("  {:<10} {size:>14}   {items:<12} {what}  ", group.title()))
    };
    let mut list: Vec<_> = Group::ALL.into_iter().map(row).collect();
    if let Some(target) = review.target {
        list.push(Line::default());
        list.push(Line::raw(format!(
            "  Target {}: {} of the safe items are taken, which free {}",
            Size(target),
            review.goes.len(),
            Size(review.freed())
        )));
    }
    if !review.notes.is_empty() {
        list.push(Line::default());
        list.extend(
            review
                .notes
                .iter()
                .map(|note| Line::raw(format!("  {}", fit(note, width.saturating_sub(4))))),
        );
    }
    let keys: &[_] = match review.steps.is_empty() {
        true => {
            &[("Enter", "go on"), ("o", "open"), ("Up Down", "choose"), ("?", "help"), ("q", "quit")]
        }
        false => {
            &[("Enter", "review"), ("o", "open"), ("Up Down", "choose"), ("?", "help"), ("q", "quit")]
        }
    };
    Page { head: Line::raw("Summary"), list, focus: Some(at), keys, ..Page::default() }
}

fn step_head(review: &Review) -> Line<'static> {
    let (at, all) = (review.at + 1, review.steps.len());
    Line::raw(format!(
        "Review  {at} of {all}   {}   Freeing {} so far",
        bar(at, all),
        Size(review.freed())
    ))
}

fn step(review: &Review, width: usize) -> Page {
    let which = &review.steps[review.at].items;
    let items = &review.items;
    let first = &items[which[0]];
    let inner = width.min(76).saturating_sub(4);
    let size = plan::size(items, which).text();
    let trash = first.goes_to_trash(review.permanent);
    let mut top = vec![
        Line::raw(format!("  {}", edges(&plan::heading(items, which), &size, inner))).bold(),
        Line::raw(format!("  {}", fit(&plan::names(items, which), width.saturating_sub(4)))),
        Line::default(),
        Line::raw(format!("  Last used   {}", last_used(items, which, review.now))),
        Line::raw(format!("  Why asked   {}", first.why.text())),
        Line::raw(format!("  If deleted  {}", if_deleted(items, which, review.permanent))),
    ];
    if let crate::item::How::Run(lines) = &first.found.how {
        let more = if which.len() > 1 { " and so on" } else { "" };
        top.extend(lines.iter().map(|line| Line::raw(format!("  Runs        {}{more}", line.shown()))));
    }
    Page {
        head: step_head(review),
        top,
        ask: Some(if trash { "Delete?" } else { "Delete for good?" }),
        keys: &[("y", "yes"), ("n", "no"), ("b", "back"), ("o", "open"), ("?", "more")],
        ..Page::default()
    }
}

fn split(review: &Review, theme: Theme, choices: &[Choice], at: usize, width: usize) -> Page {
    let which = &review.steps[review.at].items;
    let line = |(index, choice): (&usize, &Choice)| {
        let item = &review.items[*index];
        let days = last_used(&review.items, &[*index], review.now);
        Line::from(vec![
            Span::raw("  "),
            theme.choice(*choice),
            Span::raw(row(item, &days, width.saturating_sub(7))),
        ])
    };
    Page {
        head: step_head(review),
        top: vec![Line::raw(format!("  {}", plan::heading(&review.items, which))), Line::default()],
        list: which.iter().zip(choices).map(line).collect(),
        focus: Some(at),
        keys: &[
            ("y", "yes"),
            ("n", "no"),
            ("N", "never"),
            ("Enter", "done"),
            ("Esc", "back"),
            ("?", "more"),
        ],
        ..Page::default()
    }
}

fn confirm(review: &Review, at: usize, width: usize) -> Page {
    let chosen = review.chosen();
    let trash =
        chosen.iter().filter(|index| review.items[**index].goes_to_trash(review.permanent)).count();
    let gone = chosen.len() - trash;
    let mut top = vec![];
    if gone > 0 {
        let text = format!(
            "  {} deleted for good, which frees {}",
            count(gone as u64, "item"),
            Size(review.freed())
        );
        top.push(Line::raw(text));
    }
    if trash > 0 {
        let text =
            format!("  {} moved to the Trash, which frees nothing yet", count(trash as u64, "item"));
        top.push(Line::raw(text));
    }
    if chosen.is_empty() {
        top.push(Line::raw("  Nothing is chosen, so nothing will be deleted"));
    }
    let answers = review.answers();
    if !answers.go.is_empty() {
        let tasks = answers.go.iter().cloned().collect::<Vec<_>>().join(", ");
        top.push(Line::raw(format!("  Not asked again, saved in your config: {tasks}")));
    }
    if !answers.keep.is_empty() {
        let paths = count(answers.keep.len() as u64, "path");
        top.push(Line::raw(format!("  Kept from now on, saved in your config: {paths}")));
    }
    top.push(Line::default());
    let line = |index: &usize| {
        let item = &review.items[*index];
        let what =
            if item.goes_to_trash(review.permanent) { "to the Trash" } else { "deleted for good" };
        Line::raw(row(item, what, width))
    };
    Page {
        head: Line::raw("Confirm"),
        top,
        list: chosen.iter().map(line).collect(),
        focus: (!chosen.is_empty()).then_some(at),
        keys: match (chosen.is_empty(), answers == Default::default()) {
            (true, true) => &[("Enter", "finish"), ("b", "back"), ("q", "quit")],
            (true, false) => &[("Enter", "save"), ("b", "back"), ("q", "quit")],
            _ => &[
                ("Enter", "delete"),
                ("b", "back"),
                ("Up Down", "scroll"),
                ("q", "quit, delete nothing"),
            ],
        },
        ..Page::default()
    }
}

fn help() -> Page {
    let rows = [
        ("y  n", "Delete it, or leave it this time"),
        ("b", "Back one step, to change an answer"),
        ("o", "Show what is inside, or answer a group one by one"),
        ("Y", "Yes, and stop asking for this task"),
        ("N", "No, and never ask about it again"),
        ("s", "Skip the remaining steps, which counts as no"),
        ("Enter", "Start the review; on the confirm screen: delete"),
        ("Up Down", "Move in a list"),
        ("Esc", "Leave a list"),
        ("q", "Quit without deleting anything"),
    ];
    let mut list: Vec<_> =
        rows.iter().map(|(key, does)| Line::raw(format!("  {key:<9} {does}"))).collect();
    list.push(Line::default());
    list.push(Line::raw("  Nothing is deleted before the confirm screen."));
    Page {
        head: Line::raw("Help"),
        list,
        keys: &[("any key", "back"), ("q", "quit")],
        ..Page::default()
    }
}

pub fn deleting(done: &[Done], all: usize, now: &str, width: u16) -> Page {
    let freed = done.iter().map(|done| done.freed).sum();
    Page {
        head: Line::raw("Deleting"),
        top: vec![
            Line::raw(format!(
                "  {}  {} of {all}, {} freed",
                bar(done.len(), all),
                done.len(),
                Size(freed)
            )),
            Line::default(),
            Line::raw(format!("  {}", fit(now, usize::from(width).saturating_sub(4)))),
        ],
        keys: &[("q", "stop after this one")],
        ..Page::default()
    }
}

pub fn result(done: &[Done], at: usize, width: u16) -> Page {
    let which = |pick: fn(&Outcome) -> bool| done.iter().filter(move |done| pick(&done.outcome));
    let number = |pick| which(pick).count() as u64;
    let freed: u64 = done.iter().map(|done| done.freed).sum();
    let mut top = vec![Line::raw(format!("  {} freed", Size(freed))).bold()];
    let deleted = number(|outcome| *outcome == Outcome::Deleted);
    let trashed = number(|outcome| *outcome == Outcome::Trashed);
    if deleted > 0 {
        top.push(Line::raw(format!("  {} deleted", count(deleted, "item"))));
    }
    if trashed > 0 {
        let text =
            format!("  {} moved to the Trash; empty it to free the space", count(trashed, "item"));
        top.push(Line::raw(text));
    }
    let mut list = vec![];
    for done in done {
        let (word, reason) = match &done.outcome {
            Outcome::Failed(reason) => ("Failed", reason),
            Outcome::LeftAlone(reason) => ("Left alone", reason),
            _ => continue,
        };
        let text = format!("  {word}: {}: {reason}", done.name);
        list.extend(wrap(Line::raw(text), usize::from(width)));
    }
    if !list.is_empty() {
        top.push(Line::default());
    }
    let focus = (!list.is_empty()).then(|| at.min(list.len() - 1));
    let keys = &[("Enter", "close")];
    Page { head: Line::raw("Result"), top, list, focus, keys, ..Page::default() }
}

#[cfg(test)]
mod tests;
