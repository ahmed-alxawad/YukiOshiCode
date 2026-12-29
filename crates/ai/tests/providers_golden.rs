//! Checks the providers against what the TypeScript package builds for the same settings, environment
//! and definition (`tests/golden/make-providers.ts`): the model JSON, the URL and the credential header.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use yukioshi_ai::error::AiError;
use yukioshi_ai::http::client::{Auth, build_url};
use yukioshi_ai::providers::anthropic;
use yukioshi_ai::providers::google;
use yukioshi_ai::providers::openai::{self, OpenAiSettings};
use yukioshi_ai::providers::openai_compatible;
use yukioshi_ai::providers::route::{Provider, Route};
use yukioshi_ai::providers::settings::{Definition, HostedSettings, Settings};
use yukioshi_ai::types::{HttpOptions, JsonObject};

const GOLDEN: &str = include_str!("golden/providers.json");
const KEY_MARK: &str = "<key>";

fn object(value: &Value) -> JsonObject {
    value.as_object().cloned().unwrap_or_default()
}

fn build(case: &Value) -> Result<Provider, AiError> {
    let settings = object(&case["settings"]);
    match case["provider"].as_str().unwrap_or_default() {
        "anthropic" => Ok(anthropic::anthropic(Settings::from_object(&settings)?)),
        "anthropic-compatible" => {
            Ok(anthropic::anthropic_compatible(HostedSettings::from_object(&settings)?))
        }
        "openai" => Ok(openai::openai(OpenAiSettings::from_object(&settings)?)),
        "openai-compatible" => {
            Ok(openai_compatible::openai_compatible(HostedSettings::from_object(&settings)?))
        }
        _ => Ok(google::google(Settings::from_object(&settings)?)),
    }
}

/// The secrets a case may use: its key or token and every environment value.
fn secrets(case: &Value) -> BTreeSet<String> {
    let settings = object(&case["settings"]);
    let from_settings = ["apiKey", "authToken"]
        .iter()
        .filter_map(|name| settings.get(*name).and_then(Value::as_str).map(str::to_owned));
    let from_env = object(&case["env"])
        .values()
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect::<Vec<_>>();
    from_settings.chain(from_env).filter(|value| !value.is_empty()).collect()
}

fn expected_error(case: &Value, error: &AiError) -> Result<(), String> {
    let tag = case["error"]["tag"].as_str().or(case["output"]["auth"]["error"]["tag"].as_str());
    let message =
        case["error"]["message"].as_str().or(case["output"]["auth"]["error"]["message"].as_str());
    if tag != Some(error.kind.tag()) || message != Some(error.message.as_str()) {
        return Err(format!(
            "error {} {:?} differs from {:?} {:?}",
            error.kind.tag(),
            error.message,
            tag,
            message
        ));
    }
    Ok(())
}

/// The credential header a request sends, with the key shown as a marker.
fn masked_headers(
    auth: &Auth,
    secrets: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>, String> {
    match auth {
        Auth::None => Ok(BTreeMap::new()),
        Auth::Key { header, prefix, key } => {
            if !secrets.contains(key.expose()) {
                return Err(format!("{header} carries a value that is no secret of the case"));
            }
            let text = format!("{prefix}{}", key.expose()).replace(key.expose(), KEY_MARK);
            Ok(BTreeMap::from([(header.clone(), text)]))
        }
    }
}

fn check_auth(case: &Value, route: &Route, env: &BTreeMap<String, String>) -> Result<(), String> {
    let lookup = |name: &str| env.get(name).cloned();
    let expected = &case["output"]["auth"];
    match (route.auth(&lookup), expected.get("error")) {
        (Err(error), _) => {
            expected_error(&serde_json::json!({ "output": { "auth": expected } }), &error)
        }
        (Ok(auth), None) => {
            let actual = masked_headers(&auth, &secrets(case))?;
            let wanted: BTreeMap<String, String> = object(&expected["headers"])
                .into_iter()
                .map(|(name, value)| (name, value.as_str().unwrap_or_default().to_owned()))
                .collect();
            if actual != wanted {
                return Err(format!("headers {actual:?} differ from {wanted:?}"));
            }
            Ok(())
        }
        (Ok(_), Some(_)) => Err("an authentication error was expected".to_owned()),
    }
}

fn check_model(case: &Value, route: &Route) -> Result<(), String> {
    let expected = &case["output"]["model"];
    if route.json() != expected {
        return Err(format!("model JSON differs:\n  rust {}\n  ts   {}", route.json(), expected));
    }
    let model = route.model().map_err(|error| format!("model does not load: {error}"))?;
    let url =
        build_url(&model, &HttpOptions::default()).map_err(|error| format!("url: {error}"))?;
    if case["output"]["url"].as_str() != Some(url.as_str()) {
        return Err(format!("url {url} differs from {}", case["output"]["url"]));
    }
    Ok(())
}

fn check(case: &Value) -> Result<(), String> {
    let env: BTreeMap<String, String> = object(&case["env"])
        .into_iter()
        .map(|(name, value)| (name, value.as_str().unwrap_or_default().to_owned()))
        .collect();
    let provider = build(case).map_err(|error| format!("settings do not load: {error}"))?;
    let model = case["model"].as_str().unwrap_or_default();
    let definition = case.get("definition").and_then(Value::as_object).map(Definition::from_object);
    let built = match &definition {
        Some(definition) => provider.model_as(model, definition),
        None => provider.model(model),
    };
    match (built, case.get("error")) {
        (Err(error), Some(_)) => expected_error(case, &error),
        (Ok(_), Some(_)) => Err("a model error was expected".to_owned()),
        (Err(error), None) => Err(format!("unexpected model error {error}")),
        (Ok(route), None) => {
            check_model(case, &route).and_then(|()| check_auth(case, &route, &env))
        }
    }
}

#[test]
fn providers_match_the_typescript_golden() {
    let golden: Value = serde_json::from_str(GOLDEN).expect("golden file loads");
    let cases = golden["cases"].as_array().expect("golden has cases");
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|case| check(case).err().map(|why| format!("{}: {why}", case["name"])))
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
    assert_eq!(cases.len(), 35, "the golden file holds the expected cases");
}
