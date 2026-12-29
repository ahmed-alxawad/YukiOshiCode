//! Assembles the Responses request body from a prepared request.

use std::collections::HashSet;

use serde_json::{Map, Value, json};

use super::Flavor;
use super::input::{self, Ctx};
use super::openai::{self, ChangeLowering};
use super::options::{self, Options};
use super::tools;
use crate::error::AiError;
use crate::protocols::freeform;
use crate::types::{Generation, JsonObject, Part, Request, ToolEntry};
use std::collections::HashMap;

/// The body a route sends for a request, in either Responses flavor.
pub fn build(request: &Request, flavor: Flavor) -> Result<Value, AiError> {
    let options = options::resolve(request);
    let custom = freeform::from_request(request);
    let (keep_effort, effort) = resolve_effort(request, options.reasoning_effort.as_deref());
    let persistent = match flavor {
        Flavor::Open => None,
        Flavor::OpenAi => persistent_reasoning(request)?,
    };
    if persistent.is_some() && options.truncation.as_deref() == Some("auto") {
        return Err(AiError::invalid_request(
            r#"OpenAI persistent reasoning requires truncation: "disabled""#,
        ));
    }
    let (head, declared, tool_choice) = match flavor {
        Flavor::Open => {
            let definitions = tools::definitions(request);
            let lowered = (!definitions.is_empty())
                .then(|| tools::lower_flat(flavor.name(), &definitions, &custom))
                .transpose()?;
            let choice =
                tools::choice_for(request, &options, &custom, |c| tools::lower_choice(c, &custom));
            (Vec::new(), lowered, choice)
        }
        Flavor::OpenAi => {
            let (head, lowered) = openai_layout(request, &custom)?;
            let choice = tools::choice_for(request, &options, &custom, |c| {
                openai::lower_choice(c, &request.tools, &custom)
            });
            (head, lowered, choice)
        }
    };
    let ctx = Ctx {
        request,
        flavor,
        key: request.model.metadata_key(),
        custom: &custom,
        async_tools: flavor == Flavor::OpenAi && async_enabled(request),
        running: running_calls(request),
        keep_effort,
    };
    let mut changes = (flavor == Flavor::OpenAi).then(|| ChangeLowering::new(!head.is_empty()));
    let conversation = input::lower_conversation(&ctx, &mut changes)?;
    let keep_persistent = persistent.is_some();
    let mut items = head;
    items.extend(
        conversation
            .into_iter()
            .filter(|item| keep_persistent || !openai::is_persistent_item(item)),
    );

    let mut body = Map::new();
    body.insert("model".to_owned(), json!(request.model.id));
    body.insert("input".to_owned(), Value::Array(items));
    let generated = generation(request, &options, effort.as_deref());
    body.extend(generated.fields);
    let mut declared = declared;
    if persistent.is_some() {
        // Persistent reasoning needs OpenAI's hosted clock among the tools.
        let mut list = declared.take().unwrap_or_default();
        list.push(json!({ "type": "clock" }));
        declared = Some(list);
    }
    if let Some(list) = declared {
        body.insert("tools".to_owned(), Value::Array(list));
    }
    if let Some(choice) = tool_choice {
        body.insert("tool_choice".to_owned(), choice);
    }
    if flavor == Flavor::OpenAi {
        cache_and_management(request, &mut body)?;
        openai_reasoning(request, &mut body, generated.reasoning, persistent.as_deref());
    } else if let Some(reasoning) = generated.reasoning {
        body.insert("reasoning".to_owned(), Value::Object(reasoning));
    }
    Ok(Value::Object(body))
}

/// Whether calls may stay open across turns: the model takes async tools.
fn async_enabled(request: &Request) -> bool {
    request.model.capabilities.as_ref().and_then(|c| c.tools.as_ref()).and_then(|t| t.is_async)
        == Some(true)
}

/// The effort markers of a turn, which the request keeps as in-band updates or strips.
///
/// Returns whether the markers are kept, and the effort the top level sends.
fn resolve_effort(request: &Request, current: Option<&str>) -> (bool, Option<String>) {
    let markers: Vec<(Option<&str>, Option<&str>)> = request
        .messages
        .iter()
        .filter_map(|m| match m.content.as_slice() {
            [Part::Effort { effort, previous }] if m.role == crate::types::Role::System => {
                Some((effort.as_deref(), previous.as_deref()))
            }
            _ => None,
        })
        .collect();
    let (Some(first), Some(last)) = (markers.first(), markers.last()) else {
        return (true, current.map(str::to_owned));
    };
    if last.0 != current {
        return (false, current.map(str::to_owned));
    }
    (true, first.1.map(str::to_owned))
}

/// Calls whose final result is still to come: the ones a running result answers.
fn running_calls(request: &Request) -> HashSet<&str> {
    request
        .messages
        .iter()
        .flat_map(|m| m.content.iter())
        .filter_map(|part| match part {
            Part::ToolResult(result) if result.running == Some(true) => Some(result.id.as_str()),
            _ => None,
        })
        .collect()
}

/// The persistent reasoning deadline, after its shape is checked; `None` when it is off.
fn persistent_reasoning(request: &Request) -> Result<Option<String>, AiError> {
    let Some(experimental) = request.native.as_ref().and_then(|n| n.get("experimental")) else {
        return Ok(None);
    };
    let Some(persistent) = experimental.get("persistentReasoning") else {
        return Ok(None);
    };
    persistent
        .get("deadline")
        .and_then(Value::as_str)
        .map(|deadline| Some(deadline.to_owned()))
        .ok_or_else(|| {
            AiError::invalid_request("OpenAI Responses persistentReasoning needs a deadline")
        })
}

/// The generation options: sampling, reasoning effort and summary, and the store and cache options.
struct Generated {
    fields: JsonObject,
    reasoning: Option<JsonObject>,
}

fn generation(request: &Request, options: &Options, effort: Option<&str>) -> Generated {
    let mut fields = JsonObject::new();
    let general: &Generation = &request.generation;
    fields.insert("stream".to_owned(), json!(true));
    insert_number(&mut fields, "max_output_tokens", general.max_tokens.as_ref());
    insert_number(&mut fields, "temperature", general.temperature.as_ref());
    insert_number(&mut fields, "top_p", general.top_p.as_ref());
    insert_number(&mut fields, "presence_penalty", general.presence_penalty.as_ref());
    insert_number(&mut fields, "frequency_penalty", general.frequency_penalty.as_ref());
    if let Some(store) = options.store {
        fields.insert("store".to_owned(), json!(store));
    }
    if let Some(metadata) = &options.metadata {
        fields.insert("metadata".to_owned(), Value::Object(metadata.clone()));
    }
    if let Some(safety) = &options.safety_identifier {
        fields.insert("safety_identifier".to_owned(), json!(safety));
    }
    if let Some(obfuscation) = options.include_obfuscation {
        fields.insert("stream_options".to_owned(), json!({ "include_obfuscation": obfuscation }));
    }
    if let Some(top) = options.top_logprobs {
        fields.insert("top_logprobs".to_owned(), json!(top));
    }
    if let Some(key) = crate::shared::prompt_cache_key(request) {
        fields.insert("prompt_cache_key".to_owned(), json!(key));
    }
    if let Some(include) = &options.include {
        fields.insert("include".to_owned(), json!(include));
    }
    let reasoning = (effort.is_some() || options.reasoning_summary.is_some()).then(|| {
        let mut reasoning = JsonObject::new();
        if let Some(effort) = effort {
            reasoning.insert("effort".to_owned(), json!(effort));
        }
        if let Some(summary) = &options.reasoning_summary {
            reasoning.insert("summary".to_owned(), json!(summary));
        }
        reasoning
    });
    if let Some(verbosity) = &options.text_verbosity {
        fields.insert("text".to_owned(), json!({ "verbosity": verbosity }));
    }
    if let Some(tier) = &options.service_tier {
        fields.insert("service_tier".to_owned(), json!(tier));
    }
    if let Some(max) = options.max_tool_calls {
        fields.insert("max_tool_calls".to_owned(), json!(max));
    }
    if let Some(parallel) = tools::parallel_tool_calls(request, options) {
        fields.insert("parallel_tool_calls".to_owned(), json!(parallel));
    }
    if let Some(truncation) = &options.truncation {
        fields.insert("truncation".to_owned(), json!(truncation));
    }
    Generated { fields, reasoning }
}

fn insert_number(fields: &mut JsonObject, key: &str, value: Option<&serde_json::Number>) {
    if let Some(number) = value {
        fields.insert(key.to_owned(), Value::Number(number.clone()));
    }
}

/// The OpenAI layout of tools: a leading `additional_tools` item for tools added in place, the rest after it.
fn openai_layout(
    request: &Request,
    custom: &HashMap<String, freeform::Custom>,
) -> Result<(Vec<Value>, Option<Vec<Value>>), AiError> {
    let in_place = openai::declares_in_place(request);
    let (declared, top): (Vec<&ToolEntry>, Vec<&ToolEntry>) =
        request.tools.iter().partition(|entry| in_place && !openai::is_hosted(entry));
    let lower_all = |entries: &[&ToolEntry]| {
        entries
            .iter()
            .map(|entry| openai::lower_entry(entry, custom))
            .collect::<Result<Vec<_>, _>>()
    };
    if declared.is_empty() {
        let lowered = lower_all(&top)?;
        return Ok((Vec::new(), (!lowered.is_empty()).then_some(lowered)));
    }
    let added = lower_all(&declared)?;
    let head = vec![json!({ "type": "additional_tools", "role": "developer", "tools": added })];
    let lowered = lower_all(&top)?;
    Ok((head, (!lowered.is_empty()).then_some(lowered)))
}

/// The OpenAI-only body fields: prompt cache lifetime and the request's compaction settings.
fn cache_and_management(request: &Request, body: &mut Map<String, Value>) -> Result<(), AiError> {
    if let Some((key, value)) =
        request.cache.as_ref().and_then(|c| c.ttl()).and_then(|ttl| openai::cache_ttl(Some(ttl)))
    {
        body.insert(key.to_owned(), value);
    }
    if let Some(management) = openai::context_management(request)? {
        body.insert("context_management".to_owned(), Value::Array(management));
    }
    Ok(())
}

/// The reasoning object: the effort and summary, the OpenAI mode and context, and persistent reasoning.
fn openai_reasoning(
    request: &Request,
    body: &mut Map<String, Value>,
    base: Option<JsonObject>,
    persistent: Option<&str>,
) {
    let mode = openai::reasoning_option(request, "reasoningMode");
    let context = openai::reasoning_option(request, "reasoningContext");
    if base.is_none() && mode.is_none() && context.is_none() && persistent.is_none() {
        return;
    }
    let mut reasoning = base.unwrap_or_default();
    if let Some(mode) = mode {
        reasoning.insert("mode".to_owned(), json!(mode));
    }
    if let Some(context) = context {
        reasoning.insert("context".to_owned(), json!(context));
    }
    if let Some(deadline) = persistent {
        reasoning
            .insert("experimental".to_owned(), json!({ "persistent": { "deadline": deadline } }));
    }
    body.insert("reasoning".to_owned(), Value::Object(reasoning));
}
