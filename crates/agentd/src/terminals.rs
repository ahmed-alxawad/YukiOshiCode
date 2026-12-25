//! `terminal.*`: the agents' own interfaces in real terminals. Each terminal has a holder process
//! of its own, this same program, so it outlives the backend.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use yukioshi_agent_engine::InTerminal;
use yukioshi_agent_protocol::{AgentKind, Handler, Peer, Reply, RpcError};
use yukioshi_agent_supervisor::{clean_env, find_program};
use yukioshi_agent_terminal::{
    self as terminal, AttachInput, AttachOptions, Holder, OpenSpec, Output, Size, TerminalError,
};

/// Attachments at once. Each one has a thread of its own.
const MAX_ATTACHED: usize = 32;
/// Pieces of output waiting for a client.
const QUEUED_OUTPUT: usize = 64;
/// How long a resumed program is watched for giving up.
const RESUME_LOOKS: u32 = 10;
const RESUME_LOOK: Duration = Duration::from_millis(100);

/// One lock per terminal. Callers wait for it without holding a thread of the blocking pool, so a
/// program that reads nothing ties up one thread, and only for its own input.
type Typists = Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<AttachInput>>>>>;

pub struct Terminals {
    dir: PathBuf,
    holder: Result<Holder, String>,
    /// The attachment that may type, by terminal.
    typists: Typists,
    attached: Arc<AtomicUsize>,
    /// Held while a terminal is opened and while the records are pruned, so that a pruning never
    /// removes the record of a terminal that is being opened.
    records: tokio::sync::Mutex<()>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    agent: AgentKind,
    cwd: PathBuf,
    /// A session to continue. The engine fills it in for `terminal.open` with a job.
    resume: Option<String>,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Attach {
    terminal: String,
    cols: u16,
    rows: u16,
    #[serde(default = "yes")]
    control: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    terminal: String,
    /// Base64, like the output: terminals carry bytes, not text.
    data: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resize {
    terminal: String,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Close {
    terminal: String,
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(RpcError::INVALID_PARAMS, message)
}

fn read<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|error| invalid(error.to_string()))
}

/// Ids name socket files, so nothing else than what the terminal crate makes is let through.
fn check_id(id: &str) -> Result<(), RpcError> {
    if !id.is_empty() && id.len() <= 64 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err(invalid("that is no terminal id"))
}

fn failed(error: TerminalError) -> RpcError {
    let code = match error {
        TerminalError::NotFound(_) => RpcError::NOT_FOUND,
        TerminalError::Invalid(_) => RpcError::INVALID_PARAMS,
        TerminalError::ReadOnly => RpcError::NOT_ALLOWED,
        _ => RpcError::INTERNAL,
    };
    RpcError::new(code, error.to_string())
}

/// The terminal functions block, so they run beside the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, TerminalError> + Send + 'static,
) -> Result<T, RpcError> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result.map_err(failed),
        Err(error) => Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
    }
}

fn program_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "agy",
        AgentKind::Opencode => "opencode",
    }
}

/// How an agent's interface is told to continue a session. Only Claude's way was tried with the
/// real program.
fn resume_args(agent: AgentKind, session: &str) -> Result<Vec<String>, RpcError> {
    let args: &[&str] = match agent {
        AgentKind::Claude => &["--resume"],
        AgentKind::Codex => &["resume"],
        AgentKind::Antigravity | AgentKind::Opencode => {
            let message = "a job of this agent cannot be opened in a terminal yet";
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
    };
    // It comes from the agent and must not read as an option.
    if session.starts_with('-') {
        return Err(invalid("that is no session id"));
    }
    Ok(args.iter().copied().chain([session]).map(str::to_owned).collect())
}

/// The exit of a program that gives up right after its start, if it does.
async fn early_exit(holder: &Holder, id: &str) -> Option<terminal::Exit> {
    for _ in 0..RESUME_LOOKS {
        tokio::time::sleep(RESUME_LOOK).await;
        let (holder, id) = (holder.clone(), id.to_owned());
        let found = blocking(move || terminal::list(&holder)).await.ok()?;
        if let Some(exit) = found.into_iter().find(|info| info.id == id).and_then(|info| info.exit)
        {
            return Some(exit);
        }
    }
    None
}

/// The agent gets the same environment as one that the supervisor starts: without the provider
/// keys, and with the mark that keeps it from starting jobs.
fn spec(program: PathBuf, args: Vec<String>, open: &Open) -> OpenSpec {
    let own: BTreeMap<String, String> = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .collect();
    let clean = clean_env(own.clone(), &format!("terminal-{}", std::process::id()));
    let env_remove = own.keys().filter(|name| !clean.contains_key(*name)).cloned().collect();
    let env_set = clean.into_iter().filter(|(name, value)| own.get(name) != Some(value)).collect();
    OpenSpec {
        program,
        args,
        cwd: open.cwd.clone(),
        env_set,
        env_remove,
        size: Size { cols: open.cols, rows: open.rows },
    }
}

impl Terminals {
    /// `program` is this program, which also serves as the holder.
    pub fn new(dir: &Path, program: std::io::Result<PathBuf>) -> Self {
        let holder = program
            .map_err(|error| format!("cannot find the backend program: {error}"))
            .and_then(|program| Holder::new(dir, program).map_err(|error| error.to_string()));
        Self {
            dir: dir.to_path_buf(),
            holder,
            typists: Arc::default(),
            attached: Arc::default(),
            records: tokio::sync::Mutex::default(),
        }
    }

    /// The agent session a terminal was opened for, kept beside the terminal so that it still
    /// counts after a restart of the backend.
    fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.session"))
    }

    fn recorded(&self, id: &str) -> Result<Option<String>, RpcError> {
        match fs::read_to_string(self.record_path(id)) {
            Ok(session) => Ok(Some(session)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => {
                let message = format!("cannot read what terminal {id} is for: {error}");
                Err(RpcError::new(RpcError::INTERNAL, message))
            }
        }
    }

    /// Removes the records of terminals that are not listed any more: their holder has ended, and
    /// nothing else would ever remove them.
    fn forget_records(&self, listed: &[terminal::TerminalInfo]) -> Result<(), RpcError> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
        };
        for entry in entries {
            let entry =
                entry.map_err(|error| RpcError::new(RpcError::INTERNAL, error.to_string()))?;
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".session")) else {
                continue;
            };
            if listed.iter().any(|info| info.id == id) {
                continue;
            }
            match fs::remove_file(entry.path()) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => {
                    let message = format!("cannot remove the record of terminal {id}: {error}");
                    return Err(RpcError::new(RpcError::INTERNAL, message));
                }
            }
        }
        Ok(())
    }

    fn holder(&self) -> Result<Holder, RpcError> {
        if cfg!(windows) {
            let message = "terminals work on Linux and macOS only for now";
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
        self.holder.clone().map_err(|message| RpcError::new(RpcError::INTERNAL, message))
    }

    async fn open(&self, open: Open) -> Result<Value, RpcError> {
        let _records = self.records.lock().await;
        let holder = self.holder()?;
        if !open.cwd.is_absolute() {
            return Err(invalid("cwd must be a full path"));
        }
        let name = program_name(open.agent);
        let program = find_program(name)
            .map_err(|error| RpcError::new(RpcError::WRONG_STATE, error.to_string()))?;
        let args = match &open.resume {
            Some(session) => resume_args(open.agent, session)?,
            None => Vec::new(),
        };
        let spec = spec(program, args, &open);
        let started_in = holder.clone();
        let info = blocking(move || terminal::open(&started_in, &spec)).await?;
        if open.resume.is_some()
            && let Some(exit) = early_exit(&holder, &info.id).await
            && exit.code != Some(0)
        {
            let id = info.id.clone();
            blocking(move || terminal::close(&holder, &id)).await?;
            let message = format!(
                "{name} could not continue the session (exit {:?}); update {name}, or start it \
                 yourself in {}",
                exit.code,
                open.cwd.display()
            );
            return Err(RpcError::new(RpcError::WRONG_STATE, message));
        }
        if let Some(session) = &open.resume
            && let Err(error) = fs::write(self.record_path(&info.id), session)
        {
            // The write error is the one to report; a terminal that cannot be recorded must not run.
            let id = info.id.clone();
            let _ = blocking(move || terminal::close(&holder, &id)).await;
            let message = format!("cannot record the session of the terminal: {error}");
            return Err(RpcError::new(RpcError::INTERNAL, message));
        }
        serde_json::to_value(info)
            .map_err(|error| RpcError::new(RpcError::INTERNAL, error.to_string()))
    }

    async fn attach(&self, attach: Attach) -> Result<Reply, RpcError> {
        let holder = self.holder()?;
        check_id(&attach.terminal)?;
        if self.attached.load(Ordering::SeqCst) >= MAX_ATTACHED {
            return Err(RpcError::new(RpcError::WRONG_STATE, "too many terminals are attached"));
        }
        let options = AttachOptions {
            size: Size { cols: attach.cols, rows: attach.rows },
            control: attach.control,
        };
        let id = attach.terminal.clone();
        let attachment = blocking(move || terminal::attach(&holder, &id, options)).await?;
        let first = json!({
            "controls": attachment.controls(),
            "replay_len": attachment.replay_len(),
        });
        let controls = attachment.controls();
        let (mut output, input) = attachment.split().map_err(failed)?;
        let id = attach.terminal;
        let typist = Arc::new(tokio::sync::Mutex::new(input));
        if controls && let Ok(mut typists) = self.typists.lock() {
            typists.insert(id.clone(), typist.clone());
        }
        let typists = self.typists.clone();
        let (send, receive) = mpsc::channel(QUEUED_OUTPUT);
        let attached = self.attached.clone();
        attached.fetch_add(1, Ordering::SeqCst);
        // Ends with the terminal, or with the first output after the client is gone.
        let spawned = thread::Builder::new().name("attachment".into()).spawn(move || {
            loop {
                let item = match output.next_output() {
                    Ok(Some(Output::Data(bytes))) => json!({"data": STANDARD.encode(bytes)}),
                    Ok(Some(Output::Lost(bytes))) => json!({"lost": bytes}),
                    Ok(Some(Output::Exited(exit))) => json!({"exit": exit}),
                    Ok(None) => break,
                    Err(error) => {
                        tracing::warn!(%error, "an attachment broke off");
                        break;
                    }
                };
                if send.blocking_send(item).is_err() {
                    break;
                }
            }
            // Its copy of the connection would keep the attachment open.
            if let Ok(mut typists) = typists.lock()
                && typists.get(&id).is_some_and(|current| Arc::ptr_eq(current, &typist))
            {
                typists.remove(&id);
            }
            attached.fetch_sub(1, Ordering::SeqCst);
        });
        if let Err(error) = spawned {
            self.attached.fetch_sub(1, Ordering::SeqCst);
            return Err(RpcError::new(RpcError::INTERNAL, error.to_string()));
        }
        Ok(Reply::Stream(first, receive))
    }

    async fn input(&self, input: Input) -> Result<Value, RpcError> {
        check_id(&input.terminal)?;
        let bytes = STANDARD.decode(&input.data).map_err(|_| invalid("data must be base64"))?;
        let typists = self.typists.clone();
        let typist = typists.lock().ok().and_then(|map| map.get(&input.terminal).cloned());
        let typist = typist.ok_or_else(|| failed(TerminalError::ReadOnly))?;
        let mut typist = typist.lock_owned().await;
        blocking(move || typist.send(&bytes)).await?;
        Ok(Value::Null)
    }
}

#[async_trait]
impl Handler for Terminals {
    async fn call(&self, _: &Peer, method: &str, params: Value) -> Result<Reply, RpcError> {
        // The engine has already refused callers that may not do this.
        let value = match method {
            "terminal.open" => self.open(read(params)?).await?,
            "terminal.attach" => return self.attach(read(params)?).await,
            "terminal.input" => self.input(read(params)?).await?,
            "terminal.resize" => {
                let resize: Resize = read(params)?;
                let holder = self.holder()?;
                check_id(&resize.terminal)?;
                let size = Size { cols: resize.cols, rows: resize.rows };
                blocking(move || terminal::resize(&holder, &resize.terminal, size)).await?;
                Value::Null
            }
            "terminal.close" => {
                let close: Close = read(params)?;
                let holder = self.holder()?;
                check_id(&close.terminal)?;
                if let Ok(mut typists) = self.typists.lock() {
                    typists.remove(&close.terminal);
                }
                let id = close.terminal.clone();
                blocking(move || terminal::close(&holder, &id)).await?;
                // A file left behind is harmless: a closed terminal is not listed.
                let _ = fs::remove_file(self.record_path(&close.terminal));
                Value::Null
            }
            _ => {
                let message = format!("there is no method {method}");
                return Err(RpcError::new(RpcError::METHOD_NOT_FOUND, message));
            }
        };
        Ok(Reply::Value(value))
    }
}

#[async_trait]
impl InTerminal for Terminals {
    async fn holds(&self, session: &str) -> Result<bool, RpcError> {
        let _records = self.records.lock().await;
        let holder = self.holder()?;
        let listed = blocking(move || terminal::list(&holder)).await?;
        self.forget_records(&listed)?;
        for info in listed.iter().filter(|info| info.exit.is_none()) {
            if self.recorded(&info.id)?.as_deref() == Some(session) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_record_of_an_ended_terminal_is_removed_and_others_stay() {
        let folder = tempfile::tempdir().unwrap();
        let gone = "0".repeat(32);
        fs::write(folder.path().join(format!("{gone}.session")), "session-1").unwrap();
        fs::write(folder.path().join("notes.txt"), "keep").unwrap();
        let terminals = Terminals::new(folder.path(), Ok(PathBuf::from("/bin/true")));

        assert!(!terminals.holds("session-1").await.unwrap());

        assert!(!folder.path().join(format!("{gone}.session")).exists());
        assert!(folder.path().join("notes.txt").exists());
    }
}
