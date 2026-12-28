//! Argument rules of MCP calls against the golden cases.

mod common;

use serde::Deserialize;
use serde_json::Value;
use yukioshi_permission::mcp_parameters;
use yukioshi_permission::{Effect, Policy};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EffectCase {
    platform: String,
    policy: Policy,
    action: String,
    metadata: Value,
    result: Option<String>,
}

#[derive(Deserialize)]
struct ParseCase {
    resource: String,
    result: Option<ParsedName>,
}

#[derive(Deserialize)]
struct ParsedName {
    name: String,
    pattern: String,
}

#[derive(Deserialize)]
struct File {
    effects: Vec<EffectCase>,
    parse: Vec<ParseCase>,
}

#[test]
fn mcp_effects_match_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/mcp-parameters.json"));
    let mut differences = Vec::new();
    for case in &file.effects {
        let platform = common::platform(&case.platform);
        let got =
            mcp_parameters::effect(&case.policy, &case.action, case.metadata.as_object(), platform);
        let got_text = got.map(Effect::as_str);
        if got_text != case.result.as_deref() {
            differences.push(format!(
                "{} {:?}: {got_text:?}, TypeScript {:?}",
                case.platform, case.action, case.result
            ));
        }
    }
    common::assert_no_differences("mcp-parameters", file.effects.len(), &differences);
}

#[test]
fn mcp_parse_matches_the_typescript_on_every_golden_case() {
    let file: File = common::load(include_str!("golden/mcp-parameters.json"));
    for case in &file.parse {
        let got = mcp_parameters::parse(&case.resource);
        let expected =
            case.result.as_ref().map(|parsed| (parsed.name.as_str(), parsed.pattern.as_str()));
        assert_eq!(got, expected, "parse of {:?}", case.resource);
    }
}
