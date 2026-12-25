//! The parameters of the requests the adapter sends. Every turn carries the full policy, because
//! the settings of a thread can differ after a restart (see the recording in the protocol notes).

use serde_json::{Map, Value, json};

use crate::route::SessionConfig;

/// Parameters of `thread/start` (`resume` false) and `thread/resume` (`resume` true).
pub fn thread_params(config: &SessionConfig, instructions: Option<&str>) -> Value {
    let mut params = Map::new();
    params.insert("cwd".into(), json!(config.cwd));
    params.insert("approvalPolicy".into(), json!(config.settings.approval_policy));
    params.insert("approvalsReviewer".into(), json!("user"));
    params.insert("sandbox".into(), json!(config.settings.sandbox_mode));
    insert_optional(&mut params, "model", config.model.as_deref().map(|m| json!(m)));
    insert_optional(&mut params, "developerInstructions", instructions.map(|text| json!(text)));
    Value::Object(params)
}

/// Parameters of `thread/resume` after a restart or when a session is reopened by id.
pub fn resume_params(thread: &str, config: &SessionConfig) -> Value {
    let mut params = thread_params(config, None);
    if let Value::Object(map) = &mut params {
        map.insert("threadId".into(), json!(thread));
        map.insert("excludeTurns".into(), json!(true));
    }
    params
}

/// Parameters of `turn/start`. Used for every message that starts a turn.
pub fn turn_params(thread: &str, text: &str, config: &SessionConfig) -> Value {
    let mut params = Map::new();
    params.insert("threadId".into(), json!(thread));
    params.insert("input".into(), json!([{"type": "text", "text": text}]));
    params.insert("cwd".into(), json!(config.cwd));
    params.insert("approvalPolicy".into(), json!(config.settings.approval_policy));
    params.insert("approvalsReviewer".into(), json!("user"));
    params.insert("sandboxPolicy".into(), config.settings.sandbox_policy.clone());
    insert_optional(&mut params, "model", config.model.as_deref().map(|m| json!(m)));
    insert_optional(&mut params, "effort", config.effort.as_deref().map(|e| json!(e)));
    insert_optional(&mut params, "outputSchema", config.output_schema.clone());
    Value::Object(params)
}

fn insert_optional(params: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        params.insert(key.into(), value);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use yukioshi_agent_protocol::{Policy, ProjectRoot};

    use super::*;
    use crate::policy::settings_for;

    fn config(schema: Option<Value>) -> SessionConfig {
        let policy = Policy::default();
        let cwd = PathBuf::from("/w");
        SessionConfig {
            settings: settings_for(&policy, &cwd),
            project: ProjectRoot::new("/w", "/w"),
            cwd,
            model: None,
            effort: Some("low".into()),
            output_schema: schema,
            policy,
        }
    }

    #[test]
    fn every_turn_carries_the_policy_and_the_reviewer() {
        let params = turn_params("t", "hi", &config(None));
        assert_eq!(params["approvalPolicy"], json!("untrusted"));
        assert_eq!(params["approvalsReviewer"], json!("user"));
        assert_eq!(params["sandboxPolicy"]["type"], json!("workspaceWrite"));
        assert_eq!(params["input"][0]["text"], json!("hi"));
        assert!(params.get("outputSchema").is_none());
        assert_eq!(params["effort"], json!("low"));
    }

    #[test]
    fn output_schema_is_sent_only_when_asked() {
        let schema = json!({"type": "object"});
        let params = turn_params("t", "hi", &config(Some(schema.clone())));
        assert_eq!(params["outputSchema"], schema);
    }

    #[test]
    fn resume_asks_for_no_history_and_names_the_thread() {
        let params = resume_params("thr", &config(None));
        assert_eq!(params["threadId"], json!("thr"));
        assert_eq!(params["excludeTurns"], json!(true));
        assert_eq!(params["sandbox"], json!("workspace-write"));
    }
}
