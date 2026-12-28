//! The shell command reader and the hidden-command check against the golden cases.

mod common;

use serde::Deserialize;
use yukioshi_permission::shell_words::{self, Command, Variables};
use yukioshi_permission::unreadable_command;

#[derive(Deserialize)]
struct Hidden {
    command: String,
    hidden: bool,
}

#[derive(Deserialize)]
struct HiddenFile {
    cases: Vec<Hidden>,
}

#[derive(Deserialize)]
struct Vars {
    home: String,
    cwd: String,
}

#[derive(Deserialize)]
struct Words {
    source: String,
    variables: Vars,
    commands: Vec<Command>,
    #[serde(rename = "hiddenVariables")]
    hidden_variables: Vec<Command>,
}

#[derive(Deserialize)]
struct WordsFile {
    cases: Vec<Words>,
}

#[test]
fn hidden_commands_match_the_typescript_on_every_golden_case() {
    let file: HiddenFile = common::load(include_str!("golden/unreadable-command.json"));
    let differences: Vec<String> = file
        .cases
        .iter()
        .filter(|case| unreadable_command::hidden_command(&case.command) != case.hidden)
        .map(|case| format!("{:?}: TypeScript says hidden is {}", case.command, case.hidden))
        .collect();
    common::assert_no_differences("unreadable-command", file.cases.len(), &differences);
    assert!(file.cases.len() >= 700);
}

#[test]
fn shell_words_match_the_typescript_on_every_golden_case() {
    let file: WordsFile = common::load(include_str!("golden/shell-words.json"));
    let mut differences = Vec::new();
    for case in &file.cases {
        let wide = Variables { home: &case.variables.home, cwd: &case.variables.cwd };
        if shell_words::parse(&case.source, wide) != case.commands {
            differences.push(format!("{:?}: words differ with the wide variables", case.source));
        }
        let plain = Variables { home: "~", cwd: "." };
        if shell_words::parse(&case.source, plain) != case.hidden_variables {
            differences
                .push(format!("{:?}: words differ with the hidden-check variables", case.source));
        }
    }
    common::assert_no_differences("shell-words", file.cases.len(), &differences);
}
