//! Every key on every screen, without a terminal.

use lm_core::config::ComesBack::{Itself, Never, Rebuild};

use super::*;
use crate::{
    decide::Why,
    testing::{at, item},
};

fn setup() -> Setup {
    Setup { permanent: false, target: None, connected: true, now: at() }
}

fn asks(task: &str, path: &str, mib: u64) -> Item {
    item(task, task, path, Rebuild, mib, Why::TaskAsks)
}

/// One item that goes, and three questions: `big` (two items), `mid` and `small`.
fn items() -> Vec<Item> {
    vec![
        item("npm", "npm cache", "/x/npm", Itself, 100, Why::Stale(30, Itself)),
        asks("small", "/x/small", 1),
        asks("big", "/x/big1", 40),
        asks("mid", "/x/mid", 10),
        asks("big", "/x/big2", 60),
        item("kept", "Kept", "/x/kept", Rebuild, 500, Why::Kept("Named in clean.keep".into())),
    ]
}

fn review() -> Review {
    Review::new(items(), vec![], setup())
}

fn press(review: &mut Review, keys: &str) -> Action {
    let key = |char| if char == '\n' { Key::Enter } else { Key::Char(char) };
    keys.chars().map(|char| review.press(key(char))).last().unwrap()
}

fn names(review: &Review) -> Vec<&str> {
    review.chosen().iter().map(|index| review.items[*index].name.as_str()).collect()
}

#[test]
fn asks_largest_first_and_groups_what_is_alike() {
    let review = review();
    let steps: Vec<_> = review.steps.iter().map(|step| step.items.clone()).collect();
    assert_eq!(steps, [vec![4, 2], vec![3], vec![1]]);
    assert_eq!((names(&review), review.freed()), (vec!["/x/npm"], 100 << 20));
}

#[test]
fn yes_and_no_lead_to_the_confirm_screen() {
    let mut review = review();
    assert_eq!(press(&mut review, "\n"), Action::None);
    assert_eq!((&review.screen, review.at), (&Screen::Step, 0));
    press(&mut review, "yn");
    assert_eq!((&review.screen, review.at, review.freed()), (&Screen::Step, 2, 200 << 20));
    press(&mut review, "y");
    assert_eq!(review.screen, Screen::Confirm { at: 0 });
    assert_eq!(names(&review), ["/x/npm", "/x/big2", "/x/big1", "/x/small"]);
    assert_eq!(review.answers(), Answers::default(), "plain answers are not saved");
    assert_eq!(press(&mut review, "\n"), Action::Delete);
}

#[test]
fn nothing_before_the_confirm_screen_deletes() {
    let mut all = String::from("yYnNsob? x");
    all.push('\n');
    // Every pair and triple of keys from the summary.
    for first in all.chars() {
        for second in all.chars() {
            for third in all.chars() {
                let mut review = review();
                for key in [first, second, third] {
                    let on_confirm = matches!(review.screen, Screen::Confirm { .. }) && !review.help;
                    let action = press(&mut review, &key.to_string());
                    assert_eq!(action == Action::Delete, on_confirm && key == '\n');
                    if let Action::LookInside(_) = action {
                        review.show_inside(vec!["a".into(), "b".into()]);
                    }
                }
            }
        }
    }
}

#[test]
fn back_undoes_one_answer_at_a_time() {
    let mut review = review();
    press(&mut review, "\nyNy");
    assert!(!review.answers().keep.is_empty());
    press(&mut review, "b");
    assert_eq!((&review.screen, review.at), (&Screen::Step, 2));
    press(&mut review, "b");
    assert_eq!((review.at, review.answers()), (1, Answers::default()));
    press(&mut review, "b");
    assert_eq!((review.at, names(&review)), (0, vec!["/x/npm"]));
    press(&mut review, "b");
    assert_eq!(review.screen, Screen::Summary { at: 0 });
}

#[test]
fn skipping_counts_as_no() {
    let mut review = review();
    press(&mut review, "\nys");
    assert_eq!(review.screen, Screen::Confirm { at: 0 });
    assert_eq!(names(&review), ["/x/npm", "/x/big2", "/x/big1"]);
    press(&mut review, "b");
    assert_eq!((&review.screen, review.at), (&Screen::Step, 1));
}

#[test]
fn an_always_yes_answers_the_other_steps_of_that_task() {
    let mut items = items();
    items.push(item("big", "Other kind", "/x/big3", Rebuild, 2, Why::TaskAsks));
    let mut unclear = asks("big", "/x/big4", 3);
    (unclear.why, unclear.would_go) = (Why::Unclear("odd".into()), false);
    items.push(unclear);
    let mut review = Review::new(items, vec![], setup());
    press(&mut review, "\nY");
    let mut asked = vec![];
    while review.screen == Screen::Step {
        asked.push(review.items[review.steps[review.at].items[0]].name.clone());
        press(&mut review, "n");
    }
    assert_eq!(asked, ["/x/mid", "/x/big4", "/x/small"], "an unclear one is still asked about");
    assert_eq!(names(&review), ["/x/npm", "/x/big2", "/x/big1", "/x/big3"]);
    assert_eq!(review.answers().go, ["big".to_owned()].into());
}

#[test]
fn always_is_refused_where_no_task_could_take_it() {
    let mut large = item("large", "Large", "/x/l", Rebuild, 9, Why::NoTask("Large".into()));
    large.found = large.found.no_task("Large");
    let mut review = Review::new(vec![large], vec![], setup());
    press(&mut review, "\nY");
    assert_eq!(review.screen, Screen::Step);
    assert!(review.note.as_deref().unwrap().contains("always asked"));
    press(&mut review, "N");
    assert_eq!(review.answers().keep, [PathBuf::from("/x/l")]);
}

#[test]
fn never_ask_again_needs_a_path() {
    let mut snapshots = item("snapshots", "Old snapshots", "", Never, 0, Why::GoneForGood);
    snapshots.found.paths.clear();
    let mut review = Review::new(vec![snapshots], vec![], setup());
    press(&mut review, "\nN");
    assert_eq!(review.answers(), Answers::default());
    assert!(review.note.as_deref().unwrap().contains("turn the task snapshots off"));
}

#[test]
fn keeping_a_folder_keeps_what_goes_in_it() {
    let mut items = items();
    items.push(asks("outer", "/x", 900));
    let mut review = Review::new(items, vec![], setup());
    press(&mut review, "\nN");
    assert_eq!(names(&review), Vec::<&str>::new());
}

#[test]
fn a_folder_and_what_is_in_it_count_once() {
    let items =
        vec![item("a", "A", "/x/in", Rebuild, 5, Why::Stale(30, Rebuild)), asks("outer", "/x", 10)];
    let mut review = Review::new(items, vec![], setup());
    press(&mut review, "\ny");
    assert_eq!((names(&review), review.freed()), (vec!["/x"], 10 << 20));
}

#[test]
fn a_group_can_be_answered_one_by_one() {
    let mut review = review();
    press(&mut review, "\noy");
    assert_eq!(review.screen, Screen::Split { choices: vec![Choice::Yes, Choice::No], at: 1 });
    press(&mut review, "N");
    review.press(Key::Up);
    assert_eq!(review.screen, Screen::Split { choices: vec![Choice::Yes, Choice::Never], at: 0 });
    press(&mut review, "\n");
    assert_eq!((&review.screen, review.at), (&Screen::Step, 1));
    assert_eq!(names(&review), ["/x/npm", "/x/big2"]);
    assert_eq!(review.answers().keep, [PathBuf::from("/x/big1")]);
    press(&mut review, "b");
    press(&mut review, "o");
    review.press(Key::Esc);
    assert_eq!((&review.screen, names(&review)), (&Screen::Step, vec!["/x/npm"]));
}

#[test]
fn a_single_item_can_be_looked_into_and_answered_there() {
    let mut review = review();
    press(&mut review, "\nn");
    assert_eq!(press(&mut review, "o"), Action::LookInside(3));
    review.show_inside(vec!["a".into(), "b".into()]);
    review.press(Key::Down);
    review.press(Key::PageDown);
    assert_eq!(review.screen, Screen::Inside { rows: vec!["a".into(), "b".into()], at: 1 });
    review.press(Key::Esc);
    assert_eq!(review.screen, Screen::Step);
    review.show_inside(vec![]);
    press(&mut review, "y");
    assert_eq!((names(&review), review.at), (vec!["/x/npm", "/x/mid"], 2));
}

#[test]
fn a_group_on_the_summary_can_be_opened() {
    let mut review = review();
    review.press(Key::Down);
    review.press(Key::Down);
    review.press(Key::Down);
    press(&mut review, "o");
    assert_eq!(review.screen, Screen::Group { group: Group::Stays, items: vec![5], at: 0 });
    review.press(Key::Esc);
    assert_eq!(review.screen, Screen::Summary { at: 2 });
}

#[test]
fn a_target_takes_the_cheapest_and_stops_when_reached() {
    let items = vec![
        item("yay", "AUR", "/x/yay", Rebuild, 50, Why::Stale(30, Rebuild)),
        item("npm", "npm", "/x/npm", Itself, 100, Why::Stale(30, Itself)),
        item("old", "Old", "/x/old", Never, 900, Why::GoneForGood),
        item("docs", "Docs", "/x/docs", Rebuild, 30, Why::TaskAsks),
        item("pip", "pip", "/x/pip", Itself, 20, Why::TaskAsks),
    ];
    let ask = |mib: u64| {
        let setup = Setup { target: Some(mib << 20), ..setup() };
        Review::new(items.clone(), vec![], setup)
    };
    assert_eq!(names(&ask(100)), ["/x/npm"], "no more than it takes");
    let mut enough = ask(120);
    assert_eq!(names(&enough), ["/x/npm", "/x/yay"]);
    press(&mut enough, "\n");
    assert_eq!(enough.screen, Screen::Confirm { at: 0 }, "nothing left to ask");
    let mut more = ask(170);
    press(&mut more, "\n");
    assert_eq!(more.items[more.steps[more.at].items[0]].name, "/x/pip", "cheapest first");
    press(&mut more, "y");
    assert_eq!(more.screen, Screen::Confirm { at: 0 });
    let mut most = ask(5000);
    press(&mut most, "\nyyy");
    assert_eq!(most.freed(), 200 << 20, "the Trash frees nothing");
}

#[test]
fn without_a_config_answers_only_count_now() {
    let mut review = Review::new(items(), vec![], Setup { connected: false, ..setup() });
    press(&mut review, "\nY");
    assert!(review.note.as_deref().unwrap().contains("No config"));
    assert_eq!(review.answers(), Answers::default());
    assert_eq!(names(&review).len(), 3);
}

#[test]
fn help_and_quit_work_everywhere() {
    for keys in ["", "o", "\n", "\no", "\nno", "\ns"] {
        let mut review = review();
        if !keys.is_empty() && matches!(press(&mut review, keys), Action::LookInside(_)) {
            review.show_inside(vec![]);
        }
        let before = review.screen.clone();
        assert_eq!(press(&mut review, "?"), Action::None);
        assert!(review.help);
        press(&mut review, "y");
        assert_eq!((review.help, &review.screen), (false, &before), "a key only closes the help");
        assert_eq!(press(&mut review, "q"), Action::Quit);
        assert_eq!(press(&mut review, "?q"), Action::Quit);
    }
}

#[test]
fn things_marked_by_hand_only_need_a_confirmation() {
    let mut review = Review::marked(items()[..2].to_vec(), setup());
    assert_eq!((&review.screen, names(&review).len()), (&Screen::Confirm { at: 0 }, 2));
    assert_eq!(press(&mut review, "b"), Action::Back);
    assert_eq!(press(&mut review, "\n"), Action::Delete);
}
