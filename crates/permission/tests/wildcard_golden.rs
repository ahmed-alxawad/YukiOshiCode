//! The glob matching against the golden cases of `Wildcard.match`.

mod common;

use serde::Deserialize;
use yukioshi_permission::wildcard;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    platform: String,
    input: String,
    pattern: String,
    ignore_case: Option<bool>,
    result: bool,
}

#[derive(Deserialize)]
struct File {
    cases: Vec<Case>,
}

#[test]
fn wildcard_matches_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/wildcard.json"));
    let mut differences = Vec::new();
    for case in &file.cases {
        let platform = common::platform(&case.platform);
        let got = match case.ignore_case {
            Some(ignore_case) => wildcard::matches(&case.input, &case.pattern, ignore_case),
            None => wildcard::matches_on(platform, &case.input, &case.pattern),
        };
        if got != case.result {
            differences.push(format!(
                "{:?} {:?} {:?} ({}): expected {}",
                case.input, case.pattern, case.ignore_case, case.platform, case.result
            ));
        }
    }
    common::assert_no_differences("wildcard", file.cases.len(), &differences);
    assert!(file.cases.len() >= 20_000, "the golden file must hold the full set of cases");
}
