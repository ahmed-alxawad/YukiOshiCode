//! `terminal.*`: the agents' own interfaces in real terminals. Each terminal has a holder process
//! of its own, this same program, so it outlives the backend.

use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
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
use yukioshi_agent_protocol::{
    Access, AgentKind, Handler, Network, Peer, ProcessSpec, Reply, RpcError, resume_args,
};
use yukioshi_agent_sandbox::{Agent, Jail, Lease, Sandbox};
use yukioshi_agent_supervisor::{clean_env, find_program};
use yukioshi_agent_terminal::{
    self as terminal, AttachInput, AttachOptions, Holder, OpenSpec, Output, ReadOptions, Reader,
    ScreenText, Size, TerminalError,
};

/// Attachments at once. Each one has a thread of its own.
const MAX_ATTACHED: usize = 32;
/// Pieces of output waiting for a client.
const QUEUED_OUTPUT: usize = 64;
/// Terminals that are read at once. Each reader keeps the screen of its terminal and a thread.
const MAX_READERS: usize = 8;
/// The size a terminal is read at. A reader does not resize the program.
const READ_SIZE: Size = Size { cols: 120, rows: 40 };
/// How long a resumed program is watched for giving up.
const RESUME_LOOKS: u32 = 10;
const RESUME_LOOK: Duration = Duration::from_millis(100);

/// One lock per terminal. Callers wait for it without holding a thread of the blocking pool, so a
/// program that reads nothing ties up one thread, and only for its own input.
type Typists = Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<AttachInput>>>>>;

pub struct Terminals {
    dir: PathBuf,
    holder: Result<Holder, String>,
    /// The sandbox of every program started on a terminal: the same one as the jobs'.
    sandbox: Sandbox,
    /// Whether the backend keeps running; a terminal's program then outlives the idle limit.
    keep_running: bool,
    /// The placeholders each open terminal's sandbox holds, by terminal. Released when the terminal
    /// is closed, so that a placeholder is not removed while its program runs.
    leases: Mutex<HashMap<String, Lease>>,
    /// The attachment that may type, by terminal.
    typists: Typists,
    attached: Arc<AtomicUsize>,
    /// The screen readers, by terminal. A reader lives until its terminal is closed.
    readers: Arc<Mutex<HashMap<String, Reader>>>,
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
    /// The access the program gets. Without one, the default of a new terminal (`project`). The
    /// engine sets it for a job's terminal to the job's own level.
    #[serde(default)]
    access: Option<Access>,
    /// How far the program may reach: `off`, `service` (the default, the same as a job's) or `full`.
    #[serde(default, deserialize_with = "yukioshi_agent_protocol::optional_network")]
    network: Option<Network>,
    cols: u16,
    rows: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadScreen {
    terminal: String,
    lines: Option<usize>,
    bytes: Option<usize>,
    #[serde(default)]
    only_new: bool,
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

fn read_options(request: &ReadScreen) -> ReadOptions {
    let defaults = ReadOptions::default();
    ReadOptions {
        lines: request.lines.unwrap_or(defaults.lines),
        bytes: request.bytes.unwrap_or(defaults.bytes),
        only_new: request.only_new,
    }
}

fn screen_json(screen: ScreenText) -> Value {
    json!({
        "text": screen.text,
        "truncated": screen.truncated,
        "resynced": screen.resynced,
        "title": screen.title,
        "lost_bytes": screen.lost_bytes,
        "exit": screen.exit,
        "error": screen.error,
        "status_turn": screen.status_turn,
        "status_since_ms": screen.status_since_ms,
    })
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

/// Whether terminal `id` is listed and its program still runs.
fn still_running(listed: &[terminal::TerminalInfo], id: &str) -> bool {
    listed.iter().any(|info| info.id == id && info.exit.is_none())
}

/// The reader of terminal `id`, started when there is none. When the room is full, the readers of
/// terminals that have ended or are gone go first: nothing reads them again, and they would keep
/// the room for good.
fn reader_slot<'a, T>(
    readers: &'a mut HashMap<String, T>,
    id: &str,
    listed: impl FnOnce() -> Result<Vec<terminal::TerminalInfo>, RpcError>,
    start: impl FnOnce() -> Result<T, RpcError>,
) -> Result<&'a mut T, RpcError> {
    if !readers.contains_key(id) {
        if readers.len() >= MAX_READERS {
            let listed = listed()?;
            readers.retain(|held, _| still_running(&listed, held));
        }
        if readers.len() >= MAX_READERS {
            return Err(RpcError::new(RpcError::WRONG_STATE, "too many terminals are being read"));
        }
        readers.insert(id.to_owned(), start()?);
    }
    readers
        .get_mut(id)
        .ok_or_else(|| RpcError::new(RpcError::INTERNAL, "the reader of the terminal is gone"))
}

/// The agent gets the same environment as one that the supervisor starts: without the provider
/// keys, and with the mark that keeps it from starting jobs.
fn spec(program: PathBuf, args: Vec<String>, open: &Open, keep_running: bool) -> OpenSpec {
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
        keep_running,
    }
}

impl Terminals {
    /// Sets whether terminals' programs keep running while no backend is connected.
    pub fn keeping_running(mut self, keep_running: bool) -> Self {
        self.keep_running = keep_running;
        self
    }

    /// `program` is this program, which also serves as the holder.
    pub fn new(dir: &Path, program: std::io::Result<PathBuf>, sandbox: Sandbox) -> Self {
        let holder = program
            .map_err(|error| format!("cannot find the backend program: {error}"))
            .and_then(|program| Holder::new(dir, program).map_err(|error| error.to_string()));
        Self {
            dir: dir.to_path_buf(),
            holder,
            sandbox,
            keep_running: false,
            leases: Mutex::default(),
            typists: Arc::default(),
            attached: Arc::default(),
            readers: Arc::default(),
            records: tokio::sync::Mutex::default(),
        }
    }

    /// The program in the sandbox of its terminal, with the access and network asked for. Fails closed:
    /// when the sandbox cannot run (no sandbox tool, or a profile that cannot be made), the terminal
    /// does not start. With the sandbox setting off, the program is started as it is.
    async fn wrap(
        &self,
        spec: OpenSpec,
        agent: AgentKind,
        access: Access,
        network: Network,
    ) -> Result<(OpenSpec, Lease), RpcError> {
        let jail = Jail {
            agent: Agent::from_kind(agent),
            project: spec.cwd.clone(),
            access,
            network,
            endpoint: None,
            relay: None,
        };
        let process = ProcessSpec {
            program: spec.program,
            args: spec.args.iter().map(OsString::from).collect(),
            cwd: spec.cwd,
            env_set: spec.env_set,
            env_remove: spec.env_remove,
            env_keep: Vec::new(),
        };
        let wrapped = self
            .sandbox
            .wrap_for_own_terminal(process, &jail)
            .await
            .map_err(|error| RpcError::new(RpcError::WRONG_STATE, error.to_string()))?;
        let args = wrapped
            .spec
            .args
            .into_iter()
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| invalid("the sandbox made an argument that is not text"))
            })
            .collect::<Result<Vec<String>, RpcError>>()?;
        let spec = OpenSpec {
            program: wrapped.spec.program,
            args,
            cwd: wrapped.spec.cwd,
            env_set: wrapped.spec.env_set,
            env_remove: wrapped.spec.env_remove,
            size: spec.size,
            keep_running: spec.keep_running,
        };
        Ok((spec, wrapped.lease))
    }

    /// Keeps the placeholders of an open terminal until the terminal is closed.
    fn keep(&self, id: &str, lease: Lease) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        leases.insert(id.to_owned(), lease);
    }

    /// Releases the placeholders of a terminal that is closed.
    fn release(&self, id: &str) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        leases.remove(id);
    }

    /// Releases the placeholders of terminals whose programs have ended or are gone. Nothing else
    /// releases them when a terminal ends without being closed.
    fn release_ended(&self, listed: &[terminal::TerminalInfo]) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        leases.retain(|held, _| still_running(listed, held));
    }

    /// The agent session a terminal was opened for, kept beside the terminal so that it still
    /// counts after a restart of the backend.
    fn record_path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.session"))
    }

    /// Whether a terminal that still runs, among those listed, has the session recorded.
    fn live_with(
        &self,
        listed: &[terminal::TerminalInfo],
        session: &str,
    ) -> Result<bool, RpcError> {
        for info in listed.iter().filter(|info| info.exit.is_none()) {
            if self.recorded(&info.id)?.as_deref() == Some(session) {
                return Ok(true);
            }
        }
        Ok(false)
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

    /// Finds the terminals that are still running from before this start, and removes the records
    /// of those that have ended. Returns the ids of the running ones that have a session.
    pub async fn adopt(&self) -> Result<Vec<String>, RpcError> {
        let _records = self.records.lock().await;
        // Terminals are not offered on this system yet, so there is nothing to find again.
        let Ok(holder) = self.holder() else { return Ok(Vec::new()) };
        let listed = blocking(move || terminal::list(&holder)).await?;
        self.forget_records(&listed)?;
        self.release_ended(&listed);
        let mut found = Vec::new();
        for info in listed.iter().filter(|info| info.exit.is_none()) {
            if self.recorded(&info.id)?.is_some() {
                found.push(info.id.clone());
            }
        }
        Ok(found)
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
        let listing = holder.clone();
        let listed = blocking(move || terminal::list(&listing)).await?;
        self.forget_records(&listed)?;
        self.release_ended(&listed);
        if let Some(session) = &open.resume {
            // Two terminals on one session would be two programs on its history. The records lock
            // is held here, so a second open waits and then sees the first one's record.
            if self.live_with(&listed, session)? {
                let message = "this session is open in a terminal already; end that terminal first";
                return Err(RpcError::new(RpcError::WRONG_STATE, message));
            }
        }
        let name = program_name(open.agent);
        let program = find_program(name)
            .map_err(|error| RpcError::new(RpcError::WRONG_STATE, error.to_string()))?;
        let args = match &open.resume {
            Some(session) => resume_args(open.agent, session).map_err(invalid)?,
            None => Vec::new(),
        };
        let spec = spec(program, args, &open, self.keep_running);
        let access = open.access.unwrap_or_default();
        let (spec, lease) =
            self.wrap(spec, open.agent, access, open.network.unwrap_or_default()).await?;
        let started_in = holder.clone();
        let info = blocking(move || terminal::open(&started_in, &spec)).await?;
        self.keep(&info.id, lease);
        if open.resume.is_some()
            && let Some(exit) = early_exit(&holder, &info.id).await
            && exit.code != Some(0)
        {
            let id = info.id.clone();
            blocking(move || terminal::close(&holder, &id)).await?;
            self.release(&info.id);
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
            self.release(&info.id);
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

    /// What the screen of a terminal shows, read the way the holder's output is followed. The same
    /// rules as an attach apply: the caller must be the user, not an agent.
    async fn read_screen(&self, request: ReadScreen) -> Result<Value, RpcError> {
        check_id(&request.terminal)?;
        let holder = self.holder()?;
        let readers = self.readers.clone();
        let options = read_options(&request);
        let id = request.terminal;
        let work = move || -> Result<ScreenText, RpcError> {
            let mut readers = readers
                .lock()
                .map_err(|_| RpcError::new(RpcError::INTERNAL, "the readers are unavailable"))?;
            let reader = reader_slot(
                &mut readers,
                &id,
                || terminal::list(&holder).map_err(failed),
                || terminal::open_reader(&holder, &id, READ_SIZE).map_err(failed),
            )?;
            Ok(reader.read(&options))
        };
        match tokio::task::spawn_blocking(work).await {
            Ok(screen) => Ok(screen_json(screen?)),
            Err(error) => Err(RpcError::new(RpcError::INTERNAL, error.to_string())),
        }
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
            "terminal.read" => self.read_screen(read(params)?).await?,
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
                if let Ok(mut readers) = self.readers.lock() {
                    readers.remove(&close.terminal);
                }
                let id = close.terminal.clone();
                blocking(move || terminal::close(&holder, &id)).await?;
                self.release(&close.terminal);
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
        self.release_ended(&listed);
        self.live_with(&listed, session)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// With the sandbox on and no sandbox tool, the program does not start on its terminal.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_program_does_not_start_on_a_terminal_without_the_sandbox_tool() {
        let folder = tempfile::tempdir().unwrap();
        let layout = yukioshi_agent_sandbox::Layout {
            home: folder.path().join("home"),
            backend: folder.path().join("backend"),
            job_tools: folder.path().join("jobs"),
        };
        let sandbox =
            Sandbox::new(yukioshi_agent_sandbox::Setting::On, layout).with_tool_dirs(Vec::new());
        let terminals = Terminals::new(folder.path(), Ok(PathBuf::from("/bin/true")), sandbox);
        let spec = OpenSpec {
            program: PathBuf::from("/bin/true"),
            args: Vec::new(),
            cwd: folder.path().to_path_buf(),
            env_set: BTreeMap::new(),
            env_remove: Vec::new(),
            size: Size { cols: 80, rows: 24 },
            keep_running: false,
        };
        let refused = terminals.wrap(spec, AgentKind::Claude, Access::Project, Network::Off).await;
        assert!(refused.is_err(), "a program started on a terminal without its sandbox");
    }

    /// A sandbox that is off, for tests of the terminal itself: `/bin/true` needs no profile.
    fn sandbox_off(folder: &Path) -> Sandbox {
        let layout = yukioshi_agent_sandbox::Layout {
            home: folder.join("home"),
            backend: folder.join("backend"),
            job_tools: folder.join("jobs"),
        };
        Sandbox::new(yukioshi_agent_sandbox::Setting::Off, layout)
    }

    #[tokio::test]
    async fn a_screen_is_read_only_for_a_well_formed_terminal_id() {
        let folder = tempfile::tempdir().unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );
        let refused =
            terminals.call(&Peer::default(), "terminal.read", json!({"terminal": "../x"})).await;
        assert_eq!(refused.err().map(|error| error.code), Some(RpcError::INVALID_PARAMS));
    }

    #[tokio::test]
    async fn a_terminal_that_is_not_running_is_refused_as_an_attach_refuses_it() {
        let folder = tempfile::tempdir().unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );
        let peer = Peer::default();
        let read = terminals.call(&peer, "terminal.read", json!({"terminal": "abcdef01"})).await;
        let attach = terminals
            .call(&peer, "terminal.attach", json!({"terminal": "abcdef01", "cols": 80, "rows": 24}))
            .await;
        let read = read.err().map(|error| error.code);
        assert!(read.is_some());
        assert_eq!(read, attach.err().map(|error| error.code));
    }

    #[test]
    fn a_session_is_held_only_by_a_live_terminal_that_has_it_recorded() {
        use yukioshi_agent_terminal::{Exit, TerminalInfo};
        let folder = tempfile::tempdir().unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );
        let info = |id: &str, exit: Option<Exit>| TerminalInfo {
            id: id.into(),
            pid: 1,
            program: PathBuf::from("/bin/true"),
            cwd: folder.path().to_path_buf(),
            size: Size { cols: 80, rows: 24 },
            exit,
            outdated: None,
        };
        let live = "a".repeat(32);
        let ended = "b".repeat(32);
        fs::write(terminals.record_path(&live), "session-live").unwrap();
        fs::write(terminals.record_path(&ended), "session-ended").unwrap();
        let listed = [info(&live, None), info(&ended, Some(Exit { code: Some(0), signal: None }))];

        assert!(terminals.live_with(&listed, "session-live").unwrap());
        assert!(!terminals.live_with(&listed, "session-ended").unwrap(), "an ended one holds none");
        assert!(!terminals.live_with(&listed, "session-other").unwrap());
    }

    #[tokio::test]
    async fn the_record_of_an_ended_terminal_is_removed_and_others_stay() {
        let folder = tempfile::tempdir().unwrap();
        let gone = "0".repeat(32);
        fs::write(folder.path().join(format!("{gone}.session")), "session-1").unwrap();
        fs::write(folder.path().join("notes.txt"), "keep").unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );

        assert!(!terminals.holds("session-1").await.unwrap());

        assert!(!folder.path().join(format!("{gone}.session")).exists());
        assert!(folder.path().join("notes.txt").exists());
    }

    #[tokio::test]
    async fn a_start_removes_the_records_of_terminals_that_have_ended() {
        let folder = tempfile::tempdir().unwrap();
        let gone = "1".repeat(32);
        fs::write(folder.path().join(format!("{gone}.session")), "session-2").unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );

        assert!(terminals.adopt().await.unwrap().is_empty());

        assert!(!folder.path().join(format!("{gone}.session")).exists());
    }

    fn terminal_info(id: &str, exit: bool) -> yukioshi_agent_terminal::TerminalInfo {
        use yukioshi_agent_terminal::{Exit, TerminalInfo};
        let exit = exit.then_some(Exit { code: Some(0), signal: None });
        TerminalInfo {
            id: id.into(),
            pid: 1,
            program: PathBuf::from("/bin/true"),
            cwd: PathBuf::from("/"),
            size: Size { cols: 80, rows: 24 },
            exit,
            outdated: None,
        }
    }

    /// Readers of terminals that have ended do not keep a full room for good: a new reader takes
    /// the place of the first of them.
    #[test]
    fn readers_of_ended_terminals_make_room_for_a_new_reader() {
        let mut readers: HashMap<String, u8> =
            (0..MAX_READERS).map(|n| (format!("old{n}"), 0)).collect();
        let listed: Vec<_> =
            (0..MAX_READERS).map(|n| terminal_info(&format!("old{n}"), true)).collect();
        let reader = reader_slot(&mut readers, "new", || Ok(listed), || Ok(1));
        assert_eq!(reader.map(|reader| *reader).ok(), Some(1));
        assert_eq!(readers.len(), 1, "the readers of the ended terminals are gone");
    }

    #[test]
    fn a_full_room_of_running_terminals_still_refuses_a_new_reader() {
        let mut readers: HashMap<String, u8> =
            (0..MAX_READERS).map(|n| (format!("live{n}"), 0)).collect();
        let listed: Vec<_> =
            (0..MAX_READERS).map(|n| terminal_info(&format!("live{n}"), false)).collect();
        let refused = reader_slot(&mut readers, "new", || Ok(listed), || Ok(1));
        assert_eq!(refused.err().map(|error| error.code), Some(RpcError::WRONG_STATE));
        assert_eq!(readers.len(), MAX_READERS);
    }

    /// The placeholders of a terminal are kept while its program runs, and released when it has
    /// ended without a close.
    #[tokio::test]
    async fn the_placeholders_of_a_terminal_that_has_ended_are_released() {
        let folder = tempfile::tempdir().unwrap();
        let terminals = Terminals::new(
            folder.path(),
            Ok(PathBuf::from("/bin/true")),
            sandbox_off(folder.path()),
        );
        let spec = OpenSpec {
            program: PathBuf::from("/bin/true"),
            args: Vec::new(),
            cwd: folder.path().to_path_buf(),
            env_set: BTreeMap::new(),
            env_remove: Vec::new(),
            size: Size { cols: 80, rows: 24 },
            keep_running: false,
        };
        let (_, lease) =
            terminals.wrap(spec, AgentKind::Claude, Access::Project, Network::Off).await.unwrap();
        let id = "c".repeat(32);
        terminals.keep(&id, lease);

        terminals.release_ended(&[terminal_info(&id, false)]);
        assert_eq!(terminals.leases.lock().unwrap().len(), 1, "a running program keeps its lease");

        terminals.release_ended(&[terminal_info(&id, true)]);
        assert!(terminals.leases.lock().unwrap().is_empty(), "an ended program gives it back");
    }
}
