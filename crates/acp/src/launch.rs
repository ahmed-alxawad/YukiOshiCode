use std::{collections::BTreeMap, ffi::OsString, path::Path, path::PathBuf};

use serde_json::json;
use yukioshi_agent_protocol::AgentKind;

/// Whether `agy acp` asks before each command, file change and network access. Not proven yet:
/// the real run in reports/backend-2026-12/tasks/agy-1-report.md has to show it. Until then a job
/// is refused unless its policy already allows all three (see `adapter.rs`).
pub const ANTIGRAVITY_ASKS: bool = false;

/// The ACP mode that makes `agy acp` ask before commands, file writes and web reads. In its
/// settings this is the empty `agentMode`; an omitted mode means auto. The id is not in the docs,
/// so the session must offer it, or the job fails.
pub const ANTIGRAVITY_ASK_MODE: &str = "default";

/// How to start one ACP program and how to read its quota.
#[derive(Debug, Clone)]
pub struct Launch {
    pub kind: AgentKind,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Arguments that print the remaining quota, when the program has such a command.
    pub usage_args: Option<Vec<OsString>>,
    /// Variables the backend removes from the child's environment.
    pub env_remove: Vec<String>,
    /// Whether the program asks before it runs a command, changes a file or uses the network.
    /// When false, a job is refused unless its policy allows everything, or the sandbox is on and
    /// the job is read-only or project-only without rules the sandbox cannot enforce.
    pub asks_before_actions: bool,
    /// The mode the session is set to, so that the program asks. Used only when it asks.
    pub ask_mode: Option<&'static str>,
    /// Whether the agent sandbox confines this program's jobs and is working on this system. The
    /// engine sets it from the user's sandbox setting; a job without it never runs unasked.
    pub sandboxed: bool,
    /// Variables the backend sets for the child, on top of its environment. Used only by the asking
    /// setup, see `opencode_asking`.
    pub env_set: BTreeMap<String, String>,
}

impl Launch {
    /// `agy acp` with the sandbox on. Sessions run in one process; the sandbox is a launch flag.
    pub fn antigravity(program: PathBuf, env_remove: Vec<String>) -> Self {
        Self {
            kind: AgentKind::Antigravity,
            program,
            args: vec!["acp".into(), "--sandbox".into()],
            usage_args: Some(vec!["usage".into()]),
            env_remove,
            asks_before_actions: ANTIGRAVITY_ASKS,
            ask_mode: Some(ANTIGRAVITY_ASK_MODE),
            sandboxed: false,
            env_set: BTreeMap::new(),
        }
    }

    /// `opencode acp`. OpenCode does not report its quota over ACP. No ask mode is set, and the
    /// user's or the project's OpenCode config can allow actions without asking, so a job that
    /// is not allowed everything is refused until a real run shows the ask (see `adapter.rs`).
    pub fn opencode(program: PathBuf, env_remove: Vec<String>) -> Self {
        Self {
            kind: AgentKind::Opencode,
            program,
            args: vec!["acp".into()],
            usage_args: None,
            env_remove,
            asks_before_actions: false,
            ask_mode: None,
            sandboxed: false,
            env_set: BTreeMap::new(),
        }
    }

    /// `opencode acp` set up so that every tool with effects asks over ACP, and nothing else decides
    /// first. The configuration comes only from the environment of this one process, never from a
    /// file. The user's and the project's OpenCode config are left out, because their agent rules
    /// are applied after the ask rule and could allow an action again; `config_dir` is a folder
    /// that holds no config. Saved approvals are left out too: they would settle an ask silently,
    /// so the process keeps its database in memory.
    pub fn opencode_asking(program: PathBuf, env_remove: Vec<String>, config_dir: &Path) -> Self {
        Self {
            asks_before_actions: true,
            env_set: opencode_ask_env(config_dir),
            ..Self::opencode(program, env_remove)
        }
    }

    /// The asking setup when the installed program is a version whose asking was tested live, else
    /// the plain launch, which refuses restricted jobs. The version is read from `--version`; a
    /// program that does not answer counts as unknown.
    pub fn opencode_for(program: PathBuf, config_dir: &Path) -> Self {
        let tested =
            std::process::Command::new(&program).arg("--version").output().is_ok_and(|out| {
                out.status.success() && opencode_version_asks(&String::from_utf8_lossy(&out.stdout))
            });
        if tested {
            Self::opencode_asking(program, Vec::new(), config_dir)
        } else {
            Self::opencode(program, Vec::new())
        }
    }

    /// The same launch, with the sandbox state the engine knows.
    pub fn with_sandbox(mut self, on: bool) -> Self {
        self.sandboxed = on;
        self
    }
}

/// The OpenCode versions whose asking setup was run live (tests/live_opencode.rs). Any other version
/// is not trusted to ask, so it is refused for restricted jobs.
const OPENCODE_ASKING_VERSIONS: &[&str] = &["2.6.7"];

/// Whether the output of `opencode --version` (`opencode v2.6.7`) names a tested version.
pub fn opencode_version_asks(output: &str) -> bool {
    let version = output.trim().rsplit(' ').next().unwrap_or_default().trim_start_matches('v');
    OPENCODE_ASKING_VERSIONS.contains(&version)
}

/// The notice that an asking OpenCode job gets once per session: the tools denied in
/// `opencode_ask_env` are missing, so the user knows why a job does not use them. Its names must
/// match those denies (see the test).
pub const OPENCODE_TOOLS_NOTICE: &str = "this job runs OpenCode without the subagent, execute and \
    websearch tools: OpenCode does not ask before them, so they are denied for the job";

/// The environment of an asking OpenCode process. The installed build reads the `OPENCODE_*` names,
/// the YukiOshi fork reads the `YUKIOSHI_*` ones; each ignores the other's, so both are set.
/// `permission: {"*": "ask"}` is the rule for every action.
fn opencode_ask_env(config_dir: &Path) -> BTreeMap<String, String> {
    // Tools that the live run showed do not ask are denied from outside: `execute` runs a program
    // whose calls are not each asked, `subagent` starts a run with its own tools, and `websearch`
    // reaches outside the machine (it is not tested). A denied tool is not offered to the model.
    let config = json!({ "permission": {
        "*": "ask", "execute": "deny", "subagent": "deny", "websearch": "deny"
    } })
    .to_string();
    let dir = config_dir.to_string_lossy().into_owned();
    let mut env = BTreeMap::new();
    for prefix in ["OPENCODE", "YUKIOSHI"] {
        env.insert(format!("{prefix}_CONFIG_CONTENT"), config.clone());
        env.insert(format!("{prefix}_CONFIG_DIR"), dir.clone());
        env.insert(format!("{prefix}_DB"), ":memory:".to_string());
    }
    env.insert("OPENCODE_DISABLE_PROJECT_CONFIG".into(), "1".into());
    env.insert("OPENCODE_DISABLE_CLAUDE_CODE".into(), "1".into());
    env.insert("YUKIOSHI_CONFIG_PROJECT_DISABLE".into(), "1".into());
    env.insert("YUKIOSHI_DISABLE_CLAUDE_CODE".into(), "1".into());
    env
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn only_the_tested_opencode_version_is_trusted_to_ask() {
        assert!(opencode_version_asks("opencode v2.6.7\n"));
        assert!(!opencode_version_asks("opencode v2.6.8"));
        assert!(!opencode_version_asks("opencode v2.6.70"));
        assert!(!opencode_version_asks("2.6.7 beta"));
        assert!(!opencode_version_asks(""));
    }

    #[test]
    fn the_asking_setup_makes_every_action_ask_and_leaves_out_every_other_source() {
        let launch =
            Launch::opencode_asking(PathBuf::from("/bin/true"), Vec::new(), Path::new("/c"));
        assert!(launch.asks_before_actions);
        let env = &launch.env_set;
        for name in ["OPENCODE_CONFIG_CONTENT", "YUKIOSHI_CONFIG_CONTENT"] {
            let content: Value = serde_json::from_str(&env[name]).expect("json");
            assert_eq!(content["permission"]["*"], "ask", "{name}");
            for tool in ["execute", "subagent", "websearch"] {
                assert_eq!(content["permission"][tool], "deny", "{name} {tool}");
            }
        }
        assert_eq!(env["YUKIOSHI_CONFIG_DIR"], "/c");
        assert_eq!(env["OPENCODE_CONFIG_DIR"], "/c");
        assert_eq!(env["OPENCODE_DISABLE_PROJECT_CONFIG"], "1");
        assert_eq!(env["YUKIOSHI_CONFIG_PROJECT_DISABLE"], "1");
        // Saved approvals would settle an ask silently, so the database is kept in memory.
        assert_eq!(env["OPENCODE_DB"], ":memory:");
        assert_eq!(env["YUKIOSHI_DB"], ":memory:");
    }

    #[test]
    fn the_notice_names_exactly_the_tools_that_the_asking_setup_denies() {
        let env = opencode_ask_env(Path::new("/c"));
        let content: Value = serde_json::from_str(&env["OPENCODE_CONFIG_CONTENT"]).expect("json");
        let denied: Vec<&str> = content["permission"]
            .as_object()
            .expect("an object")
            .iter()
            .filter(|(_, effect)| *effect == "deny")
            .map(|(tool, _)| tool.as_str())
            .collect();
        assert_eq!(denied.len(), 3, "{denied:?}");
        for tool in denied {
            assert!(OPENCODE_TOOLS_NOTICE.contains(tool), "{tool} is not in the notice");
        }
    }

    #[test]
    fn a_plain_launch_sets_no_environment_and_does_not_ask() {
        let launch = Launch::opencode(PathBuf::from("/bin/true"), Vec::new());
        assert!(!launch.asks_before_actions);
        assert!(launch.env_set.is_empty());
        assert!(!launch.sandboxed);
    }
}
