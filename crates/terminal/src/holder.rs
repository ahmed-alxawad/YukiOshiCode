// Follows the design of herdr-core (https://github.com/herdrdev/herdr-core at b7a5ad18f4c9, Apache-2.0), and a few lines come from it.
// Changed for YukiOshi Code. Shared by Unix and Windows: the platform parts are in unix/ and windows/.

//! The holder of one terminal: owns the pseudo-terminal, keeps its last output, and serves
//! attached clients until the program has ended and nobody has looked at it for a while.

use std::{
    io::{self, Read},
    net::Shutdown,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    Exit, Size, TAIL_BYTES, TerminalError, TerminalInfo,
    input::{self, Input},
    platform::{
        self,
        ipc::{Listener, Stream, check_socket_path, ensure_private_dir, peer_is_same_user},
        pty::{Group, Master},
    },
    protocol::{
        CHUNK, CONTROL, Call, EXITED, INPUT, LOST, OUTPUT, PROTOCOL_VERSION, Reply, Request, Spawn,
    },
    protocol::{parse_json, read_frame, write_frame, write_json},
    ring::Ring,
    util::{is_id, remove_if_exists},
};

/// How long an ended terminal stays listed and attachable before its holder exits.
const LINGER: Duration = Duration::from_secs(10 * 60);
/// Without a backend for this long, the holder ends its program unless `keep_running` is set.
const IDLE_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);
/// After a hang-up, how long the program may take before it is killed.
const HANGUP_WAIT: Duration = Duration::from_secs(2);
const KILL_WAIT: Duration = Duration::from_secs(3);
/// After the program has ended, how long to wait for output that is still in the pipe. A
/// grandchild may hold the terminal open for longer than that.
const OUTPUT_DRAIN: Duration = Duration::from_millis(300);
const POLL_MS: i32 = 100;
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// How long the program gets to redraw after a size change that only nudges it.
/// How long a holder that is finishing waits for attached clients to notice.
const DETACH_WAIT: Duration = Duration::from_secs(1);
/// Longest a waiting thread sleeps before it checks again whether its client has gone.
const WAKE: Duration = Duration::from_millis(250);
/// Connections one holder keeps open at once. Attached clients give their place back once they
/// are attached (see `serve`), so that the quick calls are not shut out by them.
const MAX_OPEN_CONNECTIONS: usize = 64;
/// Attached clients one holder serves at once. Further ones are refused.
const MAX_ATTACHED: usize = 256;
/// How long a new connection may take to send its first request before it is cut off.
const FIRST_REQUEST_WAIT: Duration = Duration::from_secs(5);
/// How long a write to an attached client may wait. A client that stops reading must not keep
/// its attachment, and so the holder, alive for ever.
const CLIENT_WRITE_WAIT: Duration = Duration::from_secs(5);

struct Shared {
    id: String,
    pid: u32,
    program: PathBuf,
    cwd: PathBuf,
    socket: PathBuf,
    /// How long an ended program's terminal stays listed while nobody is attached.
    linger: Duration,
    /// How long no backend may stay away before a running program is ended.
    idle_limit: Duration,
    /// Set by the spawn request: a running program is then never ended for being idle.
    keep_running: bool,
    master: Master,
    group: Group,
    /// Input of attached clients, waiting for the writer thread to take it to the program.
    input: Arc<Input>,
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
    /// When a backend last connected or left.
    last_seen: Instant,
}

enum Step {
    Data(Vec<u8>),
    Lost(u64),
    Ended(Exit),
    Gone,
}

/// How long an ended terminal lingers and how long a running one may go without a backend.
#[derive(Clone, Copy)]
struct Limits {
    linger: Duration,
    idle: Duration,
}

/// Runs the holder of terminal `id` in `dir`. The spawn request is read from standard input, and
/// the reply is written to standard output. Returns once the terminal is closed, or once it has
/// ended and nobody has attached for `LINGER`.
pub fn run_holder(dir: &Path, id: &str) -> crate::Result<()> {
    run_holder_with_linger(dir, id, LINGER)
}

/// Like `run_holder`, but an ended terminal is kept for `linger` instead of the default.
pub fn run_holder_with_linger(dir: &Path, id: &str, linger: Duration) -> crate::Result<()> {
    if !is_id(id) {
        return Err(TerminalError::Invalid("a terminal id is 16 lower-case hex digits".into()));
    }
    ensure_private_dir(dir)?;
    let socket = dir.join(format!("{id}.sock"));
    // Not longer than the socket's own name, which was checked against the limit.
    let staging = dir.join(format!("{id}.new"));
    check_socket_path(&socket)?;
    remove_if_exists(&staging)?;
    // Until publish, clients see no terminal; a failed start removes what was staged.
    let listener = Listener::bind(&staging, &socket)?;

    let spawn: Spawn = match read_frame(&mut io::stdin().lock())? {
        Some(frame) => parse_json(&frame)?,
        None => return Err(TerminalError::Invalid("no spawn request on standard input".into())),
    };
    let (master, process, group) = match platform::pty::start(&spawn) {
        Ok(started) => started,
        Err(error) => {
            report_failure(&format!("cannot start {}: {error}", spawn.program.display()));
            return Err(error.into());
        }
    };
    // From here until the terminal takes the group, a failed step must not leave the program running.
    let mut unclaimed = Unclaimed(Some(group));
    if let Err(error) = listener.publish() {
        report_failure(&format!("cannot publish the terminal socket: {error}"));
        return Err(error.into());
    }
    let shared = Arc::new(Shared::new(
        id,
        &spawn,
        master,
        process.id(),
        unclaimed.claim(),
        socket.clone(),
        Limits { linger, idle: IDLE_LIMIT },
    ));
    let result = begin(&shared, process).and_then(|()| serve_until_done(&listener, &shared));
    // Nothing more is written to the program once the holder ends.
    shared.input.close();
    if result.is_err() {
        // The program is ended with the holder, so that it does not outlive a failed holder.
        let _ = shared.group.kill();
    }
    result?;
    remove_if_exists(&socket)?;
    Ok(())
}

/// Announces the started terminal and starts the threads that serve it.
fn begin(shared: &Arc<Shared>, mut process: platform::pty::Process) -> io::Result<()> {
    write_json(&mut io::stdout().lock(), CONTROL, &Reply::Info { terminal: shared.info() })?;
    platform::pty::detach_stdio()?;
    shared.start_input()?;
    spawn_thread({
        let shared = shared.clone();
        move || pump_output(&shared)
    })?;
    spawn_thread({
        let shared = shared.clone();
        move || wait_for_program(&shared, &mut process)
    })
}

/// Holds a started program's group until the terminal takes it. If it is dropped first, the
/// group is ended, so a failed start cannot leave the program running.
struct Unclaimed(Option<platform::pty::Group>);

impl Unclaimed {
    fn claim(&mut self) -> platform::pty::Group {
        self.0.take().expect("the group is claimed once")
    }
}

impl Drop for Unclaimed {
    fn drop(&mut self) {
        if let Some(group) = self.0.take() {
            let _ = group.kill();
        }
    }
}

/// Tells the client why the holder could not start. If the client has already gone, the client
/// sees its reply pipe close, which is also an error.
fn report_failure(message: &str) {
    let _ = write_json(
        &mut io::stdout().lock(),
        CONTROL,
        &Reply::Failed { message: message.to_string() },
    );
}

fn spawn_thread(work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new().spawn(work).map(drop)
}

/// A place for one open connection. It is held until the connection's thread ends, and it is
/// given back even when the thread never ran.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    /// A place for a new connection, or `None` when all are taken.
    fn take(open: &Arc<AtomicUsize>) -> Option<Slot> {
        if open.fetch_add(1, Ordering::SeqCst) >= MAX_OPEN_CONNECTIONS {
            open.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Slot(open.clone()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn serve_until_done(listener: &Listener, shared: &Arc<Shared>) -> io::Result<()> {
    let open = Arc::new(AtomicUsize::new(0));
    while !shared.should_stop() {
        if shared.folder_gone() || shared.idle_too_long() {
            // Nobody can attach or close it any more, or no backend has come for the idle limit and
            // nothing keeps the program running: the program goes with the holder.
            let _ = shared.group.kill();
            break;
        }
        let Some(stream) = listener.accept(ACCEPT_POLL)? else {
            continue;
        };
        shared.touch();
        // Over the limit the connection is dropped, which closes it for the client.
        let Some(slot) = Slot::take(&open) else {
            continue;
        };
        let shared = shared.clone();
        // A connection that fails only ends that client; the terminal goes on.
        let _ = spawn_thread(move || {
            let _ = serve(&shared, stream, slot);
        });
    }
    // Clients still attached, and connections still inside `serve` (reading their request or
    // answering it), get a moment to finish before the holder ends. The wait is short, so a
    // connection that stalls is cut off by the holder ending.
    let deadline = Instant::now() + DETACH_WAIT;
    while (shared.lock().attached > 0 || open.load(Ordering::SeqCst) > 0)
        && Instant::now() < deadline
    {
        thread::sleep(ACCEPT_POLL);
    }
    Ok(())
}

/// Removes the socket and lets the holder end, but only when the terminal really closed. If the
/// program survived, the terminal stays listed and can still be closed again.
fn end_after_close(shared: &Shared, result: &crate::Result<()>) -> io::Result<()> {
    if result.is_err() {
        return Ok(());
    }
    remove_if_exists(&shared.socket)?;
    shared.finished.store(true, Ordering::SeqCst);
    Ok(())
}

/// Serves one connection. `slot` is held until the request is known: an attached client gives
/// it back, because it can stay for as long as the terminal runs.
fn serve(shared: &Arc<Shared>, mut stream: Stream, slot: Slot) -> io::Result<()> {
    if !peer_is_same_user(&stream)? {
        return Ok(());
    }
    // A client that never sends its request is cut off, so it cannot hold its place for ever.
    stream.set_read_timeout(Some(FIRST_REQUEST_WAIT))?;
    let Some(frame) = read_frame(&mut stream)? else {
        return Ok(());
    };
    // Attached clients wait for output without a time limit, so the limit ends with the request.
    stream.set_read_timeout(None)?;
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
            let ended = end_after_close(shared, &result);
            let written = write_result(&mut stream, result);
            ended.and(written)
        }
        Request::Attach { size, control } => {
            drop(slot);
            if shared.lock().attached >= MAX_ATTACHED {
                return write_json(
                    &mut stream,
                    CONTROL,
                    &Reply::Failed { message: "too many clients are attached".into() },
                );
            }
            shared.attach(stream, size, control)
        }
    }
}

fn write_result(stream: &mut Stream, result: crate::Result<()>) -> io::Result<()> {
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
    fn new(
        id: &str,
        spawn: &Spawn,
        master: Master,
        pid: u32,
        group: Group,
        socket: PathBuf,
        limits: Limits,
    ) -> Self {
        Self {
            id: id.to_string(),
            pid,
            program: spawn.program.clone(),
            cwd: spawn.cwd.clone(),
            socket,
            linger: limits.linger,
            idle_limit: limits.idle,
            keep_running: spawn.keep_running,
            master,
            group,
            input: Input::new(),
            state: Mutex::new(State {
                ring: Ring::new(TAIL_BYTES),
                size: spawn.size,
                exit: None,
                exited_at: None,
                output_done: false,
                controller: None,
                next_connection: 0,
                attached: 0,
                last_seen: Instant::now(),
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
            outdated: None,
        }
    }

    fn should_stop(&self) -> bool {
        if self.finished.load(Ordering::SeqCst) {
            return true;
        }
        let state = self.lock();
        state.attached == 0 && state.exited_at.is_some_and(|at| at.elapsed() >= self.linger)
    }

    /// Records that a backend connected or left, which restarts the idle limit.
    fn touch(&self) {
        self.lock().last_seen = Instant::now();
    }

    /// No backend has been connected for the idle limit, and the program still runs without
    /// `keep_running`. A program that works while `keep_running` is set is never ended for this.
    fn idle_too_long(&self) -> bool {
        if self.keep_running {
            return false;
        }
        let state = self.lock();
        state.attached == 0
            && state.exited_at.is_none()
            && state.last_seen.elapsed() >= self.idle_limit
    }

    /// The folder that holds the socket is gone, so no client can reach this terminal any more.
    fn folder_gone(&self) -> bool {
        self.socket.parent().is_some_and(|dir| !dir.exists())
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
        // The pty size and the recorded size change under one lock, so two calls cannot leave them apart.
        let mut state = self.lock();
        platform::pty::set_size(&self.master, size)?;
        state.size = size;
        Ok(())
    }

    /// Ends the program and everything it started: hang-up first, then a kill. Returns once the
    /// program has ended.
    fn close(&self) -> crate::Result<()> {
        if self.lock().exit.is_some() {
            // The shell or program may have left jobs behind, which outlive it.
            self.group.kill()?;
            return Ok(());
        }
        self.group.hang_up()?;
        if self.wait_until(HANGUP_WAIT, |state| state.exit.is_some()) {
            return Ok(());
        }
        self.group.kill()?;
        if self.wait_until(KILL_WAIT, |state| state.exit.is_some()) {
            return Ok(());
        }
        Err(TerminalError::Holder("the program did not end, even after SIGKILL".into()))
    }

    fn attach(self: &Arc<Self>, mut stream: Stream, size: Size, control: bool) -> io::Result<()> {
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
        stream: &mut Stream,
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
        let _ = stream.shutdown(Shutdown::Both);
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
        state.last_seen = Instant::now();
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
        state.last_seen = Instant::now();
        drop(state);
        self.changed.notify_all();
    }

    /// Sets the size the program sees. A program redraws on a change, so a same size gets the
    /// platform's redraw instead (see `platform::pty::redraw`).
    fn fit(&self, size: Size) -> io::Result<()> {
        let state = self.lock();
        if state.exit.is_some() {
            // Nothing is left to redraw once the program has ended.
            return Ok(());
        }
        drop(state);
        if self.lock().size == size {
            platform::pty::redraw(&self.master, &self.group, size)?;
        }
        // The final size is set and recorded under one lock, as in `resize`.
        let mut state = self.lock();
        platform::pty::set_size(&self.master, size)?;
        state.size = size;
        Ok(())
    }

    /// Starts the thread that writes the input of attached clients to the program.
    fn start_input(self: &Arc<Self>) -> io::Result<()> {
        let shared = self.clone();
        input::spawn_writer(self.input.clone(), move |bytes| {
            platform::pty::write_input(&shared.master, bytes, &|| shared.should_stop())
        })
    }

    /// Queues one client's input for the program. The client's thread does not write itself: a
    /// program that never reads would hold it for ever. It stops once the client is no longer the
    /// controller, or the holder is stopping, and then the connection's input ends.
    fn read_input(&self, connection: u64, mut stream: Stream) {
        while let Ok(Some(frame)) = read_frame(&mut stream) {
            if frame.kind != INPUT || !self.is_controller(connection) {
                continue;
            }
            let wanted = || self.is_controller(connection) && !self.should_stop();
            if !self.input.push(&frame.payload, wanted) {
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
        stream: &mut Stream,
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
        match platform::pty::poll_readable(&shared.master, POLL_MS) {
            Ok(false) => continue,
            Ok(true) => {}
            Err(_) => break,
        }
        match (&shared.master).read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => shared.push_output(&buffer[..read]),
            // The master is non-blocking: a read can find nothing after a wake-up, so wait again.
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                ) => {}
            // EIO is how Linux reports that the program's side has closed the terminal.
            Err(_) => break,
        }
    }
    shared.finish_output();
}

fn wait_for_program(shared: &Shared, process: &mut platform::pty::Process) {
    // If the status cannot be read, the program has ended all the same; the exit stays unknown.
    let exit = platform::pty::wait(process).unwrap_or(Exit { code: None, signal: None });
    shared.record_exit(exit);
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    /// A socket name that no other test of this process uses. On Windows the pipe name is the file
    /// name, and every test of the process shares the pipe namespace.
    fn unique_socket(folder: &Path) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        folder.join(format!("test-{}-{n}.sock", std::process::id()))
    }

    /// A terminal that runs `sleep` for a minute, with its socket at `socket`.
    fn test_terminal(size: Size, socket: PathBuf) -> (Arc<Shared>, platform::pty::Process) {
        test_terminal_lingering(size, socket, LINGER)
    }

    fn test_terminal_lingering(
        size: Size,
        socket: PathBuf,
        linger: Duration,
    ) -> (Arc<Shared>, platform::pty::Process) {
        test_terminal_timed(size, socket, linger, IDLE_LIMIT, false)
    }

    /// A terminal with its idle limit and its `keep_running` setting given.
    fn test_terminal_timed(
        size: Size,
        socket: PathBuf,
        linger: Duration,
        idle_limit: Duration,
        keep_running: bool,
    ) -> (Arc<Shared>, platform::pty::Process) {
        let spawn = Spawn {
            id: "0".repeat(16),
            program: test_program(),
            args: test_args(),
            cwd: std::env::temp_dir(),
            // The program is looked up on PATH, so the test passes the caller's environment.
            env: std::env::vars().collect(),
            size,
            keep_running,
        };
        let (master, process, group) = platform::pty::start(&spawn).expect("a terminal");
        let shared = Arc::new(Shared::new(
            &spawn.id,
            &spawn,
            master,
            process.id(),
            group,
            socket,
            Limits { linger, idle: idle_limit },
        ));
        (shared, process)
    }

    #[test]
    fn a_program_whose_group_is_not_claimed_is_ended() {
        let spawn = Spawn {
            id: "0".repeat(16),
            program: test_program(),
            args: test_args(),
            cwd: std::env::temp_dir(),
            env: std::env::vars().collect(),
            size: Size { cols: 80, rows: 24 },
            keep_running: false,
        };
        let (_master, mut process, group) = platform::pty::start(&spawn).expect("a terminal");
        drop(Unclaimed(Some(group)));

        let (sender, receiver) = mpsc::channel();
        spawn_thread(move || {
            let _ = sender.send(platform::pty::wait(&mut process).is_ok());
        })
        .expect("a thread");
        assert!(receiver.recv_timeout(Duration::from_secs(10)).is_ok(), "the program is ended");
    }

    #[test]
    fn a_terminal_whose_program_survives_close_stays_listed() {
        let socket =
            std::env::temp_dir().join(format!("yukioshi-close-{}.sock", std::process::id()));
        std::fs::write(&socket, b"").expect("a socket file");
        let (shared, mut process) = test_terminal(Size { cols: 80, rows: 24 }, socket.clone());

        let failed: crate::Result<()> = Err(TerminalError::Holder("still running".into()));
        end_after_close(&shared, &failed).expect("no file error");
        assert!(socket.exists(), "the socket stays while the program runs");
        assert!(!shared.finished.load(Ordering::SeqCst), "the holder goes on");

        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
        end_after_close(&shared, &Ok(())).expect("no file error");
        assert!(!socket.exists(), "a closed terminal loses its socket");
        assert!(shared.finished.load(Ordering::SeqCst), "the holder may end");
    }

    #[test]
    fn a_holder_ends_when_its_folder_is_gone() {
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("terminals");
        std::fs::create_dir(&folder).expect("a folder");
        let socket = unique_socket(&folder);
        let (shared, mut process) = test_terminal(Size { cols: 80, rows: 24 }, socket.clone());
        let listener = Listener::bind(&folder.join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let (sender, receiver) = mpsc::channel();
        let serving = shared.clone();
        spawn_thread(move || {
            let _ = sender.send(serve_until_done(&listener, &serving));
        })
        .expect("a thread");
        std::fs::remove_dir_all(&folder).expect("the folder is removed");

        // Without the folder check the holder keeps serving a folder that no one can reach.
        let ended = receiver.recv_timeout(Duration::from_secs(10));
        // The test program is ended here too, so that a failing run leaves nothing behind.
        let _ = shared.group.kill();
        let _ = platform::pty::wait(&mut process);
        assert!(ended.is_ok(), "the holder ends once its folder is gone");
    }

    #[test]
    fn a_holder_ends_when_its_program_ended_and_nobody_fetched_the_end() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = unique_socket(dir.path());
        let linger = Duration::from_millis(500);
        let (shared, process) =
            test_terminal_lingering(Size { cols: 80, rows: 24 }, socket.clone(), linger);
        let listener =
            Listener::bind(&dir.path().join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let mut process = process;
        let exiting = shared.clone();
        spawn_thread(move || wait_for_program(&exiting, &mut process)).expect("a thread");
        shared.group.kill().expect("the test program is ended");

        // Nobody attaches to fetch the exit. Without the linger limit the holder waits for ever.
        let (sender, receiver) = mpsc::channel();
        let serving = shared.clone();
        spawn_thread(move || {
            let _ = sender.send(serve_until_done(&listener, &serving));
        })
        .expect("a thread");
        let ended = receiver.recv_timeout(Duration::from_secs(10));
        shared.finished.store(true, Ordering::SeqCst);
        assert!(ended.is_ok(), "the holder ends after the linger time");
    }

    /// Serves a terminal in a thread: the result arrives on the receiver once the holder ends.
    fn serve_in_thread(listener: Listener, shared: Arc<Shared>) -> mpsc::Receiver<io::Result<()>> {
        let (sender, receiver) = mpsc::channel();
        spawn_thread(move || {
            let _ = sender.send(serve_until_done(&listener, &shared));
        })
        .expect("a thread");
        receiver
    }

    /// A connection that is still inside `serve` when the holder is asked to end holds the holder
    /// for a moment, as an attached client does. Before, the holder ended at once.
    #[test]
    fn a_holder_waits_a_moment_for_a_connection_still_being_served() {
        let dir = tempfile::tempdir().expect("a folder");
        let folder = dir.path().join("terminals");
        std::fs::create_dir(&folder).expect("a folder");
        let socket = unique_socket(&folder);
        let (shared, mut process) = test_terminal(Size { cols: 80, rows: 24 }, socket.clone());
        let listener = Listener::bind(&folder.join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        // The client connects and stays silent, so its connection is inside `serve`, not attached.
        let _client =
            platform::ipc::connect(&socket, Duration::from_secs(2)).expect("a connection");
        let (sender, receiver) = mpsc::channel();
        let serving = shared.clone();
        spawn_thread(move || {
            let started = Instant::now();
            let _ = serve_until_done(&listener, &serving);
            let _ = sender.send(started.elapsed());
        })
        .expect("a thread");
        thread::sleep(Duration::from_millis(200));
        shared.finished.store(true, Ordering::SeqCst);

        let elapsed = receiver.recv_timeout(Duration::from_secs(10)).expect("the holder ends");
        let _ = shared.group.kill();
        let _ = platform::pty::wait(&mut process);
        assert!(elapsed >= DETACH_WAIT * 3 / 4, "the holder ended after {elapsed:?}");
    }

    #[test]
    fn a_holder_without_a_backend_for_too_long_ends_its_running_program() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = unique_socket(dir.path());
        let idle = Duration::from_millis(500);
        let (shared, mut process) =
            test_terminal_timed(Size { cols: 80, rows: 24 }, socket.clone(), LINGER, idle, false);
        let listener =
            Listener::bind(&dir.path().join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let receiver = serve_in_thread(listener, shared.clone());

        // Without the idle rule nothing ends a running program that nobody connects to.
        let ended = receiver.recv_timeout(Duration::from_secs(10));
        // The test program is ended here too, so that a failing run leaves nothing behind.
        let _ = shared.group.kill();
        let _ = platform::pty::wait(&mut process);
        assert!(ended.is_ok(), "the holder ends after the idle limit");
    }

    #[test]
    fn a_running_program_that_keeps_running_is_not_ended_for_being_idle() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = unique_socket(dir.path());
        let idle = Duration::from_millis(300);
        let (shared, mut process) =
            test_terminal_timed(Size { cols: 80, rows: 24 }, socket.clone(), LINGER, idle, true);
        let listener =
            Listener::bind(&dir.path().join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let receiver = serve_in_thread(listener, shared.clone());

        std::thread::sleep(Duration::from_millis(1500));
        let still_serving = receiver.try_recv().is_err();
        // Ends the test: the flag stops the loop, and the program is ended.
        shared.finished.store(true, Ordering::SeqCst);
        let _ = shared.group.kill();
        let _ = platform::pty::wait(&mut process);
        assert!(still_serving, "a kept program's holder goes on past the idle limit");
    }

    /// Two threads resize the terminal at once. The size the program sees and the recorded size
    /// must end up the same, which only holds when each pair is changed under one lock.
    #[cfg(unix)]
    #[test]
    fn concurrent_resizes_leave_the_pty_and_the_record_at_the_same_size() {
        use std::os::unix::io::AsRawFd;
        let size = Size { cols: 80, rows: 24 };
        let (shared, mut process) = test_terminal(size, PathBuf::from("/unused"));
        let wanted = [Size { cols: 100, rows: 30 }, Size { cols: 120, rows: 40 }];
        let workers: Vec<_> = wanted
            .into_iter()
            .map(|size| {
                let shared = shared.clone();
                thread::spawn(move || {
                    for _ in 0..2000 {
                        shared.resize(size).expect("a resize");
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().expect("a resizing thread");
        }
        let mut window: libc::winsize = unsafe { std::mem::zeroed() };
        // SAFETY: the master descriptor is open while `shared` lives, and `window` is valid.
        let read =
            unsafe { libc::ioctl(shared.master.as_raw_fd(), libc::TIOCGWINSZ as _, &mut window) };
        assert_eq!(read, 0, "the pty size can be read");
        let recorded = shared.lock().size;
        assert_eq!((window.ws_col, window.ws_row), (recorded.cols, recorded.rows));
        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
    }

    #[test]
    fn a_client_that_stops_reading_is_dropped_instead_of_holding_the_terminal() {
        let size = Size { cols: 80, rows: 24 };
        let (shared, mut process) = test_terminal(size, PathBuf::from("/unused"));
        shared.push_output(&vec![b'x'; TAIL_BYTES]);
        // The client end is kept open and never read, like a viewer that is suspended.
        let (server, _client) = platform::ipc::pair().expect("a connected pair");
        let (sender, receiver) = mpsc::channel();
        let attaching = shared.clone();
        spawn_thread(move || {
            let _ = sender.send(attaching.attach(server, size, false));
        })
        .expect("a thread");

        let outcome = receiver.recv_timeout(Duration::from_secs(30));
        assert!(outcome.expect("the attachment ends").is_err(), "a stuck client is an error");
        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
    }

    #[test]
    fn input_to_a_program_that_never_reads_ends_when_the_client_leaves() {
        let size = Size { cols: 80, rows: 24 };
        let spawn = Spawn {
            id: "0".repeat(16),
            // Raw mode, as full-screen programs set it: a canonical terminal drops input instead of
            // holding it, so a write would never wait. The shell is found on PATH.
            program: PathBuf::from("sh"),
            args: vec!["-c".into(), "stty raw -echo; exec sleep 30".into()],
            cwd: std::env::temp_dir(),
            env: std::env::vars().collect(),
            size,
            keep_running: false,
        };
        let (master, mut process, group) = platform::pty::start(&spawn).expect("a terminal");
        let limits = Limits { linger: LINGER, idle: IDLE_LIMIT };
        let shared = Arc::new(Shared::new(
            &spawn.id,
            &spawn,
            master,
            process.id(),
            group,
            PathBuf::from("/unused"),
            limits,
        ));
        // The program sleeps and never reads, so a paste larger than the terminal's input buffer
        // blocks the input thread in its write.
        let (server, mut client) = platform::ipc::pair().expect("a connected pair");
        let (connection, _, _) = shared.register(true);
        shared.start_input().expect("a writer");
        // On macOS a program ends only after its output was read, as the holder always does.
        let output = shared.clone();
        spawn_thread(move || pump_output(&output)).expect("a thread");
        let (sender, receiver) = mpsc::channel();
        let reading = shared.clone();
        spawn_thread(move || {
            reading.read_input(connection, server);
            let _ = sender.send(());
        })
        .expect("a thread");
        // Several large frames: the program's input buffer fills, and a write stays in progress.
        // The client writes from its own thread, so that this thread can end the client.
        spawn_thread(move || {
            for _ in 0..4 {
                if write_frame(&mut client, INPUT, &vec![b'a'; 1 << 20]).is_err() {
                    return;
                }
            }
        })
        .expect("a thread");
        thread::sleep(Duration::from_millis(500));
        // The client leaves: its attachment ends, and so its control.
        shared.unregister(connection);

        let ended = receiver.recv_timeout(Duration::from_secs(10));
        assert!(ended.is_ok(), "the input thread ends once the client has left");
        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
    }

    #[test]
    fn connections_over_the_limit_are_closed_and_silent_ones_are_cut_off() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = unique_socket(dir.path());
        let (shared, mut process) = test_terminal(Size { cols: 80, rows: 24 }, socket.clone());
        let listener =
            Listener::bind(&dir.path().join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let serving = {
            let shared = shared.clone();
            thread::spawn(move || serve_until_done(&listener, &shared))
        };
        // Clients that send nothing keep their places; the next one is over the limit.
        let mut idle: Vec<Stream> = (0..MAX_OPEN_CONNECTIONS)
            .map(|_| {
                platform::ipc::connect(&socket, Duration::from_secs(10)).expect("a connection")
            })
            .collect();
        let mut over =
            platform::ipc::connect(&socket, Duration::from_secs(2)).expect("a connection");
        let mut byte = [0u8; 1];
        let read = over.read(&mut byte);
        assert!(matches!(read, Ok(0)), "the connection over the limit is closed, got {read:?}");
        // The silent clients are cut off after the first-request wait, well inside the 10 seconds.
        let silent = idle[0].read(&mut byte);
        assert!(matches!(silent, Ok(0)), "a silent connection is cut off, got {silent:?}");

        drop(idle);
        drop(over);
        shared.finished.store(true, Ordering::SeqCst);
        serving.join().expect("the holder's loop ends").expect("no error");
        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
    }

    #[test]
    fn attached_clients_do_not_shut_out_the_quick_calls() {
        let dir = tempfile::tempdir().expect("a folder");
        let socket = unique_socket(dir.path());
        let (shared, mut process) = test_terminal(Size { cols: 80, rows: 24 }, socket.clone());
        let listener =
            Listener::bind(&dir.path().join("test.sock.new"), &socket).expect("a listener");
        listener.publish().expect("the socket is published");
        let serving = {
            let shared = shared.clone();
            thread::spawn(move || serve_until_done(&listener, &shared))
        };
        let size = Size { cols: 80, rows: 24 };
        let attach =
            Call { version: PROTOCOL_VERSION, request: Request::Attach { size, control: false } };
        let attached: Vec<Stream> = (0..MAX_OPEN_CONNECTIONS)
            .map(|_| {
                let mut stream =
                    platform::ipc::connect(&socket, Duration::from_secs(10)).expect("a connection");
                write_json(&mut stream, CONTROL, &attach).expect("the attach request");
                stream
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(10);
        while shared.lock().attached < MAX_OPEN_CONNECTIONS && Instant::now() < deadline {
            thread::sleep(ACCEPT_POLL);
        }
        assert_eq!(shared.lock().attached, MAX_OPEN_CONNECTIONS, "all clients attached");

        let mut info =
            platform::ipc::connect(&socket, Duration::from_secs(10)).expect("a connection");
        write_json(&mut info, CONTROL, &Call { version: PROTOCOL_VERSION, request: Request::Info })
            .expect("the info request");
        let frame = read_frame(&mut info).ok().flatten();
        assert!(frame.is_some(), "a quick call gets its place while the clients are attached");
        let reply: Reply = parse_json(&frame.expect("a frame")).expect("a reply");
        assert!(matches!(reply, Reply::Info { .. }), "the terminal's info is answered");

        drop(attached);
        drop(info);
        shared.finished.store(true, Ordering::SeqCst);
        serving.join().expect("the holder's loop ends").expect("no error");
        shared.group.kill().expect("the test program is ended");
        let _ = platform::pty::wait(&mut process);
    }

    #[cfg(unix)]
    fn test_program() -> PathBuf {
        PathBuf::from("/bin/sleep")
    }

    #[cfg(unix)]
    fn test_args() -> Vec<String> {
        vec!["60".into()]
    }

    #[cfg(windows)]
    fn test_program() -> PathBuf {
        PathBuf::from("ping.exe")
    }

    #[cfg(windows)]
    fn test_args() -> Vec<String> {
        vec!["-n".into(), "60".into(), "127.0.0.1".into()]
    }
}
