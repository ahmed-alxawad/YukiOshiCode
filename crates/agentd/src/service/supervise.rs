//! Limits the restarts of a service that launchd runs. launchd restarts a failed program after a
//! fixed pause and never gives up, so the program counts its own failed starts. After five in ten
//! minutes it records why, ends with success, and launchd leaves it stopped until the next login.

use std::{
    fs::{self, OpenOptions},
    io,
    path::Path,
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::write_file;

const WINDOW_MS: u64 = 10 * 60 * 1000;
const MAX_FAILURES: usize = 5;
/// The start log is cut back to nothing once it is larger than this at a start.
pub const START_LOG_LIMIT: u64 = 64 * 1024;
pub const START_LOG: &str = "service-start.log";
const STATE: &str = "service-state.json";

#[derive(Serialize, Deserialize, Default)]
struct State {
    /// Times in milliseconds of the failed starts within the window.
    failures: Vec<u64>,
    /// Why the program ended on its own, until the next start.
    stopped: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Retry,
    Stop,
}

/// Counts a failed start at `now` and tells whether launchd should try again.
pub fn count_failure(failures: &mut Vec<u64>, now: u64) -> Next {
    failures.retain(|&at| now.saturating_sub(at) < WINDOW_MS);
    failures.push(now);
    if failures.len() >= MAX_FAILURES { Next::Stop } else { Next::Retry }
}

/// Called when a service start failed. Records it and tells launchd what to do.
pub fn after_failure(data_dir: &Path, message: &str) -> ExitCode {
    match record_failure(&agents_dir(data_dir), message, now_ms()) {
        Ok(Next::Retry) => {
            eprintln!("yukioshi-agentd: {message}");
            ExitCode::FAILURE
        }
        Ok(Next::Stop) => {
            eprintln!(
                "yukioshi-agentd: stopping the service after {MAX_FAILURES} failed starts in ten minutes: {message}"
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("yukioshi-agentd: {message}\n{error}");
            ExitCode::FAILURE
        }
    }
}

/// Called at the start of a service run: clears the stop reason and cuts back a long start log.
pub fn started(data_dir: &Path) {
    let dir = agents_dir(data_dir);
    if let Err(error) = clear_stop(&dir) {
        eprintln!("yukioshi-agentd: {error}");
    }
    if let Err(error) = trim_start_log(&dir) {
        eprintln!("yukioshi-agentd: {error}");
    }
}

/// Why the service stopped on its own, if it did and has not started since.
#[cfg(any(target_os = "macos", test))]
pub fn stop_reason(data_dir: &Path) -> Result<Option<String>, String> {
    Ok(load(&agents_dir(data_dir))?.stopped)
}

/// Forgets the failed starts. Used when the service is installed again.
#[cfg(any(target_os = "macos", test))]
pub fn reset(data_dir: &Path) -> Result<(), String> {
    save(&agents_dir(data_dir), &State::default())
}

fn agents_dir(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("agents")
}

fn record_failure(dir: &Path, message: &str, now: u64) -> Result<Next, String> {
    let mut state = load(dir)?;
    let next = count_failure(&mut state.failures, now);
    if next == Next::Stop {
        state.stopped =
            Some(format!("after {MAX_FAILURES} failed starts in ten minutes: {message}"));
    }
    save(dir, &state)?;
    Ok(next)
}

fn clear_stop(dir: &Path) -> Result<(), String> {
    let mut state = load(dir)?;
    if state.stopped.take().is_some() {
        save(dir, &state)?;
    }
    Ok(())
}

/// A state file that cannot be read is reported and then counted from zero, so that the limit
/// still works next time the file is valid.
fn load(dir: &Path) -> Result<State, String> {
    let path = dir.join(STATE);
    match fs::read(&path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            eprintln!(
                "yukioshi-agentd: {} is damaged, counting from zero: {error}",
                path.display()
            );
            State::default()
        })),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(State::default()),
        Err(err) => Err(format!("cannot read {}: {err}", path.display())),
    }
}

fn save(dir: &Path, state: &State) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let text = serde_json::to_string(state).map_err(|err| err.to_string())?;
    write_file(&dir.join(STATE), &text)
}

fn trim_start_log(dir: &Path) -> Result<(), String> {
    let path = dir.join(START_LOG);
    let Ok(meta) = fs::metadata(&path) else { return Ok(()) };
    if meta.len() <= START_LOG_LIMIT {
        return Ok(());
    }
    OpenOptions::new()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_len(0))
        .map_err(|err| format!("cannot cut back {}: {err}", path.display()))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_failures_in_ten_minutes_stop_the_restarts() {
        let mut failures = Vec::new();
        for at in [0, 60_000, 120_000, 180_000] {
            assert_eq!(count_failure(&mut failures, at), Next::Retry);
        }
        assert_eq!(count_failure(&mut failures, 240_000), Next::Stop);
    }

    #[test]
    fn failures_spread_over_more_than_the_window_do_not_stop_the_restarts() {
        let mut failures = Vec::new();
        for at in [0, 200_000, 400_000, 600_001, 800_000] {
            assert_eq!(count_failure(&mut failures, at), Next::Retry, "at {at}");
        }
    }

    #[test]
    fn the_reason_is_recorded_and_cleared_by_a_start() {
        let dir = tempfile::tempdir().unwrap();
        for at in [1, 2, 3, 4] {
            assert_eq!(record_failure(dir.path(), "no store", at), Ok(Next::Retry));
        }
        assert_eq!(record_failure(dir.path(), "no store", 5), Ok(Next::Stop));
        let reason = load(dir.path()).unwrap().stopped.unwrap();
        assert!(reason.contains("5 failed starts") && reason.contains("no store"), "{reason}");

        clear_stop(dir.path()).unwrap();
        assert!(load(dir.path()).unwrap().stopped.is_none());
    }

    #[test]
    fn a_long_start_log_is_cut_back_at_a_start() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(START_LOG), vec![b'x'; START_LOG_LIMIT as usize + 1]).unwrap();

        trim_start_log(dir.path()).unwrap();

        assert_eq!(fs::metadata(dir.path().join(START_LOG)).unwrap().len(), 0);
    }

    #[test]
    fn a_short_start_log_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(START_LOG), b"one line\n").unwrap();

        trim_start_log(dir.path()).unwrap();

        assert_eq!(fs::read(dir.path().join(START_LOG)).unwrap(), b"one line\n");
    }
}
