//! Settings that the documented environment variables set. The user chose them in their own environment, so they
//! layer above the files. A variable that is unset, or not "1" or "true", changes nothing. Messages never contain a
//! variable's value, because it may be a secret.

use serde_json::{Map, Value};

use crate::paths::Env;

/// The config document the variables give, and the problems found in them.
#[derive(Debug, Default, PartialEq)]
pub struct Result {
    pub config: Map<String, Value>,
    pub errors: Vec<String>,
}

/// Every variable that `from_environment` reads.
pub const VARIABLES: &[&str] = &[
    "YUKIOSHI_DISABLE_SHARE",
    "YUKIOSHI_DISABLE_AUTOCOMPACT",
    "YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS",
    "YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS",
    "YUKIOSHI_WEBSEARCH_PROVIDER",
    "YUKIOSHI_ENABLE_EXA",
    "YUKIOSHI_EXPERIMENTAL_EXA",
    "YUKIOSHI_ENABLE_PARALLEL",
    "YUKIOSHI_EXPERIMENTAL_PARALLEL",
    "YUKIOSHI_EXPERIMENTAL",
    "YUKIOSHI_BACKGROUND_SHELL",
    "YUKIOSHI_PERMISSION",
];

const SEARCH_PROVIDERS: &[&str] =
    &["exa", "firecrawl", "parallel", "perplexity", "random", "tavily", "tinyfish"];

fn on(env: &Env, name: &str) -> bool {
    env.get(name).is_some_and(|value| matches!(value.trim().to_lowercase().as_str(), "1" | "true"))
}

/// Maps the documented variables to the settings they name.
pub fn from_environment(env: &Env) -> Result {
    let mut config = Map::new();
    let mut errors = Vec::new();
    if on(env, "YUKIOSHI_DISABLE_SHARE") {
        config.insert("share".into(), Value::String("disabled".into()));
    }
    if on(env, "YUKIOSHI_DISABLE_AUTOCOMPACT") {
        config.insert("compaction".into(), serde_json::json!({ "auto": false }));
    }
    let mut subagents = Map::new();
    if on(env, "YUKIOSHI_EXPERIMENTAL_PARALLEL_TASKS") {
        subagents.insert("parallel".into(), Value::Bool(true));
    }
    if on(env, "YUKIOSHI_EXPERIMENTAL_BACKGROUND_SUBAGENTS") {
        subagents.insert("background".into(), Value::Bool(true));
    }
    if !subagents.is_empty() {
        config.insert("subagents".into(), Value::Object(subagents));
    }
    if let Some(provider) = web_search_provider(env) {
        config.insert("websearch".into(), serde_json::json!({ "provider": provider }));
    }
    if on(env, "YUKIOSHI_BACKGROUND_SHELL") {
        config.insert("background_shell".into(), serde_json::json!({ "enabled": true }));
    }
    permission(env, &mut config, &mut errors);
    Result { config, errors }
}

/// The named provider wins; otherwise the Exa or Parallel switches choose one. Off when none is set.
fn web_search_provider(env: &Env) -> Option<String> {
    let named = env.get("YUKIOSHI_WEBSEARCH_PROVIDER").map(|value| value.trim().to_lowercase());
    if let Some(name) = named.filter(|name| SEARCH_PROVIDERS.contains(&name.as_str())) {
        return Some(name);
    }
    let exa = on(env, "YUKIOSHI_ENABLE_EXA")
        || on(env, "YUKIOSHI_EXPERIMENTAL_EXA")
        || on(env, "YUKIOSHI_EXPERIMENTAL");
    let parallel = on(env, "YUKIOSHI_ENABLE_PARALLEL")
        || on(env, "YUKIOSHI_EXPERIMENTAL_PARALLEL")
        || on(env, "YUKIOSHI_EXPERIMENTAL");
    if exa {
        Some("exa".into())
    } else if parallel {
        Some("parallel".into())
    } else {
        None
    }
}

/// YUKIOSHI_PERMISSION must be a JSON object. The value itself is never echoed in an error.
fn permission(env: &Env, config: &mut Map<String, Value>, errors: &mut Vec<String>) {
    let Some(raw) =
        env.get("YUKIOSHI_PERMISSION").map(|value| value.trim()).filter(|value| !value.is_empty())
    else {
        return;
    };
    match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(object)) => {
            config.insert("permission".into(), Value::Object(object));
        }
        Ok(_) => errors.push("YUKIOSHI_PERMISSION must be a JSON object; it was ignored".into()),
        Err(_) => errors.push("YUKIOSHI_PERMISSION is not valid JSON; it was ignored".into()),
    }
}
