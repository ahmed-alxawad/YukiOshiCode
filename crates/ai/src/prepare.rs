//! What happens to every request before a protocol builds its body: model defaults,
//! history repair, tool schemas and cache breakpoints.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::error::AiError;
use crate::protocol::Protocol;
use crate::types::{
    CacheHint, Generation, HttpOptions, JsonObject, Message, Part, Request, Role, ToolCallPart,
    ToolChanges, ToolChoice, ToolDefinition, ToolEntry, ToolResult, ToolResultPart, ToolUpdate,
};

mod schema;

const EMPTY_TOOL_OUTPUT: &str = "(no tool output)";
const MISSING_TOOL_RESULT: &str = "Tool result missing";

pub fn prepare(protocol: &dyn Protocol, mut request: Request) -> Result<Request, AiError> {
    fold_async_tools(protocol, &mut request);
    request.messages = normalize_history(std::mem::take(&mut request.messages));
    apply_model_options(&mut request);
    check_references(&request)?;
    check_tool_choice(&request)?;
    dedupe_tools(&mut request.tools);
    plan_tool_updates(protocol, &mut request);
    project_tools(protocol, &mut request);
    if !protocol.supports_effort_updates(&request) {
        request.messages.retain(|m| effort_update(m).is_none());
    }
    apply_cache_policy(&mut request);
    if !protocol.namespaces() {
        flatten_request(&mut request);
    }
    Ok(request)
}

fn effort_update(message: &Message) -> Option<&Part> {
    match message.content.as_slice() {
        [part @ Part::Effort { .. }] if message.role == Role::System => Some(part),
        _ => None,
    }
}

// Model options sit under the request's own.
fn apply_model_options(request: &mut Request) {
    let options = request.model.options.clone().unwrap_or_default();
    let http = merge_http(options.http, request.http.take());
    request.http = http;
    merge_generation(&mut request.generation, options.generation);
    let capabilities = request.model.capabilities.as_ref();
    // A model that rejects a sampling knob fails the whole request.
    if capabilities.is_some_and(|c| c.temperature == Some(false)) {
        request.generation.temperature = None;
    }
    if capabilities.is_some_and(|c| c.top_p == Some(false)) {
        request.generation.top_p = None;
    }
    if capabilities.is_some_and(|c| c.top_k == Some(false)) {
        request.generation.top_k = None;
    }
    request.native = merge_maps(options.native, request.native.take());
}

fn merge_generation(request: &mut Generation, defaults: Generation) {
    request.max_tokens = request.max_tokens.take().or(defaults.max_tokens);
    request.temperature = request.temperature.take().or(defaults.temperature);
    request.top_p = request.top_p.take().or(defaults.top_p);
    request.top_k = request.top_k.take().or(defaults.top_k);
    request.frequency_penalty = request.frequency_penalty.take().or(defaults.frequency_penalty);
    request.presence_penalty = request.presence_penalty.take().or(defaults.presence_penalty);
    request.seed = request.seed.take().or(defaults.seed);
    request.stop = request.stop.take().or(defaults.stop);
}

fn merge_maps(base: Option<JsonObject>, over: Option<JsonObject>) -> Option<JsonObject> {
    match (base, over) {
        (Some(mut base), Some(over)) => {
            crate::shared::merge_objects(&mut base, over);
            Some(base)
        }
        (base, over) => over.or(base),
    }
}

fn merge_http(base: Option<HttpOptions>, over: Option<HttpOptions>) -> Option<HttpOptions> {
    let (Some(base), Some(over)) = (base.as_ref(), over.as_ref()) else {
        return over.or(base);
    };
    Some(HttpOptions {
        headers: merge_maps(base.headers.clone(), over.headers.clone()),
        query: merge_maps(base.query.clone(), over.query.clone()),
        body: merge_maps(base.body.clone(), over.body.clone()),
        timeout: over.timeout.clone().or_else(|| base.timeout.clone()),
        encoding: over.encoding.clone().or_else(|| base.encoding.clone()),
    })
}

// A `file:` reference would send a local path to the provider instead of the file.
fn check_references(request: &Request) -> Result<(), AiError> {
    use crate::types::{MediaSource, ToolContent};
    let is_file = |reference: &str| {
        reference.trim_start().get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
    };
    let local = request.messages.iter().flat_map(|m| &m.content).any(|part| match part {
        Part::Media(media) => match &media.media.source {
            MediaSource::Url { url, .. } => is_file(url),
            MediaSource::Ref { id, .. } => is_file(id),
            _ => false,
        },
        Part::ToolResult(result) => match &result.result {
            ToolResult::Content(items) => items
                .iter()
                .any(|item| matches!(item, ToolContent::File { uri, .. } if is_file(uri))),
            _ => false,
        },
        _ => false,
    });
    if local {
        return Err(AiError::invalid_request(
            "Local file references must be read with ai.file(path) before sending",
        ));
    }
    Ok(())
}

// A forced choice may name a tool, a tool a system message adds, or a namespaced path.
fn check_tool_choice(request: &Request) -> Result<(), AiError> {
    let Some(ToolChoice::Tool { name, .. }) = &request.tool_choice else {
        return Ok(());
    };
    fn names(tools: &[ToolEntry], path: &mut Vec<String>, out: &mut HashSet<String>) {
        for tool in tools {
            path.push(tool.name().to_owned());
            match tool {
                ToolEntry::Namespace { tools, .. } => names(tools, path, out),
                ToolEntry::Tool(_) => {
                    out.insert(path.join("."));
                    out.insert(path.join("_"));
                }
            }
            path.pop();
        }
    }
    let mut known = HashSet::new();
    names(&request.tools, &mut Vec::new(), &mut known);
    for changes in request.messages.iter().filter_map(|m| m.tools.as_ref()) {
        names(&changes.add, &mut Vec::new(), &mut known);
    }
    if known.contains(name) {
        return Ok(());
    }
    Err(AiError::invalid_request(format!(
        "Tool choice names \"{name}\", which is not one of the request's tools"
    )))
}

// A tool and a namespace may share a name; the later entry of a kind replaces the earlier.
fn dedupe_tools(tools: &mut Vec<ToolEntry>) {
    let mut at: HashMap<(bool, String), usize> = HashMap::new();
    let mut kept: Vec<ToolEntry> = Vec::with_capacity(tools.len());
    for mut tool in tools.drain(..) {
        if let ToolEntry::Namespace { tools, .. } = &mut tool {
            dedupe_tools(tools);
        }
        let key = (matches!(tool, ToolEntry::Tool(_)), tool.name().to_owned());
        match at.get(&key) {
            Some(&index) => kept[index] = tool,
            None => {
                at.insert(key, kept.len());
                kept.push(tool);
            }
        }
    }
    *tools = kept;
}

fn project_tools(protocol: &dyn Protocol, request: &mut Request) {
    let rules = schema::Rules::of(protocol, &request.model);
    rules.apply(&mut request.tools);
    for changes in request.messages.iter_mut().filter_map(|m| m.tools.as_mut()) {
        rules.apply(&mut changes.add);
    }
}

// An async call gets a `running` result and its final one later. Where the route cannot send
// that, leave the history an ordinary call would have left.
fn fold_async_tools(protocol: &dyn Protocol, request: &mut Request) {
    let enabled = protocol.async_tools()
        && request
            .model
            .capabilities
            .as_ref()
            .and_then(|c| c.tools.as_ref())
            .is_some_and(|t| t.is_async == Some(true));
    if enabled {
        return;
    }
    request.messages = fold_results(std::mem::take(&mut request.messages));
    make_ordinary(&mut request.tools);
    for changes in request.messages.iter_mut().filter_map(|m| m.tools.as_mut()) {
        make_ordinary(&mut changes.add);
    }
}

fn make_ordinary(tools: &mut [ToolEntry]) {
    for tool in tools {
        match tool {
            ToolEntry::Tool(tool) => tool.is_async = None,
            ToolEntry::Namespace { tools, .. } => make_ordinary(tools),
        }
    }
}

fn tool_results(message: &Message) -> impl Iterator<Item = &ToolResultPart> {
    message.content.iter().filter_map(|part| match part {
        Part::ToolResult(result) => Some(result),
        _ => None,
    })
}

// A running call's final result takes its first running result's place.
fn fold_results(messages: Vec<Message>) -> Vec<Message> {
    let mut running = HashSet::new();
    let mut finals: HashMap<String, ToolResultPart> = HashMap::new();
    for part in messages.iter().filter(|m| m.role == Role::Tool).flat_map(tool_results) {
        if part.running == Some(true) {
            running.insert(part.id.clone());
        } else if running.contains(&part.id) {
            finals.entry(part.id.clone()).or_insert_with(|| part.clone());
        }
    }
    if running.is_empty() {
        return messages;
    }
    let mut placed = HashSet::new();
    let mut folded: Vec<Message> = Vec::with_capacity(messages.len());
    // A tool message left empty may have separated two assistant messages, which then join.
    let mut dropped = false;
    for mut message in messages {
        if message.role != Role::Tool {
            match folded.last_mut() {
                Some(previous)
                    if dropped
                        && message.role == Role::Assistant
                        && previous.role == Role::Assistant =>
                {
                    previous.content.append(&mut message.content);
                }
                _ => folded.push(message),
            }
            dropped = false;
            continue;
        }
        message.content = std::mem::take(&mut message.content)
            .into_iter()
            .filter_map(|part| match part {
                Part::ToolResult(result) if running.contains(&result.id) => {
                    if !placed.insert(result.id.clone()) {
                        return None;
                    }
                    let mut result = finals.remove(&result.id).unwrap_or(result);
                    result.running = None;
                    Some(Part::ToolResult(result))
                }
                other => Some(other),
            })
            .collect();
        dropped = message.content.is_empty();
        if !dropped {
            folded.push(message);
        }
    }
    folded
}

// Every local call gets exactly one result before the next turn; system updates wait until
// all pending calls are answered.
fn normalize_history(messages: Vec<Message>) -> Vec<Message> {
    let mut out = Vec::with_capacity(messages.len());
    let mut pending: Vec<ToolCallPart> = Vec::new();
    let mut held = Vec::new();
    for mut message in messages {
        match message.role {
            Role::User | Role::Assistant => answer_missing(&mut out, &mut pending, &mut held),
            Role::Tool => {
                answer(&mut message, &mut pending);
                if !message.content.is_empty() {
                    out.push(message);
                }
                if pending.is_empty() {
                    out.append(&mut held);
                }
                continue;
            }
            Role::System if !pending.is_empty() => {
                held.push(message);
                continue;
            }
            Role::System => {}
        }
        if message.role == Role::Assistant {
            for part in &message.content {
                if let Part::ToolCall(call) = part
                    && call.provider_executed != Some(true)
                {
                    pending.retain(|p| p.id != call.id);
                    pending.push(call.clone());
                }
            }
        }
        out.push(message);
    }
    answer_missing(&mut out, &mut pending, &mut held);
    out
}

fn answer_missing(
    out: &mut Vec<Message>,
    pending: &mut Vec<ToolCallPart>,
    held: &mut Vec<Message>,
) {
    if !pending.is_empty() {
        let content = pending
            .drain(..)
            .map(|call| {
                Part::ToolResult(ToolResultPart {
                    id: call.id,
                    name: call.name,
                    namespace: call.namespace,
                    result: ToolResult::Error(json!(MISSING_TOOL_RESULT)),
                    running: None,
                    provider_executed: None,
                    cache: None,
                    native: None,
                })
            })
            .collect();
        out.push(Message { role: Role::Tool, content, ..Message::default() });
    }
    out.append(held);
}

fn answer(message: &mut Message, pending: &mut Vec<ToolCallPart>) {
    for part in &mut message.content {
        let Part::ToolResult(result) = part else {
            continue;
        };
        if result.provider_executed == Some(true) {
            continue;
        }
        if let Some(at) = pending.iter().position(|call| call.id == result.id) {
            let call = pending.remove(at);
            result.name = call.name;
            result.namespace = call.namespace;
        }
        fill_empty(&mut result.result);
    }
}

fn fill_empty(result: &mut ToolResult) {
    use crate::types::ToolContent;
    let empty = || Value::String(EMPTY_TOOL_OUTPUT.to_owned());
    match result {
        ToolResult::Text(value) | ToolResult::Error(value) if value.as_str() == Some("") => {
            *value = empty();
        }
        ToolResult::Content(items) => {
            items.retain(|item| !matches!(item, ToolContent::Text { text } if text.is_empty()));
            if items.is_empty() {
                *result = ToolResult::Text(empty());
            }
        }
        _ => {}
    }
}

/// Flat definitions for protocols without namespaces: names join their path with `_`.
pub fn flatten_tools(tools: &[ToolEntry]) -> Vec<ToolEntry> {
    fn walk(tools: &[ToolEntry], path: &str, out: &mut Vec<ToolEntry>) {
        for tool in tools {
            match tool {
                ToolEntry::Namespace { name, tools, .. } => {
                    walk(tools, &format!("{path}{name}_"), out);
                }
                ToolEntry::Tool(definition) => {
                    let mut definition: ToolDefinition = (**definition).clone();
                    definition.name = format!("{path}{}", definition.name);
                    let entry = ToolEntry::Tool(Box::new(definition));
                    match out.iter().position(|t| t.name() == entry.name()) {
                        Some(at) => out[at] = entry,
                        None => out.push(entry),
                    }
                }
            }
        }
    }
    let mut out = Vec::with_capacity(tools.len());
    walk(tools, "", &mut out);
    out
}

fn fold_changes(tools: &[ToolEntry], changes: &ToolChanges) -> Vec<ToolEntry> {
    let mut added: Vec<&ToolEntry> = Vec::new();
    for tool in &changes.add {
        match added.iter().position(|t| t.name() == tool.name()) {
            Some(at) => added[at] = tool,
            None => added.push(tool),
        }
    }
    let mut kept: Vec<ToolEntry> = tools
        .iter()
        .filter(|t| !changes.remove.iter().any(|r| r == t.name()))
        .map(|t| {
            added.iter().find(|a| a.name() == t.name()).map_or_else(|| t.clone(), |a| (*a).clone())
        })
        .collect();
    let fresh: Vec<ToolEntry> =
        added.into_iter().filter(|a| !kept.iter().any(|t| t.name() == a.name())).cloned().collect();
    kept.extend(fresh);
    kept
}

/// Flattened names `before` has and `after` lost.
fn withdrawn(before: &[ToolEntry], after: &[ToolEntry]) -> Vec<String> {
    let after = flatten_tools(after);
    flatten_tools(before)
        .iter()
        .filter(|t| !after.iter().any(|a| a.name() == t.name()))
        .map(|t| t.name().to_owned())
        .collect()
}

// Changes up to the last one this route cannot send in place fold into the leading tools;
// later markers stay, trimmed to what they change.
fn plan_tool_updates(protocol: &dyn Protocol, request: &mut Request) {
    if !request.messages.iter().any(|m| m.tools.is_some()) {
        return;
    }
    let supported: Vec<ToolUpdate> = request
        .model
        .capabilities
        .as_ref()
        .and_then(|c| c.tools.as_ref())
        .and_then(|t| t.updates.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|kind| protocol.tool_update_kinds().contains(kind))
        .collect();
    let first_turn = request.messages.iter().position(|m| m.role != Role::System);
    let mut tools = request.tools.clone();
    let mut declared: HashSet<String> = tools.iter().map(|t| t.name().to_owned()).collect();
    let mut leading = None;
    let mut kept: HashMap<usize, ToolChanges> = HashMap::new();
    for (index, message) in request.messages.iter().enumerate() {
        let Some(change) = &message.tools else {
            continue;
        };
        let removed: Vec<String> = tools
            .iter()
            .map(|t| t.name())
            .filter(|n| change.remove.iter().any(|r| r == n))
            .filter(|n| !change.add.iter().any(|a| a.name() == *n))
            .map(str::to_owned)
            .collect();
        let next = fold_changes(&tools, change);
        let mut kinds = Vec::new();
        if !removed.is_empty() || !withdrawn(&tools, &next).is_empty() {
            kinds.push(ToolUpdate::Remove);
        }
        kinds.extend(change.add.iter().map(|t| {
            if declared.contains(t.name()) { ToolUpdate::Replace } else { ToolUpdate::Add }
        }));
        let native = first_turn.is_some_and(|first| index > first)
            && kinds.iter().all(|k| supported.contains(k))
            && protocol.tool_update_placeable(request, index);
        declared.extend(change.add.iter().map(|t| t.name().to_owned()));
        tools = next;
        if native {
            kept.insert(index, ToolChanges { add: change.add.clone(), remove: removed });
        } else {
            leading = Some(tools.clone());
            kept.clear();
        }
    }
    if let Some(tools) = leading {
        request.tools = tools;
    }
    request.messages = std::mem::take(&mut request.messages)
        .into_iter()
        .enumerate()
        .filter_map(|(index, mut message)| {
            if message.tools.is_none() {
                return Some(message);
            }
            message.tools =
                kept.remove(&index).filter(|c| !c.add.is_empty() || !c.remove.is_empty());
            (message.tools.is_some() || !message.content.is_empty()).then_some(message)
        })
        .collect();
}

// Protocols without namespaces see flat names in tools, history and a forced choice.
fn flatten_request(request: &mut Request) {
    let mut all: Vec<ToolEntry> = request.tools.clone();
    for changes in request.messages.iter().filter_map(|m| m.tools.as_ref()) {
        all.extend(changes.add.iter().cloned());
    }
    let declared: HashSet<String> =
        flatten_tools(&all).iter().map(|t| t.name().to_owned()).collect();
    let mut tools = request.tools.clone();
    for message in &mut request.messages {
        if let Some(changes) = &mut message.tools {
            let next = fold_changes(&tools, changes);
            changes.remove = withdrawn(&tools, &next);
            changes.add = flatten_tools(&changes.add);
            tools = next;
        }
        for part in &mut message.content {
            match part {
                Part::ToolCall(call) => flat_name(&mut call.name, &mut call.namespace, &declared),
                Part::ToolResult(result) => {
                    flat_name(&mut result.name, &mut result.namespace, &declared)
                }
                _ => {}
            }
        }
    }
    if let Some(ToolChoice::Tool { name, .. }) = &mut request.tool_choice
        && !declared.contains(name)
        && let Some(flat) = Some(name.replace('.', "_")).filter(|flat| declared.contains(flat))
    {
        *name = flat;
    }
    request.tools = flatten_tools(&request.tools);
}

// Models sometimes call names no tool declares; several providers reject the characters.
fn flat_name(name: &mut String, namespace: &mut Option<String>, declared: &HashSet<String>) {
    let flat = match namespace.take() {
        Some(namespace) => format!("{namespace}_{name}"),
        None => std::mem::take(name),
    };
    *name = if declared.contains(&flat) {
        flat
    } else {
        let safe: String = flat
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        if safe.is_empty() { "_".to_owned() } else { safe }
    };
}

#[derive(Clone, Copy)]
struct Placement {
    tools: bool,
    system: bool,
    messages: MessagePlacement,
}

#[derive(Clone, Copy, PartialEq)]
enum MessagePlacement {
    Off,
    LatestUser,
    LatestAssistant,
    Tail(u64),
}

fn placement(request: &Request) -> Option<Placement> {
    let explicit = request.model.capabilities.as_ref()?.explicit_cache()?;
    let policy = request.cache.as_ref().map(|c| &c.0);
    if policy.and_then(Value::as_str) == Some("none") {
        return None;
    }
    let field = |name: &str| policy.and_then(|p| p.get(name));
    let mut placement = Placement {
        tools: field("tools").and_then(Value::as_bool).unwrap_or(true),
        system: field("system").and_then(Value::as_bool).unwrap_or(true),
        messages: match field("messages") {
            None => MessagePlacement::Tail(1),
            Some(Value::String(s)) if s == "latest-user-message" => MessagePlacement::LatestUser,
            Some(Value::String(s)) if s == "latest-assistant" => MessagePlacement::LatestAssistant,
            Some(value) => value
                .get("tail")
                .and_then(Value::as_u64)
                .map_or(MessagePlacement::Off, MessagePlacement::Tail),
        },
    };
    if let Some(targets) = explicit.get("targets").and_then(Value::as_array) {
        let has = |name: &str| targets.iter().any(|t| t == name);
        placement.tools &= has("tools");
        placement.system &= has("system");
        if !has("messages") {
            placement.messages = MessagePlacement::Off;
        }
    }
    Some(placement)
}

/// Whether the cache policy places inline markers, which then carry the requested lifetime.
pub fn places_cache_markers(request: &Request) -> bool {
    placement(request).is_some_and(|p| p.tools || p.system || p.messages != MessagePlacement::Off)
}

fn count_tool_hints(tools: &[ToolEntry]) -> usize {
    tools
        .iter()
        .map(|tool| match tool {
            ToolEntry::Tool(tool) => usize::from(tool.cache.is_some()),
            ToolEntry::Namespace { tools, .. } => count_tool_hints(tools),
        })
        .sum()
}

struct Marker {
    hint: CacheHint,
    remaining: usize,
}

impl Marker {
    fn mark(&mut self, slot: &mut Option<CacheHint>) {
        if slot.is_none() && self.remaining > 0 {
            self.remaining -= 1;
            *slot = Some(self.hint.clone());
        }
    }

    fn last_tool(&mut self, tools: &mut [ToolEntry]) {
        match tools.last_mut() {
            Some(ToolEntry::Tool(tool)) => self.mark(&mut tool.cache),
            Some(ToolEntry::Namespace { tools, .. }) => self.last_tool(tools),
            None => {}
        }
    }

    // The last text part, else the last part that can carry a marker.
    fn message(&mut self, message: &mut Message) {
        let content = &mut message.content;
        let at = content
            .iter()
            .rposition(|p| matches!(p, Part::Text { .. }))
            .or_else(|| content.iter().rposition(cache_slot_exists));
        if let Some(slot) = at.and_then(|at| cache_slot(&mut content[at])) {
            self.mark(slot);
        }
    }
}

fn cache_slot_exists(part: &Part) -> bool {
    !matches!(part, Part::Compaction { .. } | Part::Effort { .. })
}

fn cache_slot(part: &mut Part) -> Option<&mut Option<CacheHint>> {
    match part {
        Part::Text { cache, .. } | Part::Reasoning { cache, .. } => Some(cache),
        Part::Media(part) => Some(&mut part.cache),
        Part::ToolCall(part) => Some(&mut part.cache),
        Part::ToolResult(part) => Some(&mut part.cache),
        Part::Compaction { .. } | Part::Effort { .. } => None,
    }
}

// Breakpoints go on the last tool, the first and last system parts and the conversation tail.
// Hints the caller placed count against the model's budget.
fn apply_cache_policy(request: &mut Request) {
    let Some(placement) = placement(request) else {
        return;
    };
    let cap = request
        .model
        .capabilities
        .as_ref()
        .and_then(|c| c.explicit_cache())
        .and_then(|e| e.get("maxBreakpoints"))
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(4);
    let used = count_tool_hints(&request.tools)
        + request.system.iter().filter(|p| p.cache.is_some()).count()
        + request.messages.iter().flat_map(|m| &m.content).filter(|p| p.cache().is_some()).count();
    let mut marker = Marker {
        hint: CacheHint {
            kind: "ephemeral".to_owned(),
            ttl: request.cache.as_ref().and_then(|c| c.ttl()).map(str::to_owned),
        },
        remaining: cap.saturating_sub(used),
    };
    if placement.tools {
        marker.last_tool(&mut request.tools);
    }
    if placement.system {
        let last = request.system.len().saturating_sub(1);
        for (index, part) in request.system.iter_mut().enumerate() {
            if index == 0 || index == last {
                marker.mark(&mut part.cache);
            }
        }
    }
    let role = match placement.messages {
        MessagePlacement::Off => return,
        MessagePlacement::LatestUser => Some(Role::User),
        MessagePlacement::LatestAssistant => Some(Role::Assistant),
        MessagePlacement::Tail(_) => None,
    };
    if let Some(role) = role {
        if let Some(message) = request.messages.iter_mut().rev().find(|m| m.role == role) {
            marker.message(message);
        }
        return;
    }
    let MessagePlacement::Tail(mut tail) = placement.messages else {
        return;
    };
    let is_marker = |m: &Message| effort_update(m).is_some() || m.tools.is_some();
    let mut start = request.messages.len();
    while tail > 0 && start > 0 {
        start -= 1;
        if !is_marker(&request.messages[start]) {
            tail -= 1;
        }
    }
    for message in &mut request.messages[start..] {
        if !is_marker(message) {
            marker.message(message);
        }
    }
}
