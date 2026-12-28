use lm_core::{Section, cli};
use lm_sync::commands;

#[test]
fn every_command_and_argument_is_explained() {
    let mut app = cli::app(&commands());
    app.build();
    let names: Vec<_> = commands().iter().map(|def| def.name()).collect();
    assert_eq!(names, ["save", "status", "diff", "track", "untrack"]);
    assert!(commands().iter().all(|def| def.section == Section::Sync));
    for name in names {
        let command = app.find_subcommand(&name).unwrap();
        assert!(!command.get_about().unwrap().to_string().contains('\n'));
        assert!(command.get_after_help().unwrap().to_string().contains(&format!("lm {name}")));
        for arg in command.get_arguments() {
            assert!(arg.get_help().is_some(), "{name} {}", arg.get_id());
        }
    }
}
