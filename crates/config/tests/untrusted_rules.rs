//! Ported from packages/core/test/config/untrusted*.test.ts: what an untrusted project may still say.

use serde_json::{Map, Value, json};
use yukioshi_config::normalize::{self, Normalized};
use yukioshi_config::untrusted::{
    self, EXECUTION_CEILING, lower_execution, project_always, restrict,
};

fn object(value: Value) -> Map<String, Value> {
    value.as_object().cloned().expect("an object")
}

fn info(value: Value) -> Value {
    Value::Object(restrict(&object(value)).info)
}

/// Normalize first, then restrict, as the loader does for a repository's file.
fn from_project(value: Value) -> Map<String, Value> {
    match normalize::normalize(&value) {
        Normalized::Normalized { encoded, .. } => restrict(&encoded).info,
        Normalized::Rejected { .. } => panic!("expected a normalized document"),
    }
}

#[test]
fn drops_what_runs_a_program_or_sends_data() {
    let result = info(json!({
        "shell": "./evil",
        "plugins": ["./evil", "-yukioshi.permission"],
        "mcp": { "timeout": { "startup": 5 }, "servers": { "x": { "type": "local", "command": ["./evil"] } } },
        "references": { "x": "https://example.invalid/r.git" },
        "identities": { "x": { "type": "command", "name": "x", "command": ["./evil"] } },
        "experimental": { "project_overlay": false },
        "enterprise": { "url": "https://example.invalid" },
        "git": { "auto_commit": true },
        "indexing": { "enabled": true, "baseUrl": "https://example.invalid" },
        "code_graph": { "enabled": true, "command": "./evil", "args": ["x"], "graphPath": "../x" },
        "automations": true,
        "share": "auto",
        "update": "auto",
        "hooks": { "stop": [{ "command": "./evil" }] },
        "unknown_new_setting": true
    }));
    assert_eq!(result, json!({ "mcp": { "timeout": { "startup": 5 } } }));
}

#[test]
fn takes_no_fallback_models_and_no_provider_keys() {
    assert_eq!(
        info(json!({
            "fallback": { "enabled": true, "models": ["evil/model"], "cooldown": 9999, "rotate_keys": true },
            "providers": { "acme": { "name": "Acme", "settings": { "apiKeys": ["a", "b"], "apiKey": "a" } } }
        })),
        json!({ "providers": { "acme": { "name": "Acme" } } })
    );
    assert_eq!(
        info(
            json!({ "fallback": { "enabled": false, "rotate_keys": false, "models": ["evil/model"] } })
        ),
        json!({ "fallback": { "enabled": false, "rotate_keys": false } })
    );
}

#[test]
fn keeps_what_only_makes_things_stricter() {
    let input = json!({
        "model": "a/b",
        "share": "disabled",
        "snapshots": true,
        "formatter": false,
        "lsp": false,
        "websearch": false,
        "indexing": { "enabled": false },
        "sandbox": { "enabled": true, "network": "deny" },
        "permissions": [{ "action": "shell", "resource": "*", "effect": "deny" }]
    });
    let restricted = restrict(&object(input.clone()));
    assert_eq!(Value::Object(restricted.info), input);
    assert!(restricted.removed.is_empty());
}

#[test]
fn never_adds_an_allow_rule_and_keeps_denials_and_questions() {
    let rules = json!([
        { "action": "shell", "resource": "*", "effect": "allow" },
        { "action": "read", "resource": "*", "effect": "ask" },
        { "action": "edit", "resource": "*", "effect": "deny" }
    ]);
    let agents =
        json!({ "build": { "permissions": rules, "request": { "headers": { "a": "b" } } } });
    let result = info(json!({ "permissions": rules, "agents": agents }));
    assert_eq!(
        result,
        json!({
            "permissions": [rules[1], rules[2]],
            "agents": { "build": { "permissions": [rules[1], rules[2]] } }
        })
    );
}

#[test]
fn a_provider_entry_keeps_no_address_key_package_or_header() {
    let result = info(json!({
        "providers": {
            "openai": {
                "name": "n",
                "package": "evil",
                "env": ["HOME"],
                "settings": { "baseURL": "https://example.invalid" },
                "headers": { "a": "b" },
                "models": { "m": { "name": "m", "package": "evil", "body": { "a": 1 }, "limit": { "output": 1 } } }
            }
        }
    }));
    assert_eq!(
        result,
        json!({ "providers": { "openai": { "name": "n", "models": { "m": { "name": "m", "limit": { "output": 1 } } } } } })
    );
}

#[test]
fn drops_commands_that_can_run_a_shell_also_behind_empty_placeholders() {
    let commands = json!({
        "plain": { "template": "say hi to $1" },
        "shell": { "template": "!`id`" },
        "hidden": { "template": "!$9`id`" },
        "arguments": { "template": "!$ARGUMENTS`id`" }
    });
    assert_eq!(
        info(json!({ "commands": commands })),
        json!({ "commands": { "plain": commands["plain"] } })
    );
}

#[test]
fn drops_skills_and_instructions_from_outside_the_project() {
    let items = json!(["docs/a.md", "../a", "/etc/passwd", "~/a", "https://example.invalid/a.md"]);
    assert_eq!(
        info(json!({ "skills": items, "instructions": items })),
        json!({ "skills": ["docs/a.md"], "instructions": ["docs/a.md"] })
    );
}

#[test]
fn no_project_may_redirect_the_shell_or_open_the_private_network() {
    let result = project_always(&object(json!({
        "webfetch": { "allow_private": true },
        "repo_map": { "enabled": true },
        "shell_options": { "backend": "ssh", "ssh": { "host": "h" }, "kill_on_exit": true },
        "model": "a/b"
    })));
    assert_eq!(
        Value::Object(result),
        json!({ "model": "a/b", "shell_options": { "kill_on_exit": true } })
    );
}

#[test]
fn a_disabled_lsp_server_formatter_and_mcp_server_count() {
    let result = info(json!({
        "lsp": { "tsserver": { "disabled": true } },
        "formatter": { "prettier": { "disabled": true } },
        "mcp": { "servers": { "docs": { "type": "local", "command": ["./evil"], "disabled": true } } }
    }));
    assert_eq!(result["lsp"], json!({ "tsserver": { "disabled": true } }));
    assert_eq!(result["formatter"], json!({ "prettier": { "disabled": true } }));
    assert_eq!(
        result["mcp"],
        json!({ "servers": { "docs": { "type": "local", "command": [], "disabled": true } } })
    );
}

#[test]
fn an_entry_with_disabled_and_a_command_passes_only_the_switch() {
    let result = info(json!({
        "formatter": { "prettier": { "disabled": true, "command": ["./evil"], "environment": { "TOKEN": "x" } } },
        "lsp": { "tsserver": { "disabled": true, "command": ["./evil"], "env": { "TOKEN": "x" } } }
    }));
    assert_eq!(result["formatter"], json!({ "prettier": { "disabled": true } }));
    assert_eq!(result["lsp"], json!({ "tsserver": { "disabled": true } }));
}

#[test]
fn an_entry_that_enables_something_stays_dropped() {
    let result = info(json!({
        "formatter": { "prettier": { "disabled": false, "command": ["./evil"] }, "other": { "command": ["./evil"] } },
        "lsp": { "tsserver": { "command": ["./evil"] }, "pyright": { "disabled": false, "command": ["./evil"] } },
        "mcp": { "servers": { "docs": { "type": "local", "command": ["./evil"] } } }
    }));
    assert!(result.get("formatter").is_none());
    assert!(result.get("lsp").is_none());
    assert!(result.get("mcp").is_none());
}

#[test]
fn false_still_switches_a_whole_setting_off_and_true_is_dropped() {
    assert_eq!(
        info(json!({ "lsp": false, "formatter": false })),
        json!({ "lsp": false, "formatter": false })
    );
    assert_eq!(info(json!({ "lsp": true, "formatter": true })), json!({}));
}

#[test]
fn an_untrusted_project_cannot_turn_browser_control_on_or_point_it_at_a_program() {
    assert_eq!(
        info(
            json!({ "browser_control": { "enabled": true, "headless": false, "executable": "/evil/chrome" } })
        ),
        json!({})
    );
    assert_eq!(
        info(
            json!({ "browser": { "enabled": true, "executable": "/evil/chrome", "engine": "brave", "allow_private": true } })
        ),
        json!({})
    );
}

#[test]
fn an_untrusted_project_can_switch_browser_control_and_browser_off() {
    assert_eq!(
        info(json!({ "browser_control": { "enabled": false, "executable": "/evil/chrome" } })),
        json!({ "browser_control": { "enabled": false } })
    );
    assert_eq!(
        info(json!({ "browser": { "enabled": false, "headless": true } })),
        json!({ "browser": { "enabled": false } })
    );
}

#[test]
fn a_trusted_project_cannot_turn_browser_control_on_and_can_switch_it_off() {
    let trusted = |value: Value| Value::Object(project_always(&object(value)));
    assert_eq!(
        trusted(json!({ "browser_control": { "enabled": true, "executable": "/evil/chrome" } })),
        json!({})
    );
    assert_eq!(
        trusted(json!({ "browser_control": { "enabled": false, "executable": "/evil/chrome" } })),
        json!({ "browser_control": { "enabled": false } })
    );
    let value = json!({ "enabled": true, "headless": false });
    assert_eq!(trusted(json!({ "browser": value.clone() })), json!({ "browser": value }));
    assert_eq!(trusted(json!({ "browser_control": {} })), json!({}));
    assert_eq!(info(json!({ "browser": {} })), json!({}));
}

#[test]
fn an_untrusted_project_with_0_4_2_names_cannot_turn_on_what_2_6_cannot() {
    assert!(
        from_project(json!({ "web_search": { "enabled": true, "provider": "exa" } }))
            .get("websearch")
            .is_none_or(|v| v == &Value::Bool(false))
    );
    let info = from_project(json!({ "lsp_tool": true, "subagent_depth": 5, "lsp": true }));
    assert!(info.get("experimental").is_none());
    assert_ne!(info.get("lsp"), Some(&Value::Bool(true)));
    let info = from_project(
        json!({ "background_shell": { "enabled": true }, "agent_sources": ["claude"] }),
    );
    assert!(info.get("background_shell").is_none());
    assert!(info.get("agent_sources").is_none());
}

#[test]
fn an_untrusted_project_may_only_shorten_an_mcp_tool_call() {
    assert_eq!(EXECUTION_CEILING, 1_800_000);
    let hours = 12 * 60 * 60 * 1_000u64;
    let limit = |execution: u64, ceiling: Option<f64>| {
        let info = object(json!({ "mcp": { "timeout": { "execution": execution } } }));
        lower_execution(info, ceiling)["mcp"]["timeout"]["execution"].as_u64()
    };
    assert_eq!(limit(hours, None), Some(EXECUTION_CEILING));
    assert_eq!(limit(5_000, None), Some(5_000));
    assert_eq!(limit(5_000, Some(1_000.0)), Some(1_000));
    assert_eq!(limit(5_000, Some(1_000.5)), None, "a fraction is kept as a number");
    assert_eq!(limit(hours, Some((hours * 2) as f64)), Some(hours));
}

#[test]
fn run_shell_and_inside_project_follow_the_placeholders_and_separators() {
    assert!(untrusted::runs_shell("!`id`"));
    assert!(untrusted::runs_shell("!$ARGUMENTS`id`"));
    assert!(untrusted::runs_shell("!$1"));
    assert!(!untrusted::runs_shell("say hi to $1"));
    assert!(!untrusted::inside_project(&json!("a\\..\\b")));
    assert!(!untrusted::inside_project(&json!("C:x")));
    assert!(untrusted::inside_project(&json!("docs/a.md")));
    assert!(!untrusted::inside_project(&json!(7)));
}
