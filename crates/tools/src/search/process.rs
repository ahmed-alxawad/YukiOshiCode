//! Runs ripgrep as a child program and reads its rows as they arrive. Reading stops as soon as enough rows came,
//! and a run that takes too long is stopped too. The child is killed and reaped on every path out.

use super::{Failure, TIMEOUT};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind, Read};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Instant;

/// The most error text kept from ripgrep. Its messages are short; the rest is drained and dropped.
const ERROR_BYTES: usize = 8 * 1024;
/// Batches of lines waiting between the reader thread and the parser. Small, so a fast ripgrep waits for the parser.
const QUEUED_BATCHES: usize = 16;
/// The most bytes read from ripgrep at once.
const READ_BYTES: usize = 64 * 1024;
/// Variables of this program that carry a password or a sign-in. No search needs them.
const SECRET_VARIABLES: [&str; 5] = [
    "YUKIOSHI_PASSWORD",
    "YUKIOSHI_SERVER_PASSWORD",
    "YUKIOSHI_AUTH_CONTENT",
    "YUKIOSHI_API_KEY",
    "YUKIOSHI_SSH_ASKPASS_TOKEN",
];
const HIDE_LIST_VARIABLE: &str = "YUKIOSHI_SHELL_HIDE_ENV";
/// Ripgrep reads this file unless told not to; the search gives it no way in.
const RIPGREP_CONFIG_VARIABLE: &str = "RIPGREP_CONFIG_PATH";

/// One ripgrep run: the program, the folder it starts in, its arguments, and the regular expression when it has one.
pub(crate) struct Spec<'a> {
    pub ripgrep: &'a Path,
    pub cwd: &'a Path,
    pub args: Vec<String>,
    pub pattern: Option<&'a str>,
}

/// Runs ripgrep and returns its rows. Once more than `limit` rows are read, the first `limit` are returned and
/// ripgrep is stopped. Otherwise the exit code and the error text decide what the run was.
pub(crate) fn run<T>(
    spec: &Spec<'_>,
    limit: usize,
    mut parse: impl FnMut(&str) -> Result<Option<T>, Failure>,
) -> Result<Vec<T>, Failure> {
    let deadline = Instant::now() + TIMEOUT;
    let mut process = Process::start(spec)?;
    let mut rows = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match process.lines.recv_timeout(remaining) {
            Ok(Ok(batch)) => {
                for line in &batch {
                    if let Some(row) = parse(line)? {
                        rows.push(row);
                    }
                    if rows.len() > limit {
                        rows.truncate(limit);
                        return Ok(rows);
                    }
                }
            }
            Ok(Err(_)) => return Err(Failure::Other),
            Err(RecvTimeoutError::Timeout) => return Err(Failure::TimedOut),
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    let (code, stderr) = process.finish();
    judge(spec, code, &stderr, rows)
}

/// Decides the outcome from the exit code and the error text, as the TypeScript search does.
fn judge<T>(
    spec: &Spec<'_>,
    code: Option<i32>,
    stderr: &str,
    rows: Vec<T>,
) -> Result<Vec<T>, Failure> {
    if code == Some(2)
        && let Some(message) = glob_error(stderr)
    {
        return Err(Failure::InvalidGlob(message));
    }
    let searched_by_pattern = spec.pattern.is_some_and(|pattern| !pattern.is_empty());
    if searched_by_pattern && code == Some(2) && is_invalid_pattern(stderr) {
        return Err(Failure::InvalidPattern(stderr.trim().to_owned()));
    }
    match code {
        Some(0) | Some(2) => Ok(rows),
        Some(1) => Ok(Vec::new()),
        _ => Err(Failure::Other),
    }
}

/// The message of an ignore or glob error. Ripgrep 13 leaves the program name off, so both spellings count.
fn glob_error(stderr: &str) -> Option<String> {
    let rest = stderr
        .strip_prefix("rg: error parsing glob ")
        .or_else(|| stderr.strip_prefix("error parsing glob "))?;
    Some(rest.trim_end().to_owned())
}

fn is_invalid_pattern(stderr: &str) -> bool {
    stderr.contains("regex parse error") || stderr.contains("error parsing regex")
}

/// A running ripgrep with its reader threads. Dropping it kills and reaps the child.
struct Process {
    child: Child,
    lines: Receiver<io::Result<Vec<String>>>,
    reader: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<String>>,
}

impl Process {
    fn start(spec: &Spec<'_>) -> Result<Self, Failure> {
        let mut command = Command::new(spec.ripgrep);
        command
            .args(&spec.args)
            .current_dir(spec.cwd)
            .env_clear()
            .envs(child_environment())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let child = command.spawn().map_err(|_| Failure::Other)?;
        let (sender, lines) = mpsc::sync_channel(QUEUED_BATCHES);
        // From here on the struct owns the child, so an error below kills and reaps it.
        let mut process = Self { child, lines, reader: None, stderr: None };
        let stdout = process.child.stdout.take().ok_or(Failure::Other)?;
        let stderr = process.child.stderr.take().ok_or(Failure::Other)?;
        process.reader =
            Some(spawn_named("ripgrep-stdout", move || forward_lines(stdout, sender))?);
        process.stderr = Some(spawn_named("ripgrep-stderr", move || keep_head(stderr))?);
        Ok(process)
    }

    /// Waits for the child to end and returns its exit code and its error text.
    fn finish(&mut self) -> (Option<i32>, String) {
        let code = self.child.wait().ok().and_then(|status| status.code());
        let stderr = self.stderr.take().and_then(|handle| handle.join().ok()).unwrap_or_default();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        (code, stderr)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn spawn_named<T: Send + 'static>(
    name: &str,
    body: impl FnOnce() -> T + Send + 'static,
) -> Result<JoinHandle<T>, Failure> {
    thread::Builder::new().name(name.to_owned()).spawn(body).map_err(|_| Failure::Other)
}

/// Reads ripgrep's output in blocks and sends the complete lines of each block to the parser together. A partial
/// line waits for the rest of it; a read error is sent once, then the thread ends.
fn forward_lines(mut stdout: ChildStdout, sender: SyncSender<io::Result<Vec<String>>>) {
    let mut carry: Vec<u8> = Vec::new();
    let mut block = vec![0u8; READ_BYTES];
    loop {
        let count = match stdout.read(&mut block) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = sender.send(Err(error));
                return;
            }
        };
        carry.extend_from_slice(&block[..count]);
        let Some(last_break) = carry.iter().rposition(|byte| *byte == b'\n') else {
            continue;
        };
        let complete: Vec<u8> = carry.drain(..=last_break).collect();
        let lines = split_lines(&complete);
        if !lines.is_empty() && sender.send(Ok(lines)).is_err() {
            return;
        }
    }
    let lines = split_lines(&carry);
    if !lines.is_empty() {
        let _ = sender.send(Ok(lines));
    }
}

/// The non-empty lines of a block of complete lines, each without its line break.
fn split_lines(block: &[u8]) -> Vec<String> {
    block
        .split(|byte| *byte == b'\n')
        .map(trim_carriage_return)
        .filter(|line| !line.is_empty())
        .map(|line| String::from_utf8_lossy(line).into_owned())
        .collect()
}

/// The line without a carriage return at its end, which Windows adds to each line break.
fn trim_carriage_return(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// Keeps the first bytes of the error output and reads the rest to the end, so ripgrep never waits on a full pipe.
fn keep_head(mut stderr: ChildStderr) -> String {
    let mut kept = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => {
                let room = ERROR_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&chunk[..count.min(room)]);
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// The environment ripgrep starts with: the user's own variables, minus this program's secrets, the variables
/// the user hid from child programs, and the ripgrep config path.
fn child_environment() -> Vec<(OsString, OsString)> {
    let hidden = hidden_names();
    std::env::vars_os().filter(|(name, _)| keeps(name, &hidden)).collect()
}

fn keeps(name: &OsStr, hidden: &[String]) -> bool {
    let text = name.to_string_lossy();
    let listed = |list: &[&str]| list.iter().any(|item| same_name(&text, item));
    let hidden_too = hidden.iter().any(|item| same_name(&text, item));
    !(listed(&SECRET_VARIABLES) || listed(&[RIPGREP_CONFIG_VARIABLE]) || hidden_too)
}

/// Windows names are case-insensitive; the other systems compare them exactly.
fn same_name(left: &str, right: &str) -> bool {
    if cfg!(windows) { left.eq_ignore_ascii_case(right) } else { left == right }
}

/// Names listed, comma separated, in the variable that hides variables from child programs.
fn hidden_names() -> Vec<String> {
    std::env::var(HIDE_LIST_VARIABLE)
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}
