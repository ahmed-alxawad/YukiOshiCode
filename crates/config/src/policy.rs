//! The policy statements of the settings, and the decision each one makes. Port of `packages/core/src/managed-policy.ts`
//! (`statements`, `match`, `decision` and `integrationResource`).
//!
//! Statements come from every document. The document loaded first (managed settings, then the system folder) is
//! evaluated last, so its statement wins over any statement a user or a project writes for the same action and
//! resource. A user or a project therefore cannot loosen a managed rule.

use serde_json::Value;
use yukioshi_permission::wildcard;

use crate::load::Document;

/// One policy statement and the document it came from, in the order the decision looks at them.
#[derive(Debug, Clone, PartialEq)]
pub struct Statement {
    pub action: String,
    pub resource: String,
    pub effect: String,
    pub policy: Value,
}

/// Every statement of the documents, the earliest loaded last so that its statement is the one that decides.
pub fn statements(documents: &[Document]) -> Vec<Statement> {
    documents
        .iter()
        .rev()
        .flat_map(|document| {
            document.info.get("policies").and_then(Value::as_array).into_iter().flatten()
        })
        .filter_map(statement)
        .collect()
}

fn statement(policy: &Value) -> Option<Statement> {
    Some(Statement {
        action: policy.get("action")?.as_str()?.to_string(),
        resource: policy.get("resource")?.as_str()?.to_string(),
        effect: policy.get("effect").and_then(Value::as_str).unwrap_or("allow").to_string(),
        policy: policy.clone(),
    })
}

/// The last statement whose action is `action` and whose resource pattern matches `resource`.
pub fn matching<'a>(
    statements: &'a [Statement],
    action: &str,
    resource: &str,
    ignore_case: bool,
) -> Option<&'a Statement> {
    statements.iter().rev().find(|statement| {
        statement.action == action && wildcard::matches(resource, &statement.resource, ignore_case)
    })
}

/// The effect that decides `action` on `resource`. Nothing matching means `allow`, as in the TypeScript layer.
pub fn decision<'a>(
    statements: &'a [Statement],
    action: &str,
    resource: &str,
    ignore_case: bool,
) -> &'a str {
    matching(statements, action, resource, ignore_case)
        .map_or("allow", |statement| statement.effect.as_str())
}

/// The resource an integration's use is checked against: `<integration>#<account>` when an account backs it, else the
/// bare integration ID. `#` separates the two because integration IDs can be URLs.
pub fn integration_resource(integration_id: &str, account: Option<&str>) -> String {
    match account {
        Some(account) => format!("{integration_id}#{account}"),
        None => integration_id.to_string(),
    }
}
