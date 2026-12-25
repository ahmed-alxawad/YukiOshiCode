//! The command line.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use yukioshi_agent_protocol::AgentKind;

pub const USAGE: &str = "usage: yukioshi-agentd --data-dir <folder> [--stdio] [--keep-running] \
    [--program <agent>=<name or full path>]... | --version";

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
    /// The program of an agent, from the user's configuration. Others are looked up in PATH.
    pub programs: Vec<Program>,
}

/// An agent and the program that runs it: a name looked up in PATH, or a full path.
#[derive(Debug, PartialEq, Eq)]
pub struct Program {
    pub agent: AgentKind,
    pub program: String,
}

pub fn parse(mut args: impl Iterator<Item = OsString>) -> Result<Command, String> {
    let (mut data_dir, mut stdio, mut keep_running) = (None, false, false);
    let mut programs: Vec<Program> = Vec::new();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--version") => return Ok(Command::Version),
            Some("--stdio") => stdio = true,
            Some("--keep-running") => keep_running = true,
            Some("--data-dir") => data_dir = args.next().map(PathBuf::from),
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
    let data_dir = data_dir.ok_or_else(|| format!("--data-dir is missing\n{USAGE}"))?;
    if !data_dir.is_absolute() {
        return Err("--data-dir must be a full path".into());
    }
    Ok(Command::Run(Options { data_dir, stdio, keep_running, programs }))
}

fn program(word: &str) -> Result<Program, String> {
    let Some((name, program)) = word.split_once('=') else {
        return Err(format!("--program takes agent=program, not {word:?}"));
    };
    let agent = match name {
        "claude" => AgentKind::Claude,
        "codex" => AgentKind::Codex,
        "antigravity" => AgentKind::Antigravity,
        "opencode" => AgentKind::Opencode,
        _ => return Err(format!("unknown agent {name:?} in --program")),
    };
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
            programs: Vec::new(),
        };
        assert_eq!(parse_words(&words), Ok(Command::Run(expected)));
        assert_eq!(parse_words(&["--version"]), Ok(Command::Version));
        for bad in [&[][..], &["--data-dir"], &["--data-dir", "x"], &["--port", "1"]] {
            assert!(parse_words(bad).is_err(), "{bad:?}");
        }
    }
}
