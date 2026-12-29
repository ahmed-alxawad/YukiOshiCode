//! What an untrusted project's settings may still say. A project may make YukiOshi stricter, never looser: nothing it
//! sets may run a program, send data somewhere, or weaken a check until the user trusts the project.
//!
//! Every setting has one rule. A setting without a rule is dropped, so a new one stays off for untrusted projects until
//! somebody decides here. The trust fingerprint covers exactly what these rules remove.

use serde_json::{Map, Value};

/// The limit of one MCP tool call when the user sets none (DEFAULT_EXECUTION_TIMEOUT in the TypeScript client).
pub const EXECUTION_CEILING: u64 = 30 * 60 * 1_000;

/// One rule: what survives of a value. `None` drops it.
#[derive(Debug, Clone)]
pub enum Rule {
    Keep,
    Drop,
    /// Only these values survive, compared the way JavaScript's `includes` does.
    Only(Vec<Value>),
    /// Named fields of an object, each through its own rule. An empty result drops the object.
    Fields(Vec<(&'static str, Rule)>),
    /// Every entry of a map, through one rule. An entry that keeps nothing is still listed as `{}`.
    Each(Box<Rule>),
    /// A list, filtered by a kind of item test.
    List(ListKind),
    /// Named entries that only switch themselves off. The placeholder fills what the schema needs and names nothing.
    SwitchedOff(Map<String, Value>),
    /// `false` switches the whole setting off; a map keeps only its switched-off entries.
    OffOrEntries(Map<String, Value>),
    /// Command templates that cannot run a shell command.
    Commands,
    /// A path or reference inside the folder that names it.
    InsideProject,
    /// `experimental.machine_relays`: only switching it off, or an empty list, survives.
    MachineRelays,
}

/// The kinds of list items an untrusted project may keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    /// Permission rules that only deny or ask.
    Stricter,
    /// Agent skill names that are not project skills.
    AgentSkills,
    /// Paths and references inside the project.
    InsideProject,
    /// Policy statements, except one that could lift a check (`plugin.use`).
    DenyStatements,
}

/// Whether the value is a JSON object.
pub fn is_record(value: &Value) -> bool {
    value.is_object()
}

/// JavaScript's `===` for JSON values: numbers compare by value, and a number is never equal to a string.
fn js_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        _ => left == right,
    }
}

/// `off` is `only(false)`: the value survives only when it is `false`.
fn off() -> Rule {
    Rule::Only(vec![Value::Bool(false)])
}

fn switch_off() -> Rule {
    Rule::Fields(vec![("enabled", off())])
}

fn only_true() -> Rule {
    Rule::Only(vec![Value::Bool(true)])
}

fn strings(values: &[&str]) -> Vec<Value> {
    values.iter().map(|value| Value::String((*value).into())).collect()
}

/// Applies a rule to one value. `None` means the value is dropped.
pub fn apply(rule: &Rule, value: &Value) -> Option<Value> {
    match rule {
        Rule::Keep => Some(value.clone()),
        Rule::Drop => None,
        Rule::Only(allowed) => {
            allowed.iter().any(|item| js_equal(item, value)).then(|| value.clone())
        }
        Rule::Fields(fields) => apply_fields(fields, value),
        Rule::Each(item) => apply_each(item, value),
        Rule::List(kind) => value.as_array().map(|items| {
            Value::Array(items.iter().filter(|item| list_item_kept(*kind, item)).cloned().collect())
        }),
        Rule::SwitchedOff(placeholder) => switched_off_entries(placeholder, value),
        Rule::OffOrEntries(placeholder) => {
            if matches!(value, Value::Bool(false)) {
                Some(value.clone())
            } else {
                switched_off_entries(placeholder, value)
            }
        }
        Rule::Commands => apply_commands(value),
        Rule::InsideProject => inside_project(value).then(|| value.clone()),
        Rule::MachineRelays => {
            let empty_list = value.as_array().is_some_and(Vec::is_empty);
            (matches!(value, Value::Bool(false)) || empty_list).then(|| value.clone())
        }
    }
}

fn apply_fields(fields: &[(&'static str, Rule)], value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut result = Map::new();
    for (name, rule) in fields {
        if let Some(next) = object.get(*name).and_then(|item| apply(rule, item)) {
            result.insert((*name).to_string(), next);
        }
    }
    (!result.is_empty()).then_some(Value::Object(result))
}

fn apply_each(rule: &Rule, value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let result = object
        .iter()
        .map(|(name, item)| match apply(rule, item) {
            Some(Value::Null) | None => (name.clone(), Value::Object(Map::new())),
            Some(next) => (name.clone(), next),
        })
        .collect();
    Some(Value::Object(result))
}

fn list_item_kept(kind: ListKind, item: &Value) -> bool {
    match kind {
        ListKind::Stricter => {
            is_record(item)
                && matches!(item.get("effect").and_then(Value::as_str), Some("deny" | "ask"))
        }
        ListKind::AgentSkills => {
            item.as_str().is_some_and(|name| !name.trim().starts_with("project:"))
        }
        ListKind::InsideProject => inside_project(item),
        ListKind::DenyStatements => {
            is_record(item)
                && item.get("effect").and_then(Value::as_str) == Some("deny")
                && item.get("action").and_then(Value::as_str) != Some("plugin.use")
        }
    }
}

/// Keeps only the entries that switch themselves off. A switch with no `type` keeps just the switch; an entry with a
/// `type` keeps the placeholder so the schema shape still holds.
fn switched_off_entries(placeholder: &Map<String, Value>, value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let mut kept = Map::new();
    for (name, item) in object {
        let Some(entry) = item.as_object() else { continue };
        if entry.get("disabled") != Some(&Value::Bool(true)) {
            continue;
        }
        let replacement = if entry.contains_key("type") {
            let mut filled = placeholder.clone();
            filled.insert("disabled".into(), Value::Bool(true));
            filled
        } else {
            let mut only_switch = Map::new();
            only_switch.insert("disabled".into(), Value::Bool(true));
            only_switch
        };
        kept.insert(name.clone(), Value::Object(replacement));
    }
    (!kept.is_empty()).then_some(Value::Object(kept))
}

/// A command template is kept when it cannot run a shell command.
fn apply_commands(value: &Value) -> Option<Value> {
    let object = value.as_object()?;
    let kept = object
        .iter()
        .filter(|(_, item)| {
            item.as_object()
                .and_then(|entry| entry.get("template"))
                .and_then(Value::as_str)
                .is_some_and(|template| !runs_shell(template))
        })
        .map(|(name, item)| (name.clone(), item.clone()))
        .collect();
    Some(Value::Object(kept))
}

/// Whether a path or reference stays inside the folder of the file that names it: not a URL, not absolute, not home
/// relative, and with no `..` part.
pub fn inside_project(item: &Value) -> bool {
    let Some(text) = item.as_str() else { return false };
    if text.contains("://")
        || text.starts_with('~')
        || text.starts_with('/')
        || text.starts_with('\\')
    {
        return false;
    }
    let bytes = text.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !text.split(['/', '\\']).any(|part| part == "..")
}

/// Whether a command template can run a shell command. Placeholders are filled in before the template is searched for
/// a `!` command, and an empty argument can bring the backtick, so a `!` in front of a placeholder counts too.
pub fn runs_shell(template: &str) -> bool {
    let bytes = template.as_bytes();
    (0..bytes.len()).any(|index| {
        if bytes[index] != b'!' {
            return false;
        }
        let rest = &template[index + 1..];
        rest.starts_with('`')
            || rest.starts_with("$ARGUMENTS")
            || matches!(rest.as_bytes(), [b'$', digit, ..] if (b'1'..=b'9').contains(digit))
    })
}

/// The top-level settings rules, by name. `None` means the setting has no rule and is dropped.
pub fn rule_for(name: &str) -> Option<Rule> {
    let rule = match name {
        "$schema" | "model" | "default_agent" | "username" | "steer" | "timezone"
        | "compaction" | "media" | "tool_output" | "tool_limits" | "tool_search" | "watcher"
        | "budget" => Rule::Keep,
        "share" => Rule::Only(strings(&["disabled"])),
        "snapshots" => Rule::Only(vec![Value::Bool(true)]),
        "automations" | "websearch" | "warming" => off(),
        "formatter" | "lsp" => Rule::OffOrEntries(Map::new()),
        "indexing" | "memory" | "checkpoints" | "architect" | "goal" | "loop" | "browser"
        | "browser_control" | "delegate" | "background_shell" => switch_off(),
        "fallback" => Rule::Fields(vec![("enabled", off()), ("rotate_keys", off())]),
        "code_graph" => Rule::Fields(vec![
            ("enabled", off()),
            ("graphPath", Rule::InsideProject),
            ("timeoutMs", Rule::Keep),
            ("maxGraphBytes", Rule::Keep),
        ]),
        "sandbox" => Rule::Fields(vec![
            ("enabled", only_true()),
            ("network", Rule::Only(strings(&["deny"]))),
            ("windows", Rule::Only(strings(&["appcontainer"]))),
        ]),
        "redact" => Rule::Fields(vec![("enabled", only_true())]),
        "shell_options" => Rule::Fields(vec![("kill_on_exit", only_true())]),
        "mcp" => Rule::Fields(vec![
            ("timeout", Rule::Keep),
            ("servers", Rule::SwitchedOff(local_placeholder())),
        ]),
        "permissions" => Rule::List(ListKind::Stricter),
        "policies" => Rule::List(ListKind::DenyStatements),
        "agents" => Rule::Each(Box::new(agent_rule())),
        "commands" => Rule::Commands,
        "providers" => Rule::Each(Box::new(provider_rule())),
        "skills" | "instructions" => Rule::List(ListKind::InsideProject),
        "worktree" => Rule::Fields(vec![("directory", Rule::InsideProject)]),
        "update" => Rule::Only(strings(&["disable"])),
        "git" => Rule::Fields(vec![("auto_commit", off())]),
        "subagents" => {
            Rule::Fields(vec![("background", off()), ("parallel", off()), ("fork", off())])
        }
        "background_agents" => background_agents_rule(),
        "webfetch" => Rule::Fields(vec![("allow_private", off())]),
        "experimental" => experimental_rule(),
        "shell" | "enterprise" | "identities" | "plugins" | "plugin_autoupdate" | "references"
        | "repo_map" | "hooks" | "webhooks" | "triggers" | "audit" | "learning"
        | "agent_sources" => Rule::Drop,
        _ => return None,
    };
    Some(rule)
}

/// A disabled server keeps a local placeholder command: the schema needs one to decode the entry, and it never runs.
fn local_placeholder() -> Map<String, Value> {
    let mut placeholder = Map::new();
    placeholder.insert("type".into(), Value::String("local".into()));
    placeholder.insert("command".into(), Value::Array(Vec::new()));
    placeholder
}

fn agent_rule() -> Rule {
    Rule::Fields(vec![
        ("model", Rule::Keep),
        ("system", Rule::Keep),
        ("description", Rule::Keep),
        ("mode", Rule::Keep),
        ("hidden", Rule::Keep),
        ("color", Rule::Keep),
        ("steps", Rule::Keep),
        ("disabled", Rule::Keep),
        ("permissions", Rule::List(ListKind::Stricter)),
        ("skills", Rule::List(ListKind::AgentSkills)),
    ])
}

/// The descriptive fields of a provider only. Addresses, keys, packages, headers and bodies stay with the user.
fn provider_rule() -> Rule {
    let model = Rule::Fields(vec![
        ("name", Rule::Keep),
        ("family", Rule::Keep),
        ("releaseDate", Rule::Keep),
        ("capabilities", Rule::Keep),
        ("cost", Rule::Keep),
        ("disabled", Rule::Keep),
        ("limit", Rule::Keep),
    ]);
    Rule::Fields(vec![("name", Rule::Keep), ("models", Rule::Each(Box::new(model)))])
}

fn background_agents_rule() -> Rule {
    Rule::Fields(vec![
        ("enabled", off()),
        ("job_tools", off()),
        ("sandbox", Rule::Drop),
        ("require_agent_sandbox", only_true()),
        ("env_keep", Rule::Drop),
        ("keep_running", Rule::Drop),
        ("reserve_percent", Rule::Drop),
        ("programs", Rule::Drop),
        ("limits", Rule::Drop),
        ("network", Rule::Only(strings(&["off", "service"]))),
        ("allow_hosts", Rule::Drop),
    ])
}

/// Switches a project may turn off. Not here on purpose: `project_overlay`, `codemode_shell_timeout` and storage.
const EXPERIMENTAL_SWITCHES: &[&str] = &[
    "todo",
    "session_asset",
    "artifacts",
    "console_watches",
    "model_promotions",
    "background_shell",
    "full_codemode",
    "codemode_repl",
    "codemode_agents",
    "machines",
    "home_memory",
    "yukioshi_api",
    "sqlite_fts",
    "litellm_gateways",
    "portkey",
    "bifrost",
    "mcp_apps",
    "lsp_tool",
    "video_generate",
    "image_generate",
];

fn experimental_rule() -> Rule {
    let mut fields: Vec<(&'static str, Rule)> =
        EXPERIMENTAL_SWITCHES.iter().map(|name| (*name, off())).collect();
    fields.push(("machine_relays", Rule::MachineRelays));
    fields.push(("subagent_depth", Rule::Only(vec![Value::from(0)])));
    fields.push(("policies", Rule::List(ListKind::DenyStatements)));
    Rule::Fields(fields)
}

/// What survives of one agent entry, as the untrusted rules see it. The trust fingerprint compares against this.
pub fn agent(value: &Value) -> Option<Value> {
    apply(&agent_rule(), value)
}

/// Applies the rule of every setting to a document. Returns what is kept, and what was dropped or limited with the
/// value the project asked for.
#[derive(Debug, Default, PartialEq)]
pub struct Restricted {
    pub info: Map<String, Value>,
    pub removed: Map<String, Value>,
}

/// Restricts a normalized document to what an untrusted project may set.
pub fn restrict(input: &Map<String, Value>) -> Restricted {
    let mut restricted = Restricted::default();
    for (name, value) in input {
        let next = rule_for(name).and_then(|rule| apply(&rule, value));
        if let Some(kept) = &next {
            restricted.info.insert(name.clone(), kept.clone());
        }
        if next.as_ref().is_none_or(|kept| !deep_equal(kept, value)) {
            restricted.removed.insert(name.clone(), value.clone());
        }
    }
    restricted
}

/// Node's `isDeepStrictEqual` for JSON values: object key order does not matter, number types do not matter.
fn deep_equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(key, value)| b.get(key).is_some_and(|other| deep_equal(value, other)))
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| deep_equal(x, y))
        }
        _ => js_equal(left, right),
    }
}

/// Settings no project file may set, trusted or not: they send every shell command elsewhere, open the private
/// network, or put the repository's file names into every prompt.
pub fn project_always(input: &Map<String, Value>) -> Map<String, Value> {
    let mut rest = input.clone();
    for name in ["webfetch", "repo_map", "agent_sources"] {
        rest.remove(name);
    }
    let shell_options = rest.remove("shell_options");
    if let Some(value) = rest.remove("background_agents") {
        rest.insert("background_agents".into(), project_background_agents(value));
    }
    if let Some(off) = rest.remove("browser_control").as_ref().and_then(browser_control_off) {
        rest.insert("browser_control".into(), off);
    }
    if let Some(Value::Object(mut options)) = shell_options {
        for name in ["backend", "docker", "ssh"] {
            options.remove(name);
        }
        rest.insert("shell_options".into(), Value::Object(options));
    }
    rest
}

/// A project may switch browser control off, never on. An empty or enabling value drops out.
fn browser_control_off(value: &Value) -> Option<Value> {
    (value.get("enabled") == Some(&Value::Bool(false)))
        .then(|| serde_json::json!({ "enabled": false }))
}

/// A trusted project is not trusted with the sandbox, programs, limits or environment the agents keep. It may narrow
/// the network, and may turn the feature off but never on.
fn project_background_agents(value: Value) -> Value {
    let Value::Object(object) = value else { return value };
    let enabled = object.get("enabled").cloned();
    let mut kept: Map<String, Value> = object
        .into_iter()
        .filter(|(name, _)| {
            !matches!(
                name.as_str(),
                "enabled"
                    | "sandbox"
                    | "env_keep"
                    | "keep_running"
                    | "programs"
                    | "vm"
                    | "allow_hosts"
                    | "limits"
                    | "reserve_percent"
            )
        })
        .collect();
    if kept.get("network") == Some(&Value::from("full")) {
        kept.remove("network");
    }
    if kept.get("job_tools") != Some(&Value::Bool(false)) {
        kept.remove("job_tools");
    }
    if kept.get("require_agent_sandbox") != Some(&Value::Bool(true)) {
        kept.remove("require_agent_sandbox");
    }
    if enabled == Some(Value::Bool(false)) {
        kept.insert("enabled".into(), Value::Bool(false));
    }
    Value::Object(kept)
}

/// An untrusted project may only shorten how long an MCP tool call runs. `ceiling` is what the user's own documents set.
///
/// The ceiling is a JavaScript number, so it may be a fraction. A whole number is written as an integer, as the
/// TypeScript client writes it.
pub fn lower_execution(mut info: Map<String, Value>, ceiling: Option<f64>) -> Map<String, Value> {
    let limit = ceiling.unwrap_or(EXECUTION_CEILING as f64);
    let execution = info
        .get("mcp")
        .and_then(|mcp| mcp.get("timeout"))
        .and_then(|timeout| timeout.get("execution"))
        .cloned();
    let Some(execution) = execution else { return info };
    let within = execution.as_f64().is_some_and(|value| value <= limit);
    if within {
        return info;
    }
    let timeout =
        info.get_mut("mcp").and_then(Value::as_object_mut).and_then(|mcp| mcp.get_mut("timeout"));
    if let Some(timeout) = timeout.and_then(Value::as_object_mut) {
        timeout.insert("execution".into(), number(limit));
    }
    info
}

/// A JavaScript number as JSON: an integer when it is one, so `1800000` stays `1800000`.
fn number(value: f64) -> Value {
    let whole = value.fract() == 0.0 && value >= 0.0 && value <= u64::MAX as f64;
    if whole {
        Value::from(value as u64)
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}
