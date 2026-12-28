//! Address classification and the refusal text against the golden cases.

mod common;

use serde::Deserialize;
use yukioshi_permission::private_address;

#[derive(Deserialize)]
struct Case {
    address: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct Refusal {
    action: String,
    resources: Vec<String>,
    text: String,
}

#[derive(Deserialize)]
struct File {
    cases: Vec<Case>,
    refusal: Vec<Refusal>,
}

#[test]
fn private_address_reasons_match_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/private-address.json"));
    let differences: Vec<String> = file
        .cases
        .iter()
        .filter(|case| private_address::private_address_reason(&case.address) != case.reason)
        .map(|case| {
            format!(
                "{:?}: {:?}, TypeScript {:?}",
                case.address,
                private_address::private_address_reason(&case.address),
                case.reason
            )
        })
        .collect();
    common::assert_no_differences("private-address", file.cases.len(), &differences);
    for refusal in &file.refusal {
        let resources: Vec<&str> = refusal.resources.iter().map(String::as_str).collect();
        assert_eq!(private_address::refusal_text(&refusal.action, &resources), refusal.text);
    }
}
