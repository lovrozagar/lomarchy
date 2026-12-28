//! The list with ticks shown when a new config is made.

use std::{
    fs::{File, OpenOptions},
    io::Write,
};

use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use lm_core::{Context, Ctx, Failure, Result};
use ratatui::{
    Frame, Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use crate::scan::{Item, What};

const KEYS: &str = "Up/Down move   Space tick   a all of this group   Enter save   q quit";

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Accept,
    Cancel,
}

struct Picker {
    items: Vec<Item>,
    at: usize,
    /// First line shown.
    top: usize,
}

/// Lets the user change the ticks. None when they quit.
pub fn pick(ctx: &Ctx, items: Vec<Item>) -> Result<Option<Vec<Item>>> {
    if !ctx.ui.has_terminal() {
        return Err(Failure::needs_terminal("a terminal is needed to choose what to keep"));
    }
    let mut picker = Picker { items, at: 0, top: 0 };
    let screen = Screen::open()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(screen.0.try_clone()?))?;
    let outcome = loop {
        terminal.draw(|frame| picker.draw(frame))?;
        if let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
            && let Some(outcome) = picker.key(key)
        {
            break outcome;
        }
    };
    drop(screen);
    Ok((outcome == Outcome::Accept).then_some(picker.items))
}

/// Gives the terminal back in its normal state, whatever happens.
struct Screen(File);

impl Screen {
    fn open() -> Result<Self> {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        enable_raw_mode().context("this terminal cannot show the list")?;
        let mut screen = Self(tty);
        execute!(screen.0, EnterAlternateScreen, cursor::Hide)?;
        Ok(screen)
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = execute!(self.0, LeaveAlternateScreen, cursor::Show);
        let _ = disable_raw_mode();
        let _ = self.0.flush();
    }
}

impl Picker {
    fn key(&mut self, key: KeyEvent) -> Option<Outcome> {
        let last = self.items.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Some(Outcome::Cancel);
            }
            KeyCode::Up | KeyCode::Char('k') => self.at = self.at.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.at = (self.at + 1).min(last),
            KeyCode::PageUp => self.at = self.at.saturating_sub(10),
            KeyCode::PageDown => self.at = (self.at + 10).min(last),
            KeyCode::Home | KeyCode::Char('g') => self.at = 0,
            KeyCode::End | KeyCode::Char('G') => self.at = last,
            KeyCode::Char(' ') => {
                if let Some(item) = self.items.get_mut(self.at) {
                    item.ticked = !item.ticked;
                }
            }
            KeyCode::Char('a') => self.toggle_group(),
            KeyCode::Enter => return Some(Outcome::Accept),
            KeyCode::Esc | KeyCode::Char('q') => return Some(Outcome::Cancel),
            _ => {}
        }
        None
    }

    /// Ticks the whole group, or unticks it when it already is. Credentials are
    /// only ticked one by one.
    fn toggle_group(&mut self) {
        let Some(group) = self.items.get(self.at).map(|item| item.group) else { return };
        let secret = |item: &Item| matches!(item.what, What::Credential(_));
        let mut items: Vec<_> =
            self.items.iter_mut().filter(|item| item.group == group && !secret(item)).collect();
        let ticked = !items.iter().all(|item| item.ticked);
        for item in &mut items {
            item.ticked = ticked;
        }
    }

    /// The lines of the list and the line the cursor is on.
    fn lines(&self) -> (Vec<Line<'_>>, usize) {
        let (mut lines, mut cursor) = (vec![], 0);
        let mut group = None;
        for (index, item) in self.items.iter().enumerate() {
            if group != Some(item.group) {
                if group.is_some() {
                    lines.push(Line::default());
                }
                lines.push(Line::styled(item.group.title(), Modifier::BOLD));
                group = Some(item.group);
            }
            let mark = if item.ticked { "[x]" } else { "[ ]" };
            let here = index == self.at;
            if here {
                cursor = lines.len();
            }
            let style = if here { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
            let mut spans = vec![Span::styled(format!(" {mark} {} ", item.label), style)];
            if !item.note.is_empty() {
                spans.push(Span::styled(format!(" {}", item.note), Modifier::DIM));
            }
            lines.push(Line::from(spans));
        }
        (lines, cursor)
    }

    fn draw(&mut self, frame: &mut Frame) {
        let [head, body, foot] =
            Layout::vertical([Constraint::Length(2), Constraint::Min(1), Constraint::Length(2)])
                .areas(frame.area());
        let title =
            "What this machine has changed from Omarchy's defaults. Ticked items go into your config.";
        frame.render_widget(Paragraph::new(title), head);

        let height = body.height as usize;
        let (lines, cursor) = self.lines();
        // Keep the heading of the first item in view.
        let above = if self.at == 0 { 0 } else { cursor };
        let top = self.top.min(above).max((cursor + 1).saturating_sub(height));
        let shown: Vec<_> = lines.into_iter().skip(top).take(height).collect();
        frame.render_widget(Paragraph::new(shown), body);
        self.top = top;

        let help = match self.items.get(self.at).map(|item| &item.what) {
            Some(What::Credential(_)) => {
                "Not copied even when ticked: you get the command that stores it encrypted."
            }
            _ => "",
        };
        frame.render_widget(
            Paragraph::new(vec![Line::from(help), Line::styled(KEYS, Modifier::DIM)]),
            foot,
        );
    }
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::scan::Group;

    fn picker() -> Picker {
        let item = |group, label: &str, ticked, what| Item {
            group,
            label: label.into(),
            note: String::new(),
            ticked,
            what,
        };
        let mut items = vec![
            item(Group::Config, ".bashrc", true, What::Files(vec![".bashrc".into()])),
            item(Group::Config, ".config/x/token", false, What::Credential(".config/x/token".into())),
        ];
        for index in 0..30 {
            let name = format!("tool{index}");
            items.push(item(Group::Packages, &name, true, What::Package(name.clone())));
        }
        Picker { items, at: 0, top: 0 }
    }

    fn press(picker: &mut Picker, keys: &[KeyCode]) -> Option<Outcome> {
        keys.iter().filter_map(|code| picker.key(KeyEvent::from(*code))).last()
    }

    fn screen(picker: &mut Picker) -> String {
        let mut terminal = Terminal::new(TestBackend::new(90, 14)).unwrap();
        terminal.draw(|frame| picker.draw(frame)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn keys_move_and_tick() {
        let mut picker = picker();
        press(&mut picker, &[KeyCode::Char(' '), KeyCode::Down, KeyCode::Char(' ')]);
        assert!(!picker.items[0].ticked && picker.items[1].ticked);
        press(&mut picker, &[KeyCode::Char('a')]);
        assert!(picker.items[0].ticked && picker.items[1].ticked, "a leaves credentials alone");
        press(&mut picker, &[KeyCode::End, KeyCode::Char('a')]);
        assert!(picker.items[2..].iter().all(|item| !item.ticked));
        assert_eq!(press(&mut picker, &[KeyCode::Down, KeyCode::Enter]), Some(Outcome::Accept));
        assert_eq!(press(&mut picker, &[KeyCode::Char('q')]), Some(Outcome::Cancel));
    }

    #[test]
    fn the_cursor_stays_in_view() {
        let mut picker = picker();
        let first = screen(&mut picker);
        assert!(first.contains("Config files") && first.contains("[x] .bashrc"), "{first}");
        assert!(first.contains("[ ] .config/x/token"), "{first}");
        press(&mut picker, &[KeyCode::End]);
        let last = screen(&mut picker);
        assert!(last.contains("tool29") && !last.contains(".bashrc"), "{last}");
        press(&mut picker, &[KeyCode::Home]);
        assert_eq!(screen(&mut picker), first);
    }

    #[test]
    fn an_empty_list_does_no_harm() {
        let mut picker = Picker { items: vec![], at: 0, top: 0 };
        press(&mut picker, &[KeyCode::Down, KeyCode::Char(' '), KeyCode::Char('a')]);
        screen(&mut picker);
    }
}
