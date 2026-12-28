//! How each agent is told about the job server. The secret never goes on a command line, and
//! each route says where it is seen.

use yukioshi_agent_jobtools::handover::{
    ENDPOINT_ENV, SECRET_ENV, acp_servers, claude_args, claude_config, codex_args,
    codex_thread_config,
};
use yukioshi_agent_jobtools::secret::Secret;

#[test]
fn claude_config_holds_the_secret_for_a_0600_file_only() {
    let secret = Secret::new("abc123".into());
    let config = claude_config("/opt/yukioshi/agentd", "/run/yukioshi.sock", &secret).to_string();
    assert!(config.contains("\"YUKIOSHI_JOB_SECRET\":\"abc123\""));
    assert!(config.contains("\"job-tools\""));
}

#[test]
fn strict_mode_is_for_child_jobs_only() {
    assert_eq!(
        claude_args("/tmp/job.json", true),
        ["--mcp-config", "/tmp/job.json", "--strict-mcp-config"]
    );
    assert_eq!(claude_args("/tmp/job.json", false), ["--mcp-config", "/tmp/job.json"]);
}

#[test]
fn secret_is_never_printed_by_debug() {
    let text = format!("{:?}", Secret::new("abc123".into()));
    assert!(!text.contains("abc123"));
}

#[test]
fn codex_overrides_are_toml_and_keep_windows_paths_intact() {
    let args = codex_args(r"C:\Program Files\YukiOshi\agentd.exe", "\\\\.\\pipe\\yukioshi \"x\"");
    assert_eq!(args.len() % 2, 0, "every -c has a value");
    assert!(args.iter().all(|a| {
        a == "-c"
            || a.starts_with("mcp_servers.yukioshi-jobs.")
            || a.starts_with("shell_environment_policy.")
    }));
    let command = args.iter().find(|a| a.contains(".command=")).expect("command");
    assert_eq!(
        command,
        r#"mcp_servers.yukioshi-jobs.command="C:\\Program Files\\YukiOshi\\agentd.exe""#
    );
    assert!(
        args.iter().any(|a| a == r#"mcp_servers.yukioshi-jobs.env_vars=["YUKIOSHI_JOB_SECRET"]"#)
    );
    assert!(
        args.iter().any(|a| a == r#"shell_environment_policy.exclude=["YUKIOSHI_JOB_SECRET"]"#)
    );
    assert!(args.iter().any(|a| a.contains("default_tools_approval_mode=\"approve\"")));
    assert!(
        args.iter()
            .any(|a| a.starts_with(&format!("mcp_servers.yukioshi-jobs.env={{ {ENDPOINT_ENV} =")))
    );
    assert!(
        !args.iter().any(|a| a.contains("abc")),
        "codex gets the secret from its environment only"
    );
}

#[test]
fn acp_passes_the_secret_as_a_value_in_the_connection() {
    let servers = acp_servers("/opt/agentd", "/run/sock", &Secret::new("abc123".into()));
    let entry = &servers[0];
    assert_eq!(entry["name"], "yukioshi-jobs");
    assert_eq!(entry["env"][0]["name"], SECRET_ENV);
    assert_eq!(entry["env"][0]["value"], "abc123");
    assert_eq!(entry["args"][0], "job-tools");
}

#[test]
fn codex_thread_config_carries_this_jobs_endpoint_and_secret() {
    let config =
        codex_thread_config("/bin/agentd", "/data/job.sock", &Secret::new("s3cret".into()));
    let env = &config["mcp_servers.yukioshi-jobs.env"];
    assert_eq!(env[SECRET_ENV], serde_json::json!("s3cret"));
    assert_eq!(env[ENDPOINT_ENV], serde_json::json!("/data/job.sock"));
    assert_eq!(config["shell_environment_policy.exclude"], serde_json::json!([SECRET_ENV]));
}
