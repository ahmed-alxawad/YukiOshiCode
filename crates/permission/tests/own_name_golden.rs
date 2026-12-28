//! The renaming of ids saved under the old "opencode" names, against the golden cases.

mod common;

use serde::Deserialize;
use yukioshi_permission::own_name;

#[derive(Deserialize)]
struct Case {
    id: String,
    result: String,
}

#[derive(Deserialize)]
struct File {
    cases: Vec<Case>,
}

#[test]
fn own_name_matches_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/own-name.json"));
    let differences: Vec<String> = file
        .cases
        .iter()
        .filter(|case| own_name::current(&case.id).as_ref() != case.result)
        .map(|case| format!("{:?} -> {:?}", case.id, case.result))
        .collect();
    common::assert_no_differences("own-name", file.cases.len(), &differences);
}
