// Follows the design of herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0), and a few lines come from it.
// Changed for YukiOshi Code. Shared by Unix and Windows: the platform parts are in unix/ and windows/.

//! The client side: starts holders, and talks to them over their sockets.

use std::{
    collections::BTreeMap,
    env, fs,
    io::{self, ErrorKind},
    net::Shutdown,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use crate::{
    AttachOptions, HOLDER_ARG, Holder, OpenSpec, Output, Result, Size, TerminalError, TerminalInfo,
    platform::{
        self,
        ipc::{Stream, check_socket_path, connect, ensure_private_dir},
    },
    protocol::{
        CONTROL, Call, EXITED, INPUT, LOST, MAX_FRAME, OUTPUT, PROTOCOL_VERSION, Reply, Request,
        Spawn, parse_json, read_frame, write_frame, write_json,
    },
    util::{is_id, new_id, remove_if_exists},
};

/// How long a new holder may take to start its program and answer.
const OPEN_WAIT: Duration = Duration::from_secs(10);
const CALL_WAIT: Duration = Duration::from_secs(5);
/// A close waits for the program to end, which takes up to a few seconds.
const CLOSE_WAIT: Duration = Duration::from_secs(15);

pub fn open(holder: &Holder, spec: &OpenSpec) -> Result<TerminalInfo> {
    check_open(spec)?;
    let env = build_env(spec)?;
    ensure_private_dir(&holder.dir)?;
    let id = new_id()?;
    check_socket_path(&holder.socket_path(&id))?;
    let request = Spawn {
        id: id.clone(),
        program: spec.program.clone(),
        args: spec.args.clone(),
        cwd: spec.cwd.clone(),
        env,
        size: spec.size,
        keep_running: spec.keep_running,
    };
    let mut child = start_holder(holder, &id)?;
    let reply = send_spawn(holder, &id, &mut child, &request);
    match reply {
        Ok(Reply::Info { terminal }) => {
            // The holder outlives this call. A thread waits for it, so it is not left as a zombie.
            // Nothing here can report the holder's exit status, so the status is dropped.
            thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(terminal)
        }
        Ok(Reply::Failed { message }) => {
            reap(&mut child);
            Err(TerminalError::Holder(message))
        }
        Ok(other) => {
            reap(&mut child);
            Err(unexpected(&other))
        }
        Err(error) => {
            reap(&mut child);
            Err(error)
        }
    }
}

pub fn list(holder: &Holder) -> Result<Vec<TerminalInfo>> {
    let entries = match fs::read_dir(&holder.dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut terminals = Vec::new();
    for entry in entries {
        let name = entry?.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".sock")) else {
            continue;
        };
        if !is_id(id) {
            continue;
        }
        match call(holder, id, Request::Info, CALL_WAIT) {
            Ok(Reply::Info { terminal }) => terminals.push(terminal),
            // The holder runs another version, so it cannot say more about itself. The others
            // are still listed.
            Err(TerminalError::Version(version)) => terminals.push(outdated_info(id, version)),
            // The holder ended; its stale socket has been removed.
            Err(TerminalError::NotFound(_)) => {}
            Err(error) => return Err(error),
            Ok(other) => return Err(unexpected(&other)),
        }
    }
    terminals.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(terminals)
}

/// What list shows for a terminal whose holder runs another version: its id and version only.
fn outdated_info(id: &str, version: u32) -> TerminalInfo {
    TerminalInfo {
        id: id.to_string(),
        pid: 0,
        program: Default::default(),
        cwd: Default::default(),
        size: Size { cols: 0, rows: 0 },
        exit: None,
        outdated: Some(version),
    }
}

pub fn resize(holder: &Holder, id: &str, size: Size) -> Result<()> {
    expect_done(call(holder, id, Request::Resize { size }, CALL_WAIT)?)
}

pub fn close(holder: &Holder, id: &str) -> Result<()> {
    expect_done(call(holder, id, Request::Close, CLOSE_WAIT)?)
}

pub fn attach(holder: &Holder, id: &str, options: AttachOptions) -> Result<Attachment> {
    let mut stream = connect_terminal(holder, id, CALL_WAIT)?;
    let request = Request::Attach { size: options.size, control: options.control };
    write_json(&mut stream, CONTROL, &Call { version: PROTOCOL_VERSION, request })?;
    let reply = read_reply(&mut stream)?;
    let Reply::Attached { replay_len, controls } = reply else {
        return Err(unexpected(&reply));
    };
    // The attachment waits for output as long as it lasts, so the timeouts of the call go.
    wait_without_limit(&stream)?;
    Ok(Attachment { stream, replay_len, controls })
}

/// Takes the timeouts of a call off its stream. macOS refuses that once the holder has closed its end,
/// as it does right after the exit of the program. What the holder sent before can still be read, and
/// a closed stream never waits, so this is no error.
fn wait_without_limit(stream: &Stream) -> io::Result<()> {
    let taken_off = stream.set_read_timeout(None).and_then(|()| stream.set_write_timeout(None));
    match taken_off {
        Err(error) if cfg!(target_os = "macos") && error.kind() == ErrorKind::InvalidInput => {
            Ok(())
        }
        other => other,
    }
}

/// An attachment to a terminal, before it is split into reading and writing.
pub struct Attachment {
    stream: Stream,
    replay_len: u64,
    controls: bool,
}

impl Attachment {
    pub fn replay_len(&self) -> u64 {
        self.replay_len
    }

    pub fn controls(&self) -> bool {
        self.controls
    }

    pub fn split(self) -> Result<(AttachOutput, AttachInput)> {
        let input = self.stream.try_clone()?;
        Ok((
            AttachOutput { stream: self.stream },
            AttachInput { stream: input, controls: self.controls },
        ))
    }
}

pub struct AttachOutput {
    stream: Stream,
}

impl AttachOutput {
    /// `Ok(None)` once the holder has closed the attachment.
    pub fn next_output(&mut self) -> Result<Option<Output>> {
        let Some(frame) = read_frame(&mut self.stream)? else {
            return Ok(None);
        };
        match frame.kind {
            OUTPUT => Ok(Some(Output::Data(frame.payload))),
            LOST => {
                let bytes: [u8; 8] = frame.payload.as_slice().try_into().map_err(|_| {
                    TerminalError::Holder("a lost-output notice has the wrong size".into())
                })?;
                Ok(Some(Output::Lost(u64::from_le_bytes(bytes))))
            }
            EXITED => Ok(Some(Output::Exited(parse_json(&frame)?))),
            other => {
                Err(TerminalError::Holder(format!("unexpected frame kind {other} from the holder")))
            }
        }
    }
}

impl AttachOutput {
    /// A handle that ends this attachment from another thread. A pending `next_output` then fails.
    pub fn stopper(&self) -> io::Result<Stopper> {
        Ok(Stopper { stream: self.stream.try_clone()? })
    }
}

/// Ends an attachment from any thread. The attachment's reads and the holder see it closed.
pub struct Stopper {
    stream: Stream,
}

impl Stopper {
    pub fn stop(&self) -> io::Result<()> {
        self.stream.shutdown(Shutdown::Both)
    }
}

pub struct AttachInput {
    stream: Stream,
    controls: bool,
}

impl AttachInput {
    /// Types `bytes` into the program. Fails for an attachment that only watches.
    pub fn send(&mut self, bytes: &[u8]) -> Result<()> {
        if !self.controls {
            return Err(TerminalError::ReadOnly);
        }
        if bytes.len() > MAX_FRAME {
            return Err(TerminalError::Invalid(
                "input larger than 1 MiB; send it in pieces".into(),
            ));
        }
        write_frame(&mut self.stream, INPUT, bytes)?;
        Ok(())
    }
}

fn check_open(spec: &OpenSpec) -> Result<()> {
    if spec.size.cols == 0 || spec.size.rows == 0 {
        return Err(TerminalError::Invalid(
            "a terminal needs at least one column and one row".into(),
        ));
    }
    if spec.program.as_os_str().is_empty() {
        return Err(TerminalError::Invalid("no program to run".into()));
    }
    if !spec.cwd.is_dir() {
        return Err(TerminalError::Invalid(format!(
            "folder {} does not exist",
            spec.cwd.display()
        )));
    }
    Ok(())
}

/// The caller's environment, with the changes of the spec. A name or value that is not UTF-8
/// stops the open, because it cannot be sent to the holder without losing it.
fn build_env(spec: &OpenSpec) -> Result<BTreeMap<String, String>> {
    let mut vars = BTreeMap::new();
    for (name, value) in env::vars_os() {
        let name = name.into_string().map_err(|_| {
            TerminalError::Invalid("an environment variable name is not UTF-8".into())
        })?;
        let value = value.into_string().map_err(|_| {
            TerminalError::Invalid(format!("environment variable {name} is not UTF-8"))
        })?;
        vars.insert(name, value);
    }
    for name in &spec.env_remove {
        vars.remove(name);
    }
    vars.extend(spec.env_set.clone());
    Ok(vars)
}

fn start_holder(holder: &Holder, id: &str) -> Result<Child> {
    let mut command = Command::new(&holder.program);
    command
        .arg(HOLDER_ARG)
        .arg(&holder.dir)
        .arg(id)
        .env_clear()
        .current_dir(&holder.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    platform::pty::spawn_holder(&mut command).map_err(|error| {
        TerminalError::Holder(format!("cannot start {}: {error}", holder.program.display()))
    })
}

/// Sends the spawn request and waits for the reply, with a deadline. The reply is read on another
/// thread, so a holder that never answers cannot block the caller.
fn send_spawn(holder: &Holder, id: &str, child: &mut Child, request: &Spawn) -> Result<Reply> {
    let mut stdin =
        child.stdin.take().ok_or_else(|| TerminalError::Holder("holder has no input".into()))?;
    write_json(&mut stdin, CONTROL, request)?;
    drop(stdin);
    let mut stdout =
        child.stdout.take().ok_or_else(|| TerminalError::Holder("holder has no output".into()))?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        // The receiver is gone only after the deadline, when nobody wants the reply any more.
        let _ = sender.send(read_reply(&mut stdout));
    });
    match receiver.recv_timeout(OPEN_WAIT) {
        Ok(reply) => reply,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            // The program may already run: end it through its holder, which can still answer, before
            // the holder itself is killed. The reply is not needed.
            let _ = call(holder, id, Request::Close, CALL_WAIT);
            Err(TerminalError::Holder(format!(
                "the terminal did not start within {} seconds",
                OPEN_WAIT.as_secs()
            )))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            Err(TerminalError::Holder("the terminal ended before it started".into()))
        }
    }
}

fn reap(child: &mut Child) {
    // Killing a holder that already ended is not an error; waiting reaps it.
    let _ = child.kill();
    let _ = child.wait();
}

fn connect_terminal(holder: &Holder, id: &str, wait: Duration) -> Result<Stream> {
    if !is_id(id) {
        return Err(TerminalError::Invalid(format!("{id} is not a terminal id")));
    }
    let path = holder.socket_path(id);
    check_socket_path(&path)?;
    match connect(&path, wait) {
        Ok(stream) => Ok(stream),
        Err(error)
            if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            // Nothing listens for a socket whose holder ended: remove it, so list does not see it.
            remove_if_exists(&path)?;
            Err(TerminalError::NotFound(id.to_string()))
        }
        Err(error) => Err(error.into()),
    }
}

fn call(holder: &Holder, id: &str, request: Request, wait: Duration) -> Result<Reply> {
    let mut stream = connect_terminal(holder, id, wait)?;
    write_json(&mut stream, CONTROL, &Call { version: PROTOCOL_VERSION, request })?;
    match read_reply(&mut stream) {
        // A holder that ends while a call is in flight drops the connection; the terminal is gone.
        Err(TerminalError::Io(error))
            if matches!(error.kind(), ErrorKind::ConnectionReset | ErrorKind::BrokenPipe) =>
        {
            Err(TerminalError::NotFound(id.to_string()))
        }
        reply => reply,
    }
}

fn read_reply(stream: &mut impl io::Read) -> Result<Reply> {
    let frame = read_frame(stream)?.ok_or_else(|| {
        TerminalError::Holder("the terminal closed the connection without answering".into())
    })?;
    match parse_json::<Reply>(&frame)? {
        Reply::VersionMismatch { version } => Err(TerminalError::Version(version)),
        Reply::Failed { message } => Err(TerminalError::Holder(message)),
        reply => Ok(reply),
    }
}

fn expect_done(reply: Reply) -> Result<()> {
    match reply {
        Reply::Done => Ok(()),
        other => Err(unexpected(&other)),
    }
}

fn unexpected(reply: &Reply) -> TerminalError {
    TerminalError::Holder(format!("unexpected reply from the terminal: {reply:?}"))
}
