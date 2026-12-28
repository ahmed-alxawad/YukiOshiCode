//! The hard safety blocks against the golden commands and paths.

mod common;

use serde::Deserialize;
use yukioshi_permission::guards;

#[derive(Deserialize)]
struct Case {
    action: String,
    resources: Vec<String>,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct File {
    commands: Vec<Case>,
    paths: Vec<Case>,
    multi: Vec<Case>,
}

fn differences_of(cases: &[Case]) -> Vec<String> {
    let mut differences = Vec::new();
    for case in cases {
        let resources: Vec<&str> = case.resources.iter().map(String::as_str).collect();
        let got = guards::check(&case.action, &resources).map(|verdict| verdict.reason);
        if got != case.reason {
            differences.push(format!(
                "{} {:?}: {got:?}, TypeScript {:?}",
                case.action, case.resources, case.reason
            ));
        }
    }
    differences
}

#[test]
fn guards_match_the_typescript_on_every_golden_command() {
    let file: File = common::load(include_str!("golden/guards.json"));
    common::assert_no_differences(
        "guards commands",
        file.commands.len(),
        &differences_of(&file.commands),
    );
    assert!(file.commands.len() >= 1_000);
}

#[test]
fn guards_match_the_typescript_on_every_golden_path() {
    let file: File = common::load(include_str!("golden/guards.json"));
    common::assert_no_differences("guards paths", file.paths.len(), &differences_of(&file.paths));
    common::assert_no_differences("guards multi", file.multi.len(), &differences_of(&file.multi));
    assert!(file.paths.len() >= 500);
}
