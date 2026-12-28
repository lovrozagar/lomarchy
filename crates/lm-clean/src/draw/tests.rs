//! Pictures of the screens. They have to fit 80 columns and 24 rows.

use lm_core::config::ComesBack::{Itself, Never, Rebuild};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::{
    decide::Why,
    item::{How, Line as Program},
    review::{Key, Setup},
    testing::{at, item},
};

const COLOR: Theme = Theme { color: true };
const PLAIN: Theme = Theme { color: false };

fn draw(width: u16, height: u16, theme: Theme, shown: Page) -> Terminal<TestBackend> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| page(frame, theme, shown)).unwrap();
    terminal
}

fn picture(shown: Page) -> String {
    draw(80, 24, COLOR, shown).backend().to_string()
}

fn sample() -> Review {
    let mut items = vec![
        item("npm", "npm cache", "~/.npm/_cacache", Itself, 1400, Why::Stale(30, Itself)),
        item("yay", "AUR build folders", "~/.cache/yay/app", Rebuild, 300, Why::Stale(61, Rebuild)),
        item("kept", "Kept", "~/work", Rebuild, 5, Why::Kept("Named in clean.keep".into())),
    ];
    let reason = "In Downloads for over 90 days; these do not come back";
    for (name, mib) in [("example.iso", 1500), ("manual.pdf", 2), ("photos.zip", 700)] {
        let path = format!("~/Downloads/{name}");
        let mut file = item("downloads", "Old downloads", &path, Never, mib, Why::NoTask(reason.into()));
        file.found = file.found.no_task(reason);
        items.push(file);
    }
    let mut snapshots =
        item("snapshots", "Old snapshots", "snapshots of root", Never, 0, Why::GoneForGood);
    snapshots.found.paths.clear();
    snapshots.found.permanent = true;
    snapshots.found.how = How::Run(vec![Program::root(&["snapper", "-c", "root", "cleanup", "number"])]);
    snapshots.bytes.exact = false;
    items.push(snapshots);
    let notes = vec!["docker was not checked: the daemon does not answer".into()];
    let setup = Setup { permanent: false, target: None, connected: true, now: at() };
    Review::new(items, notes, setup)
}

fn after(keys: &[Key]) -> Review {
    let mut review = sample();
    for key in keys {
        review.press(*key);
    }
    review
}

fn shown(keys: &[Key]) -> String {
    picture(review(&after(keys), COLOR, 80))
}

#[test]
fn summary() {
    insta::assert_snapshot!(shown(&[]));
}

#[test]
fn opened_group() {
    insta::assert_snapshot!(shown(&[Key::Down, Key::Char('o')]));
}

#[test]
fn grouped_step() {
    insta::assert_snapshot!(shown(&[Key::Enter]));
}

#[test]
fn split_step() {
    insta::assert_snapshot!(shown(&[Key::Enter, Key::Char('o'), Key::Char('y'), Key::Char('N')]));
}

#[test]
fn step_that_runs_a_program_for_good() {
    insta::assert_snapshot!(shown(&[Key::Enter, Key::Char('y')]));
}

#[test]
fn looking_inside() {
    let mut inside = after(&[Key::Enter]);
    inside.show_inside(vec!["    1.5 GB  example.iso".into(), "    2.0 MB  manual.pdf".into()]);
    insta::assert_snapshot!(picture(review(&inside, COLOR, 80)));
}

#[test]
fn confirm() {
    insta::assert_snapshot!(shown(&[Key::Enter, Key::Char('y'), Key::Char('y')]));
}

#[test]
fn confirm_with_answers_to_save() {
    insta::assert_snapshot!(shown(&[Key::Enter, Key::Char('N'), Key::Char('Y')]));
}

#[test]
fn help() {
    insta::assert_snapshot!(shown(&[Key::Char('?')]));
}

#[test]
fn scanning_with_progress() {
    let progress = Progress { now: "~/.cache/yay/app".into(), done: 12, all: 48, bytes: 3 << 30 };
    insta::assert_snapshot!(picture(scanning(&progress, 80)));
}

fn done() -> Vec<Done> {
    let done = |name: &str, outcome, freed| Done { name: name.into(), outcome, freed };
    vec![
        done("~/.npm/_cacache", Outcome::Deleted, 1400 << 20),
        done("~/Downloads/example.iso", Outcome::Trashed, 0),
        done("~/.cache/yay/app", Outcome::LeftAlone("In use by makepkg".into()), 0),
        done("snapshots of root", Outcome::Failed("sudo was not allowed".into()), 0),
    ]
}

#[test]
fn deleting_with_progress() {
    insta::assert_snapshot!(picture(deleting(&done()[..2], 4, "~/.cache/yay/app", 80)));
}

#[test]
fn result_with_what_failed() {
    insta::assert_snapshot!(picture(result(&done(), 0, 80)));
}

/// Every screen of the review.
fn screens() -> Vec<Review> {
    let next = Key::Char('y');
    let mut all: Vec<_> = [
        &[][..],
        &[Key::Char('?')],
        &[Key::Char('o')],
        &[Key::Enter],
        &[Key::Enter, Key::Char('o')],
        &[Key::Enter, next],
        &[Key::Enter, next, next],
    ]
    .into_iter()
    .map(after)
    .collect();
    all[3].show_inside(vec!["x".repeat(300)]);
    all
}

#[test]
fn the_keys_stay_readable_at_80_by_24() {
    for screen in screens() {
        let shown = review(&screen, PLAIN, 80);
        let last = shown.keys.last().unwrap().1;
        let text = picture(shown);
        assert!(text.lines().last().unwrap().contains(last), "{last}: {text}");
    }
}

#[test]
fn the_bar_fills_like_the_number_of_the_step() {
    assert_eq!(bar(3, 8), "███████░░░░░░░░░░░░");
    assert_eq!((bar(0, 8), bar(8, 8)), ("░".repeat(BAR), "█".repeat(BAR)));
    assert_eq!(bar(0, 0), "█".repeat(BAR), "nothing to do is done");
}

#[test]
fn a_tiny_window_does_not_break_it() {
    for screen in screens() {
        for (width, height) in [(1, 1), (10, 3), (40, 8), (300, 90)] {
            draw(width, height, COLOR, review(&screen, COLOR, width));
        }
    }
    for width in [0, 1, 5] {
        draw(5, 2, COLOR, scanning(&Progress::default(), width));
        draw(5, 2, COLOR, deleting(&done(), 4, "x", width));
        draw(5, 2, COLOR, result(&done(), 0, width));
    }
}

#[test]
fn a_narrow_window_wraps_the_reason() {
    let text = draw(50, 24, COLOR, review(&after(&[Key::Enter]), COLOR, 50)).backend().to_string();
    assert!(text.contains("for over 90") && text.contains("not come back"), "{text}");
}

#[test]
fn no_color_means_no_color() {
    for screen in screens() {
        let terminal = draw(80, 24, PLAIN, review(&screen, PLAIN, 80));
        let cells = terminal.backend().buffer().content();
        assert!(cells.iter().all(|cell| cell.fg == Color::Reset && cell.bg == Color::Reset));
    }
    let terminal = draw(80, 24, COLOR, review(&sample(), COLOR, 80));
    assert!(terminal.backend().buffer().content().iter().any(|cell| cell.fg != Color::Reset));
}

#[test]
fn control_characters_never_reach_the_terminal() {
    assert_eq!(fit("a\u{1b}[31mb\n", 20), "a?[31mb?");
    assert_eq!(fit("abcdefghij", 5), "ab…ij");
    assert_eq!(fit("abc", 0), "…");
}
