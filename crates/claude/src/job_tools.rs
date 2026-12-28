//! The job tools for Claude Code: an MCP config file in the job's own folder, which only this user
//! can read, named on the command line. The secret is in the file, never in the arguments.

use std::ffi::OsString;

use yukioshi_agent_jobtools::{handover, secret::Secret};
use yukioshi_agent_protocol::{AgentError, SessionSpec};

const CONFIG_FILE: &str = "claude-mcp.json";

/// The arguments that give Claude its job tools, or none when the job has none. Writes the config
/// file, which a restart or a resume writes again.
pub(crate) fn args(spec: &SessionSpec) -> Result<Vec<OsString>, AgentError> {
    let Some(plan) = &spec.job_tools else { return Ok(Vec::new()) };
    let path = plan.folder.join(CONFIG_FILE);
    let config = handover::claude_config(
        &plan.program.to_string_lossy(),
        &plan.endpoint.to_string_lossy(),
        &Secret::new(plan.secret.clone()),
    );
    handover::write_private(&path, &config.to_string())?;
    let args = handover::claude_args(&path.to_string_lossy(), plan.child);
    Ok(args.into_iter().map(OsString::from).collect())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use yukioshi_agent_protocol::JobToolsPlan;

    use super::*;

    fn spec(plan: Option<JobToolsPlan>) -> SessionSpec {
        SessionSpec {
            isolation: Default::default(),
            resume_as: Default::default(),
            cwd: PathBuf::from("/work"),
            model: None,
            effort: None,
            policy: Default::default(),
            output_schema: None,
            resume: None,
            instructions: None,
            job_tools: plan,
        }
    }

    fn plan(folder: PathBuf, child: bool) -> JobToolsPlan {
        JobToolsPlan {
            program: PathBuf::from("/opt/yukioshi-agentd"),
            endpoint: folder.join("job-1.sock"),
            folder,
            secret: "s3cret-value".into(),
            child,
        }
    }

    #[test]
    fn two_jobs_in_one_project_keep_their_own_secrets_outside_the_project() {
        let root = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let parent_folder = root.path().join("job-parent");
        let child_folder = root.path().join("job-child");
        std::fs::create_dir_all(&parent_folder).unwrap();
        std::fs::create_dir_all(&child_folder).unwrap();
        let mut parent = plan(parent_folder.clone(), false);
        parent.secret = "parent-secret".into();
        let mut child = plan(child_folder.clone(), true);
        child.secret = "child-secret".into();
        let mut in_project = spec(Some(parent.clone()));
        in_project.cwd = project.path().to_path_buf();
        args(&in_project).unwrap();
        in_project.job_tools = Some(child.clone());
        args(&in_project).unwrap();
        assert!(
            std::fs::read_dir(project.path()).unwrap().next().is_none(),
            "nothing in the project"
        );
        let parent_text = std::fs::read_to_string(parent_folder.join(CONFIG_FILE)).unwrap();
        let child_text = std::fs::read_to_string(child_folder.join(CONFIG_FILE)).unwrap();
        assert!(parent_text.contains("parent-secret") && !parent_text.contains("child-secret"));
        assert!(child_text.contains("child-secret") && !child_text.contains("parent-secret"));
        std::fs::remove_dir_all(&parent_folder).unwrap();
        assert!(!parent_folder.join(CONFIG_FILE).exists(), "gone when the job folder is removed");
    }

    #[test]
    fn a_job_without_tools_gets_no_arguments() {
        assert!(args(&spec(None)).unwrap().is_empty());
    }

    #[test]
    fn a_child_reads_its_secret_from_a_private_file_and_gets_no_user_servers() {
        let dir = tempfile::tempdir().unwrap();
        let args = args(&spec(Some(plan(dir.path().to_path_buf(), true)))).unwrap();
        let text: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
        assert_eq!(text[0], "--mcp-config");
        assert_eq!(text[2], "--strict-mcp-config");
        assert!(!text.iter().any(|arg| arg.contains("s3cret-value")), "no secret in arguments");
        let file = dir.path().join(CONFIG_FILE);
        assert!(std::fs::read_to_string(&file).unwrap().contains("s3cret-value"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_resumed_job_writes_its_file_again_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        let first = plan(dir.path().to_path_buf(), false);
        args(&spec(Some(first.clone()))).unwrap();
        let again = args(&spec(Some(first))).unwrap();
        assert_eq!(again.len(), 2, "a user's job keeps its own servers: no strict flag");
    }
}
