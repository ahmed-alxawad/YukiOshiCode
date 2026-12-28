//! A cross-process lock that writes the same files as the TypeScript `Flock` in `packages/util/src/flock.ts`.
//!
//! The lock is a directory `<dir>/<sha1(key)>.lock` holding `meta.json` (token, pid, hostname, createdAt) and a
//! `heartbeat` file whose modification time is refreshed while the lock is held. Both programs use the same
//! names and the same stale rules, so a TypeScript process and a Rust process exclude each other.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sha1::{Digest, Sha1};

use crate::error::DatabaseError;

const STALE: Duration = Duration::from_millis(60_000);
const BASE_DELAY: Duration = Duration::from_millis(100);
const MAX_DELAY: Duration = Duration::from_millis(2_000);

/// A held lock. Dropping it releases the lock; `release` reports a failure instead.
pub struct Lock {
    dir: PathBuf,
    token: String,
    stop: Option<Sender<()>>,
    heartbeat: Option<JoinHandle<()>>,
    released: bool,
}

/// The lock directory name the TypeScript `Hash.fast(key)` gives a key: the SHA-1 of its UTF-8 bytes, in hex.
pub fn lock_file_name(key: &str) -> String {
    let digest = Sha1::digest(key.as_bytes());
    format!("{}.lock", hex(&digest))
}

/// Waits until the lock for `key` in `dir` is ours, or fails after `timeout`.
pub fn acquire(key: &str, dir: &Path, timeout: Duration) -> Result<Lock, DatabaseError> {
    fs::create_dir_all(dir)?;
    let lock_dir = dir.join(lock_file_name(key));
    let stop_at = Instant::now() + timeout;
    let mut delay = BASE_DELAY;
    loop {
        if let Some(lock) = try_acquire(&lock_dir)? {
            return Ok(lock);
        }
        if Instant::now() > stop_at {
            return Err(DatabaseError::LockTimeout(key.to_owned()));
        }
        std::thread::sleep(jitter(delay));
        delay = (delay * 17 / 10).min(MAX_DELAY);
    }
}

impl Lock {
    /// Releases the lock, failing if the metadata shows another owner now holds it.
    pub fn release(mut self) -> Result<(), DatabaseError> {
        self.released = true;
        self.finish()
    }

    fn finish(&mut self) -> Result<(), DatabaseError> {
        self.stop_heartbeat();
        let meta = read_meta(&self.dir.join("meta.json"))?;
        match meta.token {
            Some(token) if token == self.token => {}
            Some(_) => {
                return Err(io::Error::other(
                    "Refusing to release: lock token mismatch (not the owner)",
                )
                .into());
            }
            None => {
                return Err(io::Error::other(
                    "Refusing to release: lock is compromised (metadata invalid)",
                )
                .into());
            }
        }
        fs::remove_dir_all(&self.dir)?;
        Ok(())
    }

    fn stop_heartbeat(&mut self) {
        self.stop.take();
        if let Some(handle) = self.heartbeat.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if !self.released {
            let _ = self.finish();
        }
    }
}

fn try_acquire(lock_dir: &Path) -> Result<Option<Lock>, DatabaseError> {
    match make_lock_dir(lock_dir) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if !is_stale(lock_dir)? {
                return Ok(None);
            }
            return break_stale(lock_dir);
        }
        Err(error) => return Err(error.into()),
    }
    publish(lock_dir).map(Some)
}

// Only one contender may clear a stale lock, so it takes a breaker directory first.
fn break_stale(lock_dir: &Path) -> Result<Option<Lock>, DatabaseError> {
    let breaker = breaker_path(lock_dir);
    match make_lock_dir(&breaker) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if let Ok(meta) = fs::metadata(&breaker)
                && modified_age(&meta).is_some_and(|age| age > STALE)
            {
                let _ = fs::remove_dir_all(&breaker);
            }
            return Ok(None);
        }
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let result = clear_and_take(lock_dir);
    let _ = fs::remove_dir_all(&breaker);
    result
}

fn clear_and_take(lock_dir: &Path) -> Result<Option<Lock>, DatabaseError> {
    if !is_stale(lock_dir)? {
        return Ok(None);
    }
    fs::remove_dir_all(lock_dir)?;
    match make_lock_dir(lock_dir) {
        Ok(()) => publish(lock_dir).map(Some),
        Err(error) if matches!(error.kind(), ErrorKind::AlreadyExists) || is_not_empty(&error) => {
            Ok(None)
        }
        Err(error) => Err(error.into()),
    }
}

// Writes the heartbeat and the metadata, then keeps the heartbeat fresh until released.
fn publish(lock_dir: &Path) -> Result<Lock, DatabaseError> {
    let token = new_token();
    let heartbeat_path = lock_dir.join("heartbeat");
    let meta_path = lock_dir.join("meta.json");
    if let Err(error) = create_new(&heartbeat_path, b"") {
        let _ = fs::remove_dir_all(lock_dir);
        return Err(error.into());
    }
    let meta = serde_json::json!({
        "token": token,
        "pid": std::process::id(),
        "hostname": hostname(),
        "createdAt": iso_time(SystemTime::now()),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(io::Error::other)?;
    if let Err(error) = create_new(&meta_path, text.as_bytes()) {
        let _ = fs::remove_dir_all(lock_dir);
        return Err(error.into());
    }
    let (stop, stopped) = mpsc::channel::<()>();
    let beat = heartbeat_path.clone();
    let heartbeat = thread::spawn(move || beat_until_stopped(&beat, &stopped));
    Ok(Lock {
        dir: lock_dir.to_path_buf(),
        token,
        stop: Some(stop),
        heartbeat: Some(heartbeat),
        released: false,
    })
}

// The heartbeat is refreshed at a third of the stale time, so a long migration is never taken for a dead one.
fn beat_until_stopped(path: &Path, stopped: &mpsc::Receiver<()>) {
    let interval = STALE / 3;
    loop {
        match stopped.recv_timeout(interval) {
            Err(RecvTimeoutError::Timeout) => touch(path),
            Ok(()) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn touch(path: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

fn is_stale(lock_dir: &Path) -> Result<bool, DatabaseError> {
    if owner_gone(&lock_dir.join("meta.json")) {
        return Ok(true);
    }
    for candidate in
        [lock_dir.join("heartbeat"), lock_dir.join("meta.json"), lock_dir.to_path_buf()]
    {
        if let Some(age) = path_age(&candidate)? {
            return Ok(age > STALE);
        }
    }
    Ok(false)
}

fn path_age(path: &Path) -> Result<Option<Duration>, DatabaseError> {
    match fs::metadata(path) {
        Ok(meta) => Ok(modified_age(&meta)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound) => Ok(None),
        // A lock root that can't be read is treated as held, never as stale.
        Err(error) => Err(error.into()),
    }
}

fn modified_age(meta: &fs::Metadata) -> Option<Duration> {
    let modified = meta.modified().ok()?;
    SystemTime::now().duration_since(modified).ok()
}

// A lock whose owner process on this machine is gone is stale at once. Anything that cannot be read or checked is
// treated as held, so the heartbeat rule decides.
fn owner_gone(meta_path: &Path) -> bool {
    let Ok(meta) = read_meta(meta_path) else {
        return false;
    };
    let (Some(pid), Some(hostname)) = (meta.pid, meta.hostname) else {
        return false;
    };
    if hostname != self::hostname() {
        return false;
    }
    process_is_gone(pid)
}

#[cfg(target_os = "linux")]
fn process_is_gone(pid: u32) -> bool {
    !Path::new(&format!("/proc/{pid}")).exists()
}

#[cfg(all(unix, not(target_os = "linux")))]
fn process_is_gone(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stderr).contains("No such process"))
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn process_is_gone(_pid: u32) -> bool {
    false
}

struct Meta {
    token: Option<String>,
    pid: Option<u32>,
    hostname: Option<String>,
}

fn read_meta(path: &Path) -> Result<Meta, DatabaseError> {
    let text = fs::read_to_string(path)?;
    let value: serde_json::Value = serde_json::from_str(&text).map_err(io::Error::other)?;
    Ok(Meta {
        token: value.get("token").and_then(|v| v.as_str()).map(str::to_owned),
        pid: value.get("pid").and_then(|v| v.as_u64()).and_then(|v| u32::try_from(v).ok()),
        hostname: value.get("hostname").and_then(|v| v.as_str()).map(str::to_owned),
    })
}

fn make_lock_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    use std::os::unix::fs::DirBuilderExt;
    #[cfg(unix)]
    let builder = {
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = DirBuilder::new();
    builder.create(path)
}

fn create_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    // Other processes only look for these files, so no flush to disk is needed.
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(contents)
}

fn breaker_path(lock_dir: &Path) -> PathBuf {
    let mut name = lock_dir.as_os_str().to_owned();
    name.push(".breaker");
    PathBuf::from(name)
}

fn is_not_empty(error: &io::Error) -> bool {
    // ENOTEMPTY is 39 on Linux and 66 on macOS; Windows reports 145 (ERROR_DIR_NOT_EMPTY).
    matches!(error.raw_os_error(), Some(39 | 66 | 145))
}

fn jitter(delay: Duration) -> Duration {
    let ms = delay.as_millis() as u64;
    let spread = ms * 3 / 10;
    let offset = (new_random() % (2 * spread + 1)) as i64 - spread as i64;
    Duration::from_millis((ms as i64 + offset).max(0) as u64)
}

fn new_random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos());
    hasher.finish()
}

fn new_token() -> String {
    format!("{:016x}{:016x}", new_random(), new_random())
}

fn hostname() -> String {
    #[cfg(target_os = "linux")]
    if let Ok(name) = fs::read_to_string("/proc/sys/kernel/hostname") {
        return name.trim().to_owned();
    }
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The ISO 8601 UTC time with milliseconds, as JavaScript's `Date.prototype.toISOString` writes it.
fn iso_time(time: SystemTime) -> String {
    let millis = time.duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    let days = millis.div_euclid(86_400_000);
    let in_day = millis.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let (hour, minute, second, ms) =
        (in_day / 3_600_000, in_day / 60_000 % 60, in_day / 1000 % 60, in_day % 1000);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{ms:03}Z")
}

// Howard Hinnant's days-from-civil inverse: proleptic Gregorian date for a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
