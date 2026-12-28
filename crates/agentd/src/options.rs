//! The command line.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use std::collections::BTreeMap;
use yukioshi_agent_engine::MAX_RUNNING;

use yukioshi_agent_protocol::AgentKind;
use yukioshi_agent_sandbox::Setting;
use yukioshi_agent_vm::EngineKind;

use crate::vm::VmChoice;

pub const USAGE: &str = "usage: yukioshi-agentd --data-dir <folder> [--stdio] [--keep-running] \
    [--service] [--max-running <jobs>] [--program <agent>=<name or full path>]... (refused for an agent in the VM) \
    [--agent-sandbox on|off] [--windows-sandbox on|off] [--require-agent-sandbox] [--allow-host <name>]... [--env-keep <agent>=<NAME>]... \
    [--agent-vm off|docker|podman --vm-image <image>] | --version";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Version,
    Run(Options),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    /// YukiOshi's data folder. The backend keeps its files in `agents` below it.
    pub data_dir: PathBuf,
    /// One client on stdin and stdout instead of the socket.
    pub stdio: bool,
    /// Do not end when idle.
    pub keep_running: bool,
    /// Started by the launchd service: failed starts are counted, see `service::supervise`.
    pub service: bool,
    /// Jobs that run at the same time. The rest wait in the queue.
    pub max_running: usize,
    /// The program of an agent, from the user's configuration. Others are looked up in PATH.
    pub programs: Vec<Program>,
    /// Whether background agents run in the sandbox. On unless the user's own settings say off.
    pub sandbox: Setting,
    /// Windows only: whether jobs run in the AppContainer sandbox through the launcher next to this
    /// program. On by default on Windows; when it is off or cannot start, every Windows job is refused.
    pub windows_sandbox: bool,
    /// Refuse a job whose agent's own sandbox cannot start inside YukiOshi's.
    pub require_agent_sandbox: bool,
    /// The extra hosts the user allowed for the `service` network level (the `allow_hosts` setting).
    /// Only the user's own settings pass them here, never a project.
    pub allow_hosts: Vec<String>,
    /// Environment names that an agent keeps although they look like secrets, from the user's own
    /// settings only.
    pub env_keep: BTreeMap<AgentKind, Vec<String>>,
    /// The optional agent VM, from the user's own start options. `None`: off, the default.
    pub vm: Option<VmChoice>,
}

/// An agent and the program that runs it: a name looked up in PATH, or a full path.
#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub agent: AgentKind,
    pub program: String,
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let (mut data_dir, mut stdio, mut keep_running, mut service) = (None, false, false, false);
    let mut max_running = MAX_RUNNING;
    let mut programs: Vec<Program> = Vec::new();
    let mut sandbox = Setting::On;
    // On Windows a job starts only with its sandbox, so it is on there unless the start option says off.
    let mut windows_sandbox = cfg!(windows);
    let mut require_agent_sandbox = false;
    let mut allow_hosts = Vec::new();
    let mut env_keep: BTreeMap<AgentKind, Vec<String>> = BTreeMap::new();
    let (mut vm_engine, mut vm_image) = (None, None);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--version") => return Ok(Command::Version),
            Some("--stdio") => stdio = true,
            Some("--keep-running") => keep_running = true,
            Some("--require-agent-sandbox") => require_agent_sandbox = true,
            Some("--service") => service = true,
            Some("--max-running") => {
                let word = args.next().unwrap_or_default();
                max_running = max_running_of(&word.to_string_lossy())?;
            }
            Some("--data-dir") => data_dir = args.next().map(PathBuf::from),
            Some("--env-keep") => {
                let word = args.next().unwrap_or_default();
                let (agent, name) = env_keep_of(&word.to_string_lossy())?;
                env_keep.entry(agent).or_default().push(name);
            }
            Some("--agent-sandbox") => {
                let word = args.next().unwrap_or_default();
                sandbox = sandbox_of(&word.to_string_lossy())?;
            }
            Some("--windows-sandbox") => {
                let word = args.next().unwrap_or_default();
                windows_sandbox = windows_sandbox_of(&word.to_string_lossy())?;
            }
            Some("--agent-vm") => {
                let word = args.next().unwrap_or_default();
                vm_engine = vm_engine_of(&word.to_string_lossy())?;
            }
            Some("--vm-image") => {
                let word = args.next().unwrap_or_default();
                vm_image = Some(image_of(&word.to_string_lossy())?);
            }
            Some("--allow-host") => {
                let word = args.next().unwrap_or_default();
                allow_hosts.push(host_of(&word.to_string_lossy())?);
            }
            Some("--program") => {
                let word = args.next().unwrap_or_default();
                let program = program(&word.to_string_lossy())?;
                if programs.iter().any(|known| known.agent == program.agent) {
                    return Err(format!("--program names the agent {:?} twice", program.agent));
                }
                programs.push(program);
            }
            _ => return Err(format!("unknown argument {arg:?}\n{USAGE}")),
        }
    }
    let vm = match (vm_engine, vm_image) {
        (None, None) => None,
        (Some(engine), Some(image)) => Some(VmChoice { engine, image }),
        (Some(_), None) => return Err("--agent-vm needs --vm-image <image>".into()),
        (None, Some(_)) => return Err("--vm-image needs --agent-vm docker or podman".into()),
    };
    let data_dir = data_dir.ok_or_else(|| format!("--data-dir is missing\n{USAGE}"))?;
    if !data_dir.is_absolute() {
        return Err("--data-dir must be a full path".into());
    }
    Ok(Command::Run(Options {
        data_dir,
        stdio,
        keep_running,
        service,
        max_running,
        programs,
        sandbox,
        windows_sandbox,
        require_agent_sandbox,
        allow_hosts,
        env_keep,
        vm,
    }))
}

/// The agent VM start option: `off` (None), or the container engine the user chose.
fn vm_engine_of(word: &str) -> Result<Option<EngineKind>, String> {
    match word {
        "off" => Ok(None),
        "docker" => Ok(Some(EngineKind::Docker)),
        "podman" => Ok(Some(EngineKind::Podman)),
        _ => Err(format!("--agent-vm takes off, docker or podman, not {word:?}")),
    }
}

/// The image the agent VM runs. Never pulled by YukiOshi: the user must have it already.
fn image_of(word: &str) -> Result<String, String> {
    let valid = !word.is_empty()
        && !word.starts_with('-')
        && word.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c));
    if valid {
        Ok(word.to_owned())
    } else {
        Err(format!("--vm-image takes an image name, not {word:?}"))
    }
}

/// One host name for the `allow_hosts` setting: letters, digits, dashes and dots, with an optional
/// leading dot for a suffix. Stored in lower case.
///
/// A suffix such as `.googleapis.com` admits every name under it, including public cloud storage
/// that anyone can create. It is a broad upload path, so use an exact name when one is enough.
pub(crate) fn host_of(word: &str) -> Result<String, String> {
    let name = word.trim().to_ascii_lowercase();
    let body = name.strip_prefix('.').unwrap_or(&name);
    let valid = !body.is_empty()
        && body
            .split('.')
            .all(|label| !label.is_empty() && !label.starts_with('-') && !label.ends_with('-'))
        && body.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.');
    if valid { Ok(name) } else { Err(format!("--allow-host takes a host name, not {word:?}")) }
}

fn env_keep_of(word: &str) -> Result<(AgentKind, String), String> {
    let Some((name, variable)) = word.split_once('=') else {
        return Err(format!("--env-keep takes agent=NAME, not {word:?}"));
    };
    let agent = agent_named(name).ok_or_else(|| format!("unknown agent {name:?} in --env-keep"))?;
    if variable.is_empty() || variable.contains('=') {
        return Err(format!("--env-keep needs a variable name, not {variable:?}"));
    }
    Ok((agent, variable.to_owned()))
}

fn agent_named(name: &str) -> Option<AgentKind> {
    match name {
        "claude" => Some(AgentKind::Claude),
        "codex" => Some(AgentKind::Codex),
        "antigravity" => Some(AgentKind::Antigravity),
        "opencode" => Some(AgentKind::Opencode),
        _ => None,
    }
}

fn sandbox_of(word: &str) -> Result<Setting, String> {
    match word {
        "on" => Ok(Setting::On),
        "off" => Ok(Setting::Off),
        _ => Err(format!("--agent-sandbox takes on or off, not {word:?}")),
    }
}

/// The Windows sandbox start option. Only the user's own settings pass it; a project, a model or an
/// agent has no way to reach this argument.
fn windows_sandbox_of(word: &str) -> Result<bool, String> {
    match word {
        "on" => Ok(true),
        "off" => Ok(false),
        _ => Err(format!("--windows-sandbox takes on or off, not {word:?}")),
    }
}

fn max_running_of(word: &str) -> Result<usize, String> {
    match word.parse::<usize>() {
        Ok(number) if number >= 1 => Ok(number),
        _ => Err(format!("--max-running takes a whole number of 1 or more, not {word:?}")),
    }
}

fn program(word: &str) -> Result<Program, String> {
    let Some((name, program)) = word.split_once('=') else {
        return Err(format!("--program takes agent=program, not {word:?}"));
    };
    let agent = agent_named(name).ok_or_else(|| format!("unknown agent {name:?} in --program"))?;
    if program.is_empty() {
        return Err(format!("the program of {name} is empty"));
    }
    let has_folder = program.contains(['/', '\\']);
    if has_folder && !Path::new(program).is_absolute() {
        return Err(format!("the program of {name} must be a name or a full path: {program}"));
    }
    Ok(Program { agent, program: program.to_owned() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Command, String> {
        parse(words.iter().map(OsString::from))
    }

    #[test]
    fn options_are_read_and_bad_ones_refused() {
        let folder = std::env::temp_dir();
        let words = ["--data-dir", folder.to_str().unwrap(), "--stdio"];
        let expected = Options {
            data_dir: folder.clone(),
            stdio: true,
            keep_running: false,
            service: false,
            max_running: MAX_RUNNING,
            programs: Vec::new(),
            sandbox: Setting::On,
            windows_sandbox: cfg!(windows),
            require_agent_sandbox: false,
            allow_hosts: Vec::new(),
            env_keep: BTreeMap::new(),
            vm: None,
        };
        assert_eq!(parse_words(&words), Ok(Command::Run(expected)));
        assert_eq!(parse_words(&["--version"]), Ok(Command::Version));
        for bad in [&[][..], &["--data-dir"], &["--data-dir", "x"], &["--port", "1"]] {
            assert!(parse_words(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_job_limit_is_read_and_must_be_at_least_one() {
        let folder = std::env::temp_dir();
        let folder = folder.to_str().unwrap();
        let Ok(Command::Run(options)) = parse_words(&["--data-dir", folder, "--max-running", "3"])
        else {
            panic!("--max-running 3 is refused");
        };
        assert_eq!(options.max_running, 3);
        for bad in ["0", "-1", "many", ""] {
            assert!(parse_words(&["--data-dir", folder, "--max-running", bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_sandbox_is_on_unless_the_user_turns_it_off() {
        let folder = std::env::temp_dir();
        let off = ["--data-dir", folder.to_str().unwrap(), "--agent-sandbox", "off"];
        let Ok(Command::Run(options)) = parse_words(&off) else { panic!("off is read") };
        assert_eq!(options.sandbox, Setting::Off);
        let bad = ["--data-dir", folder.to_str().unwrap(), "--agent-sandbox", "maybe"];
        assert!(parse_words(&bad).is_err());
    }

    #[test]
    fn the_windows_sandbox_is_on_by_default_on_windows_only() {
        let folder = std::env::temp_dir();
        let folder = folder.to_str().unwrap();
        let Ok(Command::Run(options)) = parse_words(&["--data-dir", folder]) else {
            panic!("the default start is read");
        };
        assert_eq!(options.windows_sandbox, cfg!(windows), "on by default on Windows");
        let on = ["--data-dir", folder, "--windows-sandbox", "on"];
        let Ok(Command::Run(options)) = parse_words(&on) else { panic!("on is read") };
        assert!(options.windows_sandbox);
        let off = ["--data-dir", folder, "--windows-sandbox", "off"];
        let Ok(Command::Run(options)) = parse_words(&off) else { panic!("off is read") };
        assert!(!options.windows_sandbox);
        // Anything else, and a missing word, is refused rather than read as on.
        for bad in ["yes", "true", "ON", ""] {
            let words = ["--data-dir", folder, "--windows-sandbox", bad];
            assert!(parse_words(&words).is_err(), "{bad:?}");
        }
        assert!(parse_words(&["--data-dir", folder, "--windows-sandbox"]).is_err());
    }

    #[test]
    fn env_keep_names_are_kept_per_agent() {
        let folder = std::env::temp_dir();
        let words = [
            "--data-dir",
            folder.to_str().unwrap(),
            "--env-keep",
            "claude=AWS_PROFILE",
            "--env-keep",
            "claude=AWS_REGION",
        ];
        let Ok(Command::Run(options)) = parse_words(&words) else { panic!("env-keep is read") };
        assert_eq!(
            options.env_keep.get(&AgentKind::Claude),
            Some(&vec!["AWS_PROFILE".to_owned(), "AWS_REGION".to_owned()])
        );
        assert!(
            parse_words(&["--data-dir", folder.to_str().unwrap(), "--env-keep", "nobody=X"])
                .is_err()
        );
        assert!(
            parse_words(&["--data-dir", folder.to_str().unwrap(), "--env-keep", "claude=A=B"])
                .is_err()
        );
    }
}
