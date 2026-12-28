//! The parameters of the requests the adapter sends. Every turn carries the full policy, because
//! the settings of a thread can differ after a restart (see the recording in the protocol notes).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::route::SessionConfig;

/// Most threads asked for in one `thread/list` call. The newest come first.
const LIST_LIMIT: u64 = 50;

/// Parameters of `thread/list`: the newest threads of one working folder, not archived.
pub fn list_params(folder: &Path) -> Value {
    json!({
        "cwd": folder,
        "archived": false,
        "sortKey": "updated_at",
        "sortDirection": "desc",
        "limit": LIST_LIMIT,
    })
}

/// Parameters of `thread/start` (`resume` false) and `thread/resume` (`resume` true).
pub fn thread_params(config: &SessionConfig, instructions: Option<&str>) -> Value {
    let mut params = Map::new();
    params.insert("cwd".into(), json!(config.cwd));
    params.insert("approvalPolicy".into(), json!(config.settings.approval_policy));
    params.insert("approvalsReviewer".into(), json!("user"));
    params.insert("sandbox".into(), json!(config.settings.sandbox_mode));
    insert_optional(&mut params, "model", config.model.as_deref().map(|m| json!(m)));
    insert_optional(&mut params, "developerInstructions", instructions.map(|text| json!(text)));
    if let Some(overrides) = thread_config(config) {
        params.insert("config".into(), overrides);
    }
    Value::Object(params)
}

/// The thread-level configuration: the folder and network settings of the policy, and the job
/// tools of the job. The app-server reports the folder settings back, so its reply can be checked.
fn thread_config(config: &SessionConfig) -> Option<Value> {
    let mut merged = Map::new();
    if let Some(Value::Object(workspace)) = workspace_overrides(&config.settings.sandbox_policy) {
        merged.extend(workspace);
    }
    if let Some(Value::Object(tools)) = &config.job_config {
        merged.extend(tools.clone());
    }
    (!merged.is_empty()).then_some(Value::Object(merged))
}

/// The folder and network settings of a `workspace-write` policy, as thread-level configuration.
fn workspace_overrides(policy: &Value) -> Option<Value> {
    if policy.get("type") != Some(&json!("workspaceWrite")) {
        return None;
    }
    Some(json!({
        "sandbox_workspace_write": {
            "writable_roots": policy.get("writableRoots").cloned().unwrap_or_else(|| json!([])),
            "network_access": policy.get("networkAccess").cloned().unwrap_or(json!(false)),
            "exclude_slash_tmp": policy.get("excludeSlashTmp").cloned().unwrap_or(json!(false)),
            "exclude_tmpdir_env_var": policy.get("excludeTmpdirEnvVar").cloned().unwrap_or(json!(false)),
        }
    }))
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

    use yukioshi_agent_protocol::{Access, Network, Policy};

    use super::*;
    use crate::policy::settings_for;

    /// A session of the default policy, in an outer sandbox that enforces the network.
    fn config(schema: Option<Value>) -> SessionConfig {
        config_for(&Policy::default(), true, schema)
    }

    fn config_for(policy: &Policy, sandboxed: bool, schema: Option<Value>) -> SessionConfig {
        let cwd = PathBuf::from("/w");
        SessionConfig {
            job_config: None,
            settings: settings_for(policy, &cwd, sandboxed),
            cwd,
            model: None,
            effort: Some("low".into()),
            output_schema: schema,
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
    fn a_thread_names_its_folder_and_network_settings_in_its_configuration() {
        let params = thread_params(&config(None), None);
        let overrides = &params["config"]["sandbox_workspace_write"];
        assert_eq!(overrides["writable_roots"], json!(["/w"]));
        // The default level is `service`, which codex may use inside the outer sandbox.
        assert_eq!(overrides["network_access"], json!(true));
        assert_eq!(overrides["exclude_slash_tmp"], json!(true));
        assert_eq!(overrides["exclude_tmpdir_env_var"], json!(true));
    }

    #[test]
    fn a_job_with_tools_gets_its_own_server_and_secret_in_its_thread() {
        let mut session = config(None);
        session.job_config = Some(json!({"mcp_servers.yukioshi-jobs.command": "/bin/agentd"}));
        for params in [thread_params(&session, None), resume_params("thr", &session)] {
            assert_eq!(params["config"]["mcp_servers.yukioshi-jobs.command"], json!("/bin/agentd"));
            assert_eq!(
                params["config"]["sandbox_workspace_write"]["writable_roots"],
                json!(["/w"])
            );
        }
    }

    #[test]
    fn service_without_the_outer_sandbox_is_off_in_codex() {
        let params = thread_params(&config_for(&Policy::default(), false, None), None);
        assert_eq!(params["config"]["sandbox_workspace_write"]["network_access"], json!(false));
    }

    #[test]
    fn the_network_level_sets_codex_switch_with_and_without_the_sandbox() {
        let cases = [
            (Network::Full, false, true),
            (Network::Full, true, true),
            (Network::Service, true, true),
            (Network::Service, false, false),
            (Network::Off, true, false),
            (Network::Off, false, false),
        ];
        for (network, sandboxed, expected) in cases {
            let policy = Policy { access: Access::Project, network, ..Policy::default() };
            let params = thread_params(&config_for(&policy, sandboxed, None), None);
            let switch = &params["config"]["sandbox_workspace_write"]["network_access"];
            assert_eq!(*switch, json!(expected), "{network:?} with sandbox {sandboxed}");
        }
    }

    #[test]
    fn a_job_without_tools_sends_no_server() {
        let params = thread_params(&config(None), None);
        assert!(params["config"].get("mcp_servers.yukioshi-jobs.command").is_none());
    }

    #[test]
    fn a_read_only_thread_sends_no_workspace_configuration() {
        let policy = Policy { access: Access::ReadOnly, ..Policy::default() };
        let mut session = config(None);
        session.settings = settings_for(&policy, &session.cwd, true);
        assert!(thread_params(&session, None).get("config").is_none());
    }

    #[test]
    fn resume_asks_for_no_history_and_names_the_thread() {
        let params = resume_params("thr", &config(None));
        assert_eq!(params["threadId"], json!("thr"));
        assert_eq!(params["excludeTurns"], json!(true));
        assert_eq!(params["sandbox"], json!("workspace-write"));
    }
}
