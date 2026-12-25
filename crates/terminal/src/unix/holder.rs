// Follows the design of herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0), and a few lines come from it.
// Changed for YukiOshi Code.

//! The holder of one terminal: owns the pseudo-terminal, keeps its last output, and serves
//! attached clients until the program has ended and nobody has looked at it for a while.

use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::{
            net::{UnixListener, UnixStream},
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use super::{
    pty,
    socket::{check_socket_path, ensure_private_dir, is_id, peer_is_same_user, remove_if_exists},
};
use crate::{
    Exit, Size, TAIL_BYTES, TerminalError, TerminalInfo,
    protocol::{
        CHUNK, CONTROL, Call, EXITED, INPUT, LOST, OUTPUT, PROTOCOL_VERSION, Reply, Request, Spawn,
    },
    protocol::{parse_json, read_frame, write_frame, write_json},
    ring::Ring,
};

/// How long an ended terminal stays listed and attachable before its holder exits.
const LINGER: Duration = Duration::from_secs(10 * 60);
/// After a hang-up, how long the program may take before it is killed.
const HANGUP_WAIT: Duration = Duration::from_secs(2);
const KILL_WAIT: Duration = Duration::from_secs(3);
/// After the program has ended, how long to wait for output that is still in the pipe. A
/// grandchild may hold the terminal open for longer than that.
const OUTPUT_DRAIN: Duration = Duration::from_millis(300);
const POLL_MS: i32 = 100;
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// How long the program gets to redraw after a size change that only nudges it.
const NUDGE_WAIT: Duration = Duration::from_millis(30);
/// How long a holder that is finishing waits for attached clients to notice.
const DETACH_WAIT: Duration = Duration::from_secs(1);
/// Longest a waiting thread sleeps before it checks again whether its client has gone.
const WAKE: Duration = Duration::from_millis(250);
/// How long a write to an attached client may wait. A client that stops reading must not keep
/// its attachment, and so the holder, alive for ever.
const CLIENT_WRITE_WAIT: Duration = Duration::from_secs(5);

struct Shared {
    id: String,
    pid: u32,
    program: PathBuf,
    cwd: PathBuf,
    socket: PathBuf,
    master: File,
    state: Mutex<State>,
    changed: Condvar,
    finished: AtomicBool,
}

struct State {
    ring: Ring,
    size: Size,
    exit: Option<Exit>,
    exited_at: Option<Instant>,
    /// The output pipe has ended, so nothing more will arrive.
    output_done: bool,
    /// The attachment that may type. A new typist takes over from the previous one.
    controller: Option<u64>,
    next_connection: u64,
    attached: usize,
}

enum Step {
    Data(Vec<u8>),
    Lost(u64),
    Ended(Exit),
    Gone,
}

/// Runs the holder of terminal `id` in `dir`. The spawn request is read from standard input, and
/// the reply is written to standard output. Returns once the terminal is closed, or once it has
/// ended and nobody has attached for `LINGER`.
pub fn run_holder(dir: &Path, id: &str) -> crate::Result<()> {
    if !is_id(id) {
        return Err(TerminalError::Invalid("a terminal id is 32 lower-case hex digits".into()));
    }
    ensure_private_dir(dir)?;
    let socket = dir.join(format!("{id}.sock"));
    let staging = dir.join(format!("{id}.sock.new"));
    check_socket_path(&socket)?;
    remove_if_exists(&staging)?;
    let listener = UnixListener::bind(&staging)?;

    let spawn: Spawn = match read_frame(&mut io::stdin().lock())? {
        Some(frame) => parse_json(&frame)?,
        None => return Err(TerminalError::Invalid("no spawn request on standard input".into())),
    };
    let (master, child) = match start_program(&spawn) {
        Ok(started) => started,
        Err(error) => {
            report_failure(&staging, &format!("cannot start {}: {error}", spawn.program.display()));
            return Err(error.into());
        }
    };
    if let Err(error) = fs::rename(&staging, &socket) {
        report_failure(&staging, &format!("cannot publish the terminal socket: {error}"));
        return Err(error.into());
    }
    let shared = Arc::new(Shared::new(id, &spawn, master, child.id(), socket.clone()));
    write_json(&mut io::stdout().lock(), CONTROL, &Reply::Info { terminal: shared.info() })?;
    detach_stdio()?;

    spawn_thread({
        let shared = shared.clone();
        move || pump_output(&shared)
    })?;
    spawn_thread({
        let shared = shared.clone();
        move || wait_for_program(&shared, child)
    })?;
    serve_until_done(&listener, &shared)?;
    remove_if_exists(&socket)?;
    Ok(())
}

fn start_program(spawn: &Spawn) -> io::Result<(File, Child)> {
    let (master, slave) = pty::open(spawn.size)?;
    let child = pty::spawn(spawn, slave)?;
    Ok((master, child))
}

/// Tells the client why the holder could not start, then the holder ends with the error. If the
/// client has already gone, the client sees its reply pipe close, which is also an error.
fn report_failure(staging: &Path, message: &str) {
    let _ = remove_if_exists(staging);
    let _ = write_json(
        &mut io::stdout().lock(),
        CONTROL,
        &Reply::Failed { message: message.to_string() },
    );
}

/// Points standard input and output at the null device, so that nothing it might write blocks
/// the client that started this holder.
fn detach_stdio() -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    for fd in [0, 1] {
        // SAFETY: both descriptors are valid; dup2 replaces the old standard stream.
        if unsafe { libc::dup2(null.as_raw_fd(), fd) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn spawn_thread(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().spawn(work).map(drop)
}

fn serve_until_done(listener: &UnixListener, shared: &Arc<Shared>) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    while !shared.should_stop() {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                let shared = shared.clone();
                // A connection that fails only ends that client; the terminal goes on.
                let _ = spawn_thread(move || {
                    let _ = serve(&shared, stream);
                });
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    // Clients still attached when the holder ends are cut off; the wait only gives them a moment
    // to read the exit first.
    let _ = shared.wait_until(DETACH_WAIT, |state| state.attached == 0);
    Ok(())
}

fn serve(shared: &Arc<Shared>, mut stream: UnixStream) -> io::Result<()> {
    if !peer_is_same_user(&stream)? {
        return Ok(());
    }
    let Some(frame) = read_frame(&mut stream)? else {
        return Ok(());
    };
    let call: Call = match parse_json(&frame) {
        Ok(call) => call,
        Err(error) => {
            let message = format!("the request is not valid: {error}");
            return write_json(&mut stream, CONTROL, &Reply::Failed { message });
        }
    };
    if call.version != PROTOCOL_VERSION {
        return write_json(
            &mut stream,
            CONTROL,
            &Reply::VersionMismatch { version: PROTOCOL_VERSION },
        );
    }
    match call.request {
        Request::Info => write_json(&mut stream, CONTROL, &Reply::Info { terminal: shared.info() }),
        Request::Resize { size } => write_result(&mut stream, shared.resize(size)),
        Request::Close => {
            // The socket goes first, so that no client finds a terminal that is already closed.
            // The reply goes before the holder may end, so that the client always gets it.
            let result = shared.close();
            remove_if_exists(&shared.socket)?;
            let written = write_result(&mut stream, result);
            shared.finished.store(true, Ordering::SeqCst);
            written
        }
        Request::Attach { size, control } => shared.attach(stream, size, control),
    }
}

fn write_result(stream: &mut UnixStream, result: crate::Result<()>) -> io::Result<()> {
    let reply = match result {
        Ok(()) => Reply::Done,
        Err(error) => Reply::Failed { message: error.to_string() },
    };
    write_json(stream, CONTROL, &reply)
}

fn check_size(size: Size) -> crate::Result<()> {
    if size.cols == 0 || size.rows == 0 {
        return Err(TerminalError::Invalid(
            "a terminal needs at least one column and one row".into(),
        ));
    }
    Ok(())
}

impl Shared {
    fn new(id: &str, spawn: &Spawn, master: File, pid: u32, socket: PathBuf) -> Self {
        Self {
            id: id.to_string(),
            pid,
            program: spawn.program.clone(),
            cwd: spawn.cwd.clone(),
            socket,
            master,
            state: Mutex::new(State {
                ring: Ring::new(TAIL_BYTES),
                size: spawn.size,
                exit: None,
                exited_at: None,
                output_done: false,
                controller: None,
                next_connection: 0,
                attached: 0,
            }),
            changed: Condvar::new(),
            finished: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A panicked thread leaves the state as it was; the holder keeps serving with it.
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Sleeps until a change is announced or `timeout` passes, whichever comes first.
    fn wait_slice<'a>(
        &self,
        state: MutexGuard<'a, State>,
        timeout: Duration,
    ) -> MutexGuard<'a, State> {
        match self.changed.wait_timeout(state, timeout.min(WAKE)) {
            Ok((guard, _)) => guard,
            Err(poisoned) => poisoned.into_inner().0,
        }
    }

    /// Waits until `done` holds or `timeout` passes. Returns whether it holds.
    fn wait_until(&self, timeout: Duration, done: impl Fn(&State) -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            if done(&state) {
                return true;
            }
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self.wait_slice(state, left);
        }
    }

    fn info(&self) -> TerminalInfo {
        let state = self.lock();
        TerminalInfo {
            id: self.id.clone(),
            pid: self.pid,
            program: self.program.clone(),
            cwd: self.cwd.clone(),
            size: state.size,
            exit: state.exit,
        }
    }

    fn should_stop(&self) -> bool {
        if self.finished.load(Ordering::SeqCst) {
            return true;
        }
        let state = self.lock();
        state.attached == 0 && state.exited_at.is_some_and(|at| at.elapsed() >= LINGER)
    }

    fn push_output(&self, data: &[u8]) {
        self.lock().ring.push(data);
        self.changed.notify_all();
    }

    fn output_expired(&self) -> bool {
        self.lock().exited_at.is_some_and(|at| at.elapsed() >= OUTPUT_DRAIN)
    }

    fn finish_output(&self) {
        self.lock().output_done = true;
        self.changed.notify_all();
    }

    fn record_exit(&self, exit: Exit) {
        let mut state = self.lock();
        state.exit = Some(exit);
        state.exited_at = Some(Instant::now());
        drop(state);
        self.changed.notify_all();
    }

    fn resize(&self, size: Size) -> crate::Result<()> {
        check_size(size)?;
        pty::set_size(&self.master, size)?;
        self.lock().size = size;
        Ok(())
    }

    /// Ends the program: hang-up first, then a kill. Returns once it has ended.
    fn close(&self) -> crate::Result<()> {
        if self.lock().exit.is_some() {
            // The shell or program may have left jobs in its group, which outlive it.
            pty::signal_group(self.pid, libc::SIGKILL)?;
            return Ok(());
        }
        pty::signal_group(self.pid, libc::SIGHUP)?;
        if self.wait_until(HANGUP_WAIT, |state| state.exit.is_some()) {
            return Ok(());
        }
        pty::signal_group(self.pid, libc::SIGKILL)?;
        if self.wait_until(KILL_WAIT, |state| state.exit.is_some()) {
            return Ok(());
        }
        Err(TerminalError::Holder("the program did not end, even after SIGKILL".into()))
    }

    fn attach(
        self: &Arc<Self>,
        mut stream: UnixStream,
        size: Size,
        control: bool,
    ) -> io::Result<()> {
        stream.set_write_timeout(Some(CLIENT_WRITE_WAIT))?;
        if let Err(error) = check_size(size) {
            return write_result(&mut stream, Err(error));
        }
        let (connection, start, replay_len) = self.register(control);
        let outcome = self.stream_to(connection, &mut stream, start, size, control, replay_len);
        self.unregister(connection);
        outcome
    }

    fn stream_to(
        self: &Arc<Self>,
        connection: u64,
        stream: &mut UnixStream,
        start: u64,
        size: Size,
        control: bool,
        replay_len: u64,
    ) -> io::Result<()> {
        write_json(stream, CONTROL, &Reply::Attached { replay_len, controls: control })?;
        self.fit(size)?;
        let gone = Arc::new(AtomicBool::new(false));
        let input = stream.try_clone()?;
        spawn_thread({
            let (shared, gone) = (self.clone(), gone.clone());
            move || {
                shared.read_input(connection, input);
                gone.store(true, Ordering::SeqCst);
                shared.changed.notify_all();
            }
        })?;
        let outcome = self.send_output(stream, start, &gone);
        // Wakes the input thread, which may be blocked reading from this client.
        let _ = stream.shutdown(std::net::Shutdown::Both);
        outcome
    }

    fn register(&self, control: bool) -> (u64, u64, u64) {
        let mut state = self.lock();
        let connection = state.next_connection;
        state.next_connection += 1;
        if control {
            state.controller = Some(connection);
        }
        state.attached += 1;
        let start = state.ring.start();
        let replay_len = state.ring.end() - start;
        (connection, start, replay_len)
    }

    fn unregister(&self, connection: u64) {
        let mut state = self.lock();
        if state.controller == Some(connection) {
            state.controller = None;
        }
        state.attached -= 1;
        drop(state);
        self.changed.notify_all();
    }

    /// Sets the size the program sees. The same size sends no change signal, so it is changed by
    /// one row first and set back, which makes the program redraw its screen.
    fn fit(&self, size: Size) -> io::Result<()> {
        let state = self.lock();
        if state.exit.is_some() {
            // Nothing is left to redraw once the program has ended.
            return Ok(());
        }
        drop(state);
        if self.lock().size == size {
            let rows = if size.rows > 1 { size.rows - 1 } else { size.rows + 1 };
            pty::set_size(&self.master, Size { cols: size.cols, rows })?;
            thread::sleep(NUDGE_WAIT);
        }
        pty::set_size(&self.master, size)?;
        self.lock().size = size;
        Ok(())
    }

    fn read_input(&self, connection: u64, mut stream: UnixStream) {
        while let Ok(Some(frame)) = read_frame(&mut stream) {
            if frame.kind != INPUT || !self.is_controller(connection) {
                continue;
            }
            // A failed write means the program can no longer take input; its exit is reported to
            // the client by the output side, so the input side just stops.
            if (&self.master).write_all(&frame.payload).is_err() {
                return;
            }
        }
    }

    fn is_controller(&self, connection: u64) -> bool {
        self.lock().controller == Some(connection)
    }

    fn next_step(&self, offset: &mut u64, gone: &AtomicBool) -> Step {
        let mut state = self.lock();
        loop {
            if gone.load(Ordering::SeqCst) {
                return Step::Gone;
            }
            if *offset < state.ring.start() {
                let lost = state.ring.start() - *offset;
                *offset = state.ring.start();
                return Step::Lost(lost);
            }
            if *offset < state.ring.end() {
                let data = state.ring.read_from(*offset, CHUNK);
                *offset += data.len() as u64;
                return Step::Data(data);
            }
            if let (Some(exit), true) = (state.exit, state.output_done) {
                return Step::Ended(exit);
            }
            state = self.wait_slice(state, WAKE);
        }
    }

    fn send_output(
        &self,
        stream: &mut UnixStream,
        mut offset: u64,
        gone: &AtomicBool,
    ) -> io::Result<()> {
        loop {
            match self.next_step(&mut offset, gone) {
                Step::Data(bytes) => write_frame(stream, OUTPUT, &bytes)?,
                Step::Lost(count) => write_frame(stream, LOST, &count.to_le_bytes())?,
                Step::Ended(exit) => return write_json(stream, EXITED, &exit),
                Step::Gone => return Ok(()),
            }
        }
    }
}

/// Reads the program's output until its end, and keeps it for attached clients.
fn pump_output(shared: &Shared) {
    let mut buffer = vec![0u8; CHUNK];
    while !shared.output_expired() {
        // A poll error ends the output, as the terminal can no longer be read.
        match pty::poll_readable(&shared.master, POLL_MS) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => break,
        }
        match (&shared.master).read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => shared.push_output(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // EIO is how Linux reports that the program's side has closed the terminal.
            Err(_) => break,
        }
    }
    shared.finish_output();
}

fn wait_for_program(shared: &Shared, mut child: Child) {
    // If the status cannot be read, the program has ended all the same; the exit stays unknown.
    let exit = match child.wait() {
        Ok(status) => Exit { code: status.code(), signal: status.signal() },
        Err(_) => Exit { code: None, signal: None },
    };
    shared.record_exit(exit);
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, os::unix::net::UnixStream, sync::mpsc};

    use super::*;

    #[test]
    fn a_client_that_stops_reading_is_dropped_instead_of_holding_the_terminal() {
        let size = Size { cols: 80, rows: 24 };
        let (master, _slave) = pty::open(size).expect("a pseudo-terminal");
        let spawn = Spawn {
            id: "0".repeat(32),
            program: "/bin/true".into(),
            args: Vec::new(),
            cwd: "/".into(),
            env: BTreeMap::new(),
            size,
        };
        let shared = Arc::new(Shared::new(&spawn.id, &spawn, master, 0, PathBuf::from("/unused")));
        shared.push_output(&vec![b'x'; TAIL_BYTES]);
        // The client end is kept open and never read, like a viewer that is suspended.
        let (server, _client) = UnixStream::pair().expect("a socket pair");
        let (sender, receiver) = mpsc::channel();
        let attaching = shared.clone();
        spawn_thread(move || {
            let _ = sender.send(attaching.attach(server, size, false));
        })
        .expect("a thread");

        let outcome = receiver.recv_timeout(Duration::from_secs(30));
        assert!(outcome.expect("the attachment ends").is_err(), "a stuck client is an error");
    }
}
