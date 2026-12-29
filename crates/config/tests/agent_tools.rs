//! Ported from packages/core/test/config/agent-tools.test.ts: tool allow-lists and modes in agent front matter.

use serde_json::{Value, json};
use yukioshi_config::agent_tools::{permission_from_frontmatter, tool_permission};

fn permission(data: Value) -> Value {
    permission_from_frontmatter(data.as_object().expect("object"))
        .map_or(Value::Null, Value::Object)
}

#[test]
fn a_comma_separated_tools_string_denies_everything_then_allows_the_listed_tools() {
    assert_eq!(
        permission(json!({ "tools": "read, Write ,bash" })),
        json!({ "*": "deny", "read": "allow", "edit": "allow", "bash": "allow" })
    );
}

#[test]
fn an_unknown_tool_name_is_allowed_by_its_own_name_only() {
    let result = permission(json!({ "tools": ["Mystery Tool"] }));
    assert_eq!(result, json!({ "*": "deny", "mystery tool": "allow" }));
}

#[test]
fn disallowed_tools_deny_after_the_allow_list_and_win_over_an_explicit_allow() {
    assert_eq!(
        permission(json!({ "tools": "read", "disallowedTools": "read" })),
        json!({ "*": "deny", "read": "deny" })
    );
    assert_eq!(
        permission(json!({ "permission": { "bash": "allow" }, "disallowedTools": ["bash"] })),
        json!({ "bash": "deny" })
    );
}

#[test]
fn permission_mode_plan_denies_the_writing_tools_and_accept_edits_allows_edit() {
    let plan = permission(json!({ "permissionMode": "plan" }));
    assert_eq!(plan["edit"], "deny");
    assert_eq!(plan["bash"], "deny");
    assert_eq!(plan["read"], Value::Null);
    assert_eq!(
        permission(json!({ "permissionMode": " AcceptEdits " })),
        json!({ "edit": "allow" })
    );
}

#[test]
fn a_file_without_these_fields_gets_no_permission_rules() {
    assert_eq!(permission(json!({ "description": "plain" })), Value::Null);
    assert_eq!(permission(json!({ "permissionMode": "bypassPermissions" })), Value::Null);
}

#[test]
fn claude_tool_names_and_mcp_names_map_to_their_permission_keys() {
    assert_eq!(tool_permission("Read"), "read");
    assert_eq!(tool_permission("run_shell_command"), "bash");
    assert_eq!(tool_permission("mcp__Docs__Search"), "docs_search");
    assert_eq!(tool_permission("mcp__a-b__c.d"), "a-b_c_d");
    assert_eq!(tool_permission("mcp____x__y"), "x_y");
}
