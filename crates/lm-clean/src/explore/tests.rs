//! Browsing and marking, without a terminal.

use lm_core::testkit::Sandbox;

use super::*;
use crate::{
    settings::Options,
    testing::{machine, old},
};

/// A home folder with `big/`, `small/` and `file`, all measured.
fn open() -> (Sandbox, Explore) {
    let sandbox = machine(r#""keep": ["~/kept"]"#);
    sandbox.write("home/big/deep/x", &"x".repeat(300_000));
    sandbox.write("home/file", &"x".repeat(100_000));
    old(&sandbox, &["small/x", "kept/x", ".cache/app/x"]);
    let mut explore = Explore::new(sandbox.home());
    measure(&sandbox, &mut explore);
    (sandbox, explore)
}

fn measure(sandbox: &Sandbox, explore: &mut Explore) {
    let measure = Measure::start(&sandbox.ctx(), explore.to_measure());
    while let Ok((path, walked)) = measure.sizes.recv() {
        explore.measured(path, walked);
    }
}

fn names(explore: &Explore) -> Vec<String> {
    let name = |entry: &Entry| entry.path.file_name().unwrap().to_string_lossy().into_owned();
    explore.entries.iter().map(name).collect()
}

fn mark(sandbox: &Sandbox, explore: &mut Explore, name: &str) {
    let ctx = sandbox.ctx();
    let settings = Settings::load(&ctx, Options::default()).unwrap();
    let found = found(&ctx, &sandbox.home().join(name));
    explore.mark(gather(&ctx, &settings, &Walker::new(&ctx), &InUse::look(&ctx), found).unwrap());
}

#[test]
fn lists_the_largest_first() {
    let (_sandbox, explore) = open();
    assert_eq!(names(&explore)[..2], ["big", "file"]);
    assert_eq!((explore.at, explore.to_measure().len()), (0, 0));
}

#[test]
fn opens_folders_and_comes_back_to_the_same_place() {
    let (sandbox, mut explore) = open();
    let small = names(&explore).iter().position(|name| name == "small").unwrap();
    (0..small).for_each(|_| drop(explore.press(Key::Down)));
    let Wish::Open(dir) = explore.press(Key::Enter) else { panic!() };
    assert_eq!(dir, sandbox.home().join("small"));
    explore.open(dir);
    assert_eq!(names(&explore), ["x"]);
    assert_eq!(explore.press(Key::Right), Wish::None, "a file does not open");
    let Wish::Open(dir) = explore.press(Key::Left) else { panic!() };
    explore.open(dir);
    assert_eq!((explore.at, explore.to_measure().len()), (small, 0), "sizes are remembered");
}

#[test]
fn the_cursor_stays_on_its_entry_while_sizes_come_in() {
    let (sandbox, _) = open();
    let mut explore = Explore::new(sandbox.home());
    let small = names(&explore).iter().position(|name| name == "small").unwrap();
    (0..small).for_each(|_| drop(explore.press(Key::Down)));
    measure(&sandbox, &mut explore);
    assert_eq!(names(&explore)[explore.at], "small");
}

#[test]
fn marks_what_may_go_and_refuses_the_rest() {
    let (sandbox, mut explore) = open();
    let big = sandbox.home().join("big");
    assert_eq!(explore.press(Key::Char('d')), Wish::None);
    assert!(explore.note.as_deref().unwrap().starts_with("Nothing is marked"));
    assert_eq!(explore.press(Key::Char(' ')), Wish::Mark(big));
    mark(&sandbox, &mut explore, "big");
    assert_eq!((explore.marked.len(), explore.at), (1, 1));
    for (name, reason) in [(".cache", "protected folder"), ("kept", "clean.keep")] {
        mark(&sandbox, &mut explore, name);
        assert!(explore.note.as_deref().unwrap().contains(reason), "{:?}", explore.note);
    }
    assert_eq!((explore.marked.len(), explore.press(Key::Char('d'))), (1, Wish::Delete));
    explore.press(Key::Up);
    assert_eq!(explore.press(Key::Char(' ')), Wish::None, "a second time takes the mark away");
    assert_eq!(explore.marked.len(), 0);
}

#[test]
fn your_files_go_to_the_trash_and_caches_do_not() {
    let (sandbox, mut explore) = open();
    mark(&sandbox, &mut explore, "big");
    mark(&sandbox, &mut explore, ".cache/app");
    assert_eq!(
        explore.marked.iter().map(|item| item.goes_to_trash(false)).collect::<Vec<_>>(),
        [true, false]
    );
}

#[test]
fn shows_sizes_marks_and_help() {
    let (sandbox, mut explore) = open();
    mark(&sandbox, &mut explore, "big");
    let ctx = sandbox.ctx();
    let text = |page: Page| -> String {
        let lines = std::iter::once(page.head).chain(page.list);
        lines.map(|line| line.to_string() + "\n").collect()
    };
    let shown = text(explore.page(&ctx, 80));
    assert!(shown.starts_with("~ ") && shown.contains("1 item marked"), "{shown}");
    assert!(shown.contains("  x ") && shown.contains("  big/"), "{shown}");
    explore.press(Key::Char('?'));
    assert!(text(explore.page(&ctx, 80)).contains("Mark or unmark"));
    assert_eq!(explore.press(Key::Char('q')), Wish::Quit);
    explore.open(sandbox.home().join("small/none"));
    assert!(text(explore.page(&ctx, 80)).contains("There is nothing here"));
    assert_eq!(explore.press(Key::Enter), Wish::None);
}
