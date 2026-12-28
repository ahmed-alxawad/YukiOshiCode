//! The folders each agent keeps in its own configuration and state, and what the agent may change
//! in each. From the agents' notes in reports/backend-2026-12/research_notes/Agent CLI command
//! reference and the Codex source. Everything not listed as writable stays read-only: a
//! configuration file, hook, plugin or skill changed by a job would run outside the sandbox the
//! next time the user starts that agent by hand.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use yukioshi_agent_protocol::{Access, AgentKind, Network};

use crate::profile::TargetKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
    Antigravity,
    OpenCode,
    /// Any other program: it gets no agent folder at all.
    Other,
}

const ALL: [Agent; 4] = [Agent::Claude, Agent::Codex, Agent::Antigravity, Agent::OpenCode];

/// Where an agent's folders may sit when the environment moves them.
#[derive(Debug, Clone, Default)]
pub struct Homes {
    pub codex_home: Option<PathBuf>,
    pub xdg_data: Option<PathBuf>,
    pub xdg_config: Option<PathBuf>,
    pub xdg_state: Option<PathBuf>,
    pub xdg_cache: Option<PathBuf>,
    /// `YUKIOSHI_CONFIG_DIR`, which moves the config folder of YukiOshi's local server.
    pub yukioshi_config: Option<PathBuf>,
    /// `PLAYWRIGHT_BROWSERS_PATH` of the backend, never a value that a project names.
    pub playwright: Option<PathBuf>,
    /// Folders that the client named to hide from every job.
    pub also_hidden: Vec<PathBuf>,
}

impl Homes {
    /// Reads the overrides of the current process environment.
    pub fn from_env() -> Homes {
        Homes {
            codex_home: env_path("CODEX_HOME"),
            // The XDG base directory spec says a relative value is invalid and must be ignored.
            xdg_data: absolute_xdg(std::env::var_os("XDG_DATA_HOME")),
            xdg_config: absolute_xdg(std::env::var_os("XDG_CONFIG_HOME")),
            xdg_state: absolute_xdg(std::env::var_os("XDG_STATE_HOME")),
            xdg_cache: absolute_xdg(std::env::var_os("XDG_CACHE_HOME")),
            yukioshi_config: env_path("YUKIOSHI_CONFIG_DIR"),
            playwright: env_path("PLAYWRIGHT_BROWSERS_PATH"),
            also_hidden: Vec::new(),
        }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// An XDG folder from its variable: unset, empty or relative values mean the default folder.
fn absolute_xdg(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|value| !value.is_empty()).map(PathBuf::from).filter(|path| path.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_and_codex_bring_their_own_sandbox() {
        for access in [Access::ReadOnly, Access::Project, Access::Full] {
            for network in [Network::Off, Network::Service, Network::Full] {
                assert_eq!(
                    Agent::Claude.brings_own_sandbox(access, network),
                    access != Access::Full
                );
                assert!(!Agent::OpenCode.brings_own_sandbox(access, network));
                assert!(!Agent::Antigravity.brings_own_sandbox(access, network));
                assert!(!Agent::Other.brings_own_sandbox(access, network));
            }
        }
    }

    #[test]
    fn codex_keeps_its_sandbox_except_with_full_access_and_a_network() {
        assert!(Agent::Codex.brings_own_sandbox(Access::ReadOnly, Network::Full));
        assert!(Agent::Codex.brings_own_sandbox(Access::Project, Network::Off));
        assert!(Agent::Codex.brings_own_sandbox(Access::Full, Network::Off));
        assert!(!Agent::Codex.brings_own_sandbox(Access::Full, Network::Full));
        assert!(!Agent::Codex.brings_own_sandbox(Access::Full, Network::Service));
    }

    #[test]
    fn a_relative_or_empty_xdg_value_is_ignored_so_the_default_folder_is_used() {
        assert_eq!(absolute_xdg(None), None);
        assert_eq!(absolute_xdg(Some(OsString::new())), None);
        assert_eq!(absolute_xdg(Some("relative/config".into())), None);
        // An absolute folder on this system: POSIX paths are not absolute on Windows.
        let absolute = std::env::temp_dir().join("xdg");
        assert_eq!(absolute_xdg(Some(absolute.clone().into())), Some(absolute));
        let home = Path::new("/home/user");
        assert_eq!(
            xdg(&absolute_xdg(Some("./cfg".into())), home, ".config").join("opencode"),
            home.join(".config").join("opencode")
        );
    }
}

/// One name inside an agent folder that the agent may write to.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub name: &'static str,
    pub kind: TargetKind,
    /// Created empty when missing, so the agent can use it. A sign-in file is never created here.
    pub create: bool,
}

/// What an agent may change in one of its folders or files.
#[derive(Debug, Clone, Copy)]
pub enum Write {
    /// Read-only.
    Nothing,
    /// Only these names inside the folder.
    Parts(&'static [Part]),
    /// The whole folder, except these names, which stay read-only.
    AllExcept(&'static [&'static str]),
}

/// A folder or file of an agent, and what may change in it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub path: PathBuf,
    pub kind: TargetKind,
    pub write: Write,
}

const fn file(name: &'static str, create: bool) -> Part {
    Part { name, kind: TargetKind::File, create }
}

const fn folder(name: &'static str) -> Part {
    Part { name, kind: TargetKind::Folder, create: true }
}

const CLAUDE_PARTS: &[Part] = &[
    file(".credentials.json", false),
    folder("projects"),
    folder("sessions"),
    folder("todos"),
    folder("statsig"),
    folder("file-history"),
    folder("debug"),
    folder("cache"),
    folder("telemetry"),
    folder("paste-cache"),
    folder("tasks"),
    folder("backups"),
    folder("logs"),
    file("history.jsonl", true),
];

const CODEX_PARTS: &[Part] = &[
    file("auth.json", false),
    file("auth.json.lock", true),
    folder("sessions"),
    folder("archived_sessions"),
    file("history.jsonl", true),
    folder("log"),
    file("logging.sqlite", true),
    file("models_cache.json", true),
    // The installation id: a random UUID that Codex writes at start (read, write, create, chmod 644).
    file("installation_id", true),
    // The thread writer locks: one lock file per thread, so that two writers do not write one rollout.
    folder("thread-writer-locks"),
];

const ANTIGRAVITY_PARTS: &[Part] = &[];

const ANTIGRAVITY_CLI_PARTS: &[Part] = &[
    folder("log"),
    folder("conversations"),
    folder("brain"),
    // The installation id that the language server writes at its first start.
    file("installation_id", true),
    // The sign-in token file of the CLI (it lives here, not in the folder above). Writable, because the
    // CLI writes a refreshed token back. Only when it exists: a sign-in is never created by a job.
    file("antigravity-oauth-token-unified", false),
];

/// OpenCode's data folder holds its database, logs, sessions and sign-in. Everything in it may be
/// written except these folders, which hold installed programs and plugins that would run outside
/// the sandbox the next time the user starts OpenCode.
const OPENCODE_DATA_EXCEPT: &[&str] = &["bin", "node_modules", "plugins", "lsp"];

/// Hosts that an agent asks for only for telemetry or for its own optional extras. When the relay
/// refuses one of them, the refusal is logged and the user is not told. Exact names only.
#[cfg(unix)]
const TELEMETRY_AND_EXTRA_HOSTS: &[&str] = &["mcp-proxy.anthropic.com"];

/// Whether a refused host is one of the telemetry or optional-extra hosts of the host table.
#[cfg(unix)]
pub fn is_telemetry_or_extra(host: &str) -> bool {
    TELEMETRY_AND_EXTRA_HOSTS.iter().any(|known| known.eq_ignore_ascii_case(host))
}

impl Agent {
    /// The hosts that this agent's own service needs, at the `service` network level. Exact names
    /// only, from the vendors' documented requirements; a name that a vendor did not document stays
    /// out, and a user can add one with the `allow_hosts` setting.
    pub fn service_hosts(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &[
                "api.anthropic.com",
                "claude.ai",
                "console.anthropic.com",
                "statsig.anthropic.com",
            ],
            Agent::Codex => &["api.openai.com", "auth.openai.com", "chatgpt.com"],
            Agent::OpenCode => &["opencode.ai", "models.opencode.ai", "models.dev"],
            Agent::Antigravity => &[
                "generativelanguage.googleapis.com",
                "cloudcode-pa.googleapis.com",
                "oauth2.googleapis.com",
                "accounts.google.com",
            ],
            Agent::Other => &[],
        }
    }

    /// The folder inside YukiOshi's backend folder where this agent keeps its state database. SQLite
    /// writes a journal beside the database, so the database cannot sit in a read-only folder of
    /// the agent. Jobs therefore start with an empty state database, not the user's own.
    pub fn state_folder(self, backend: &Path) -> Option<PathBuf> {
        let name = match self {
            Agent::Codex => "codex",
            _ => return None,
        };
        Some(backend.join("agent-state").join(name))
    }

    /// The variables that point the agent's database into its state folder.
    pub fn state_env(self, folder: &Path) -> Vec<(&'static str, String)> {
        match self {
            Agent::Codex => vec![("CODEX_SQLITE_HOME", folder.display().to_string())],
            _ => Vec::new(),
        }
    }

    /// The agent a program is, from its file name. The sandbox treats every other program alike.
    pub fn from_program(program: &Path) -> Agent {
        let name = program.file_stem().map(OsString::from).unwrap_or_default();
        match name.to_string_lossy().as_ref() {
            "claude" => Agent::Claude,
            "codex" => Agent::Codex,
            "agy" => Agent::Antigravity,
            "opencode" => Agent::OpenCode,
            _ => Agent::Other,
        }
    }

    /// Whether this agent runs its own bubblewrap sandbox for a job with this access and network. Claude
    /// Code does, except with full access. Codex does, except with full access and a network, where its own sandbox is
    /// off (see crates/codex/src/policy.rs); the other agents have none of their own.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn brings_own_sandbox(self, access: Access, network: Network) -> bool {
        match self {
            // With full access the backend turns Claude's sandbox off (crates/claude/src/settings.rs).
            Agent::Claude => access != Access::Full,
            Agent::Codex => !(access == Access::Full && network != Network::Off),
            Agent::Antigravity | Agent::OpenCode | Agent::Other => false,
        }
    }

    /// The agent of a job's plan. A job always says which agent it runs.
    pub fn from_kind(kind: AgentKind) -> Agent {
        match kind {
            AgentKind::Claude => Agent::Claude,
            AgentKind::Codex => Agent::Codex,
            AgentKind::Antigravity => Agent::Antigravity,
            AgentKind::Opencode => Agent::OpenCode,
        }
    }

    /// The folders and files this agent keeps, with what it may change. The sandbox shows them.
    pub fn own_entries(self, home: &Path, homes: &Homes) -> Vec<Entry> {
        entries_of(self, home, homes)
    }

    /// The folders of every other agent. The sandbox hides them, so one agent cannot take
    /// another's sign-in.
    pub fn other_entries(self, home: &Path, homes: &Homes) -> Vec<Entry> {
        ALL.iter()
            .filter(|agent| **agent != self)
            .flat_map(|agent| entries_of(*agent, home, homes))
            .collect()
    }
}

fn entries_of(agent: Agent, home: &Path, homes: &Homes) -> Vec<Entry> {
    match agent {
        Agent::Claude => {
            vec![entry(home.join(".claude"), TargetKind::Folder, Write::Parts(CLAUDE_PARTS))]
        }
        Agent::Codex => {
            let folder = homes.codex_home.clone().unwrap_or_else(|| home.join(".codex"));
            vec![entry(folder, TargetKind::Folder, Write::Parts(CODEX_PARTS))]
        }
        Agent::Antigravity => vec![
            entry(home.join(".gemini"), TargetKind::Folder, Write::Parts(ANTIGRAVITY_PARTS)),
            entry(
                home.join(".gemini/antigravity-cli"),
                TargetKind::Folder,
                Write::Parts(ANTIGRAVITY_CLI_PARTS),
            ),
        ],
        Agent::OpenCode => vec![
            entry(
                xdg(&homes.xdg_data, home, ".local/share").join("opencode"),
                TargetKind::Folder,
                Write::AllExcept(OPENCODE_DATA_EXCEPT),
            ),
            entry(
                xdg(&homes.xdg_config, home, ".config").join("opencode"),
                TargetKind::Folder,
                Write::Nothing,
            ),
            entry(
                xdg(&homes.xdg_state, home, ".local/state").join("opencode"),
                TargetKind::Folder,
                Write::AllExcept(&[]),
            ),
            entry(
                xdg(&homes.xdg_cache, home, ".cache").join("opencode"),
                TargetKind::Folder,
                Write::AllExcept(&["bin"]),
            ),
        ],
        Agent::Other => Vec::new(),
    }
}

fn entry(path: PathBuf, kind: TargetKind, write: Write) -> Entry {
    Entry { path, kind, write }
}

fn xdg(set: &Option<PathBuf>, home: &Path, default: &str) -> PathBuf {
    set.clone().unwrap_or_else(|| home.join(default))
}

/// Secrets kept in the home folder by tools and browsers, relative to it. Hidden for every agent.
pub const SECRET_HOME_PATHS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".docker",
    ".netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".password-store",
    ".config/gcloud",
    ".config/gh",
    ".config/op",
    ".local/share/keyrings",
    ".mozilla",
    ".config/google-chrome",
    ".config/chromium",
    ".config/BraveSoftware",
    ".config/microsoft-edge",
    ".config/vivaldi",
    ".config/opera",
    "Library/Keychains",
    "Library/Cookies",
    "Library/Safari",
    "Library/Application Support/Google/Chrome",
    "Library/Application Support/Firefox",
    "Library/Application Support/Microsoft Edge",
];

/// Names in a writable project that a job may not change: configuration of the agents and of the
/// editor, and the environment loader. They are read-only wherever they are.
/// Names in a project that run or configure programs when the user works there (agent settings,
/// editor tasks, package and toolchain settings that name a program to run). They are read-only, and a
/// missing one is an empty read-only folder, so a job cannot create a file under it.
pub const PROTECTED_PROJECT_NAMES: &[&str] = &[
    ".claude",
    ".codex",
    ".gemini",
    ".opencode",
    ".yukioshi",
    ".vscode",
    ".envrc",
    ".cargo",
    ".npmrc",
    ".yarnrc.yml",
    ".mise.toml",
    ".husky",
    ".devcontainer",
];

/// What a job may read of the home folder besides its own agent entries: the tool chains and the
/// folders of the programs the installed agents start from, read-only. The home folder is otherwise
/// an empty folder of its own, so a secret or a file made later in it is not there for a job.
pub const HOME_READ_ONLY: &[&str] = &[
    ".cargo/bin",
    ".rustup",
    ".nvm",
    ".bun",
    ".local/bin",
    ".local/share/mise",
    ".local/share/claude",
    ".opencode/bin",
    // Windows: the global packages of npm and pnpm, which hold the scripts that Node starts.
    "AppData/Roaming/npm",
    "AppData/Local/pnpm",
];

/// Git names a job may not change: hooks run commands, and the configs (shared, per worktree) and
/// `info/` (the attributes file) change how git runs. Git itself is left to commit.
pub const PROTECTED_GIT_NAMES: &[Part] = &[
    folder("hooks"),
    file("config", true),
    file("config.worktree", true),
    folder("info"),
    // The back links of a worktree's git folder: they name the project and the common folder. Only
    // protected where they exist, so no empty file is made in a git folder that has none.
    file("gitdir", false),
    file("commondir", false),
];
