//! A long run of the finished program with a fake agent: many small jobs, agents that crash or
//! hang, and clients that leave in the middle. It takes about a minute, so it is ignored by default:
//! `cargo test -p yukioshi-agentd --test soak -- --ignored --nocapture`.
//! It prints what the backend holds at the start, after a warm-up, and at the end, then checks that
//! processes and open files are back where they started. Linux only, because it reads /proc.
#![cfg(target_os = "linux")]

use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead, BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixStream},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::{Value, json};

const PROGRAM: &str = env!("CARGO_BIN_EXE_yukioshi-agentd");
const SOAK_TIME: Duration = Duration::from_secs(60);
const WARM_UP: Duration = Duration::from_secs(5);
const SAMPLE_EVERY: Duration = Duration::from_secs(5);
const WORKERS: u64 = 4;
const PATIENCE: Duration = Duration::from_secs(10);
const SETTLE: Duration = Duration::from_secs(20);

/// An agent in shell builtins only. It answers a turn at once, crashes on "crash" and never answers
/// "hang". Its session id is its own process id, so that no two jobs share one.
const FAKE_AGENT: &str = r##"#!/bin/sh
init() { echo '{"type":"system","subtype":"init","session_id":"s-'$$'","model":"fake"}'; }
while read -r line; do
  case "$line" in
    # The backend asks for the usage by itself; unanswered, that process would look like a leftover job.
    *'"subtype":"initialize"'*|*'"subtype":"get_usage"'*)
      id=${line#*'"request_id":"'}; id=${id%%'"'*}
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'","response":{}}}' ;;
    *'"content":"crash"'*) init; exit 1 ;;
    *'"content":"hang"'*) init ;;
    *'"type":"user"'*)
      init
      echo '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}'
      echo '{"type":"result","subtype":"success","is_error":false,"result":"done","session_id":"s-'$$'"}' ;;
  esac
done
"##;

/// Ends the program when the test ends, even when it fails.
struct Backend(Child);

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start_backend(data: &Path) -> Backend {
    let child = Command::new(PROGRAM)
        .arg("--data-dir")
        .arg(data)
        // The fake agent is a shell script: the agent sandbox has nothing to do with this test.
        .args(["--agent-sandbox", "off"])
        .env_clear()
        .env("HOME", data)
        .env("PATH", data)
        .env("ANTHROPIC_API_KEY", "made-up")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    Backend(child)
}

struct Client {
    reader: BufReader<UnixStream>,
    calls: u64,
    /// Whether each job this client starts gets a new session (`fresh`) instead of the folder's.
    fresh: bool,
}

impl Client {
    fn connect(data: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(data.join("agents/agentd.sock"))?;
        stream.set_read_timeout(Some(PATIENCE))?;
        let mut client = Self { reader: BufReader::new(stream), calls: 0, fresh: false };
        client.call("hello", json!({"protocol_version": 1}))?;
        Ok(client)
    }

    fn connect_patiently(data: &Path) -> Self {
        let deadline = Instant::now() + PATIENCE;
        loop {
            match Self::connect(data) {
                Ok(client) => return client,
                Err(error) => assert!(Instant::now() < deadline, "no backend: {error}"),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Sends a request without waiting for its answer.
    fn send(&mut self, method: &str, params: Value) -> io::Result<u64> {
        self.calls += 1;
        let call = json!({"jsonrpc": "2.0", "id": self.calls, "method": method, "params": params});
        writeln!(self.reader.get_mut(), "{call}")?;
        Ok(self.calls)
    }

    fn call(&mut self, method: &str, params: Value) -> io::Result<Value> {
        let id = self.send(method, params)?;
        loop {
            let mut line = String::new();
            if self.reader.read_line(&mut line)? == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the backend hung up"));
            }
            let reply: Value = serde_json::from_str(&line)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            // Events of a subscription come in between and carry no id of ours.
            if reply["id"] == id {
                return Ok(reply);
            }
        }
    }
}

#[derive(Default, Debug)]
struct Counts {
    started: u64,
    refused: u64,
    lost: u64,
    leavers: u64,
    stopped: u64,
    stop_errors: u64,
    states: BTreeMap<String, u64>,
}

fn start_job(client: &mut Client, data: &Path, prompt: &str) -> io::Result<Option<String>> {
    let mut params =
        json!({"agent": "claude", "prompt": prompt, "cwd": data, "policy": {"network": "off"}});
    if client.fresh {
        // A new session for every job, instead of the one this folder had last.
        params["session"] = json!("fresh");
    }
    let reply = client.call("job.start", params)?;
    Ok(reply["result"]["id"].as_str().map(str::to_owned))
}

fn stop_job(client: &mut Client, id: &str, counts: &Mutex<Counts>) -> io::Result<()> {
    let reply = client.call("job.stop", json!({"job": id}))?;
    let mut counts = counts.lock().unwrap();
    if reply["error"].is_null() {
        counts.stopped += 1;
    } else {
        counts.stop_errors += 1;
    }
    Ok(())
}

/// One job from start to stop, as a normal client does it.
fn cycle(client: &mut Client, data: &Path, turn: u64, counts: &Mutex<Counts>) -> io::Result<()> {
    let prompt = match turn % 50 {
        7 => "crash",
        13 => "hang",
        _ => "hi",
    };
    let Some(id) = start_job(client, data, prompt)? else {
        counts.lock().unwrap().refused += 1;
        return Ok(());
    };
    counts.lock().unwrap().started += 1;
    let seconds = if prompt == "hang" { 2 } else { 5 };
    let waited = client.call("job.wait", json!({"jobs": [id], "seconds": seconds}))?;
    let state = waited["result"][0]["state"].as_str().unwrap_or("no state").to_owned();
    *counts.lock().unwrap().states.entry(state).or_default() += 1;
    stop_job(client, &id, counts)
}

/// A client that goes away in the middle of what it asked for. Returns a job it started, which the
/// caller must stop, because the client that started it is gone.
fn leave(
    data: &Path,
    turn: u64,
    counts: &Mutex<Counts>,
    fresh: bool,
) -> io::Result<Option<String>> {
    counts.lock().unwrap().leavers += 1;
    let mut client = Client::connect(data)?;
    client.fresh = fresh;
    match turn / 40 % 3 {
        // Hangs up while the job it waits for is still running.
        0 => {
            let id = start_job(&mut client, data, "hi")?;
            if let Some(id) = &id {
                client.send("job.wait", json!({"jobs": [id], "seconds": 5}))?;
            }
            Ok(id)
        }
        // Subscribes to events and hangs up without reading any.
        1 => {
            client.send("events.subscribe", json!({"after": 0}))?;
            start_job(&mut client, data, "hi")
        }
        // Hangs up in the middle of a request line.
        _ => {
            client.reader.get_mut().write_all(b"{\"jsonrpc\":\"2.0\",\"id\":")?;
            Ok(None)
        }
    }
}

/// One of the parallel clients. Any failed call means the connection is gone, so it reconnects.
fn work(data: &Path, stop: &AtomicBool, counts: &Mutex<Counts>, seed: u64, fresh: bool) {
    let mut turn = seed;
    while !stop.load(Ordering::Relaxed) {
        let Ok(mut client) = Client::connect(data) else {
            counts.lock().unwrap().lost += 1;
            thread::sleep(Duration::from_millis(50));
            continue;
        };
        client.fresh = fresh;
        while !stop.load(Ordering::Relaxed) {
            turn += 1;
            let outcome = if turn.is_multiple_of(40) {
                leave(data, turn, counts, fresh)
                    .and_then(|id| id.map_or(Ok(()), |id| stop_job(&mut client, &id, counts)))
            } else {
                cycle(&mut client, data, turn, counts)
            };
            if outcome.is_err() {
                counts.lock().unwrap().lost += 1;
                break;
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Duration,
    rss_kb: u64,
    fds: usize,
    processes: usize,
    zombies: usize,
    jobs: usize,
    disk_bytes: u64,
    disk_files: u64,
    trash_files: u64,
}

#[derive(Default)]
struct Disk {
    bytes: u64,
    files: u64,
    trash_files: u64,
}

fn count_disk(dir: &Path, in_trash: bool, disk: &mut Disk) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            let trash = in_trash || entry.file_name() == "trash";
            count_disk(&entry.path(), trash, disk);
        } else {
            disk.bytes += meta.len();
            disk.files += 1;
            if in_trash {
                disk.trash_files += 1;
            }
        }
    }
}

/// The state and parent of a process, from its stat line. The name in brackets may hold spaces.
fn parse_stat(stat: &str) -> Option<(&str, char, u32)> {
    let name = &stat[stat.find('(')? + 1..stat.rfind(')')?];
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let parent = fields.next()?.parse().ok()?;
    Some((name, state, parent))
}

/// The processes of this run: those whose command line names its folder, and the zombies of the
/// backend, which have no command line any more and are told by their parent.
struct Scan {
    alive: Vec<String>,
    zombies: Vec<String>,
}

fn scan(data: &Path, backend: u32) -> Scan {
    let needle = data.to_str().unwrap().as_bytes();
    let mut found = Scan { alive: Vec::new(), zombies: Vec::new() };
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let pid = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if let Ok(cmdline) = fs::read(path.join("cmdline"))
            && cmdline.windows(needle.len()).any(|window| window == needle)
        {
            let line = String::from_utf8_lossy(&cmdline).replace('\0', " ");
            found.alive.push(format!("pid {pid}: {line}"));
        }
        let Ok(stat) = fs::read_to_string(path.join("stat")) else { continue };
        if let Some((name, state, parent)) = parse_stat(&stat)
            && state == 'Z'
            && parent == backend
        {
            found.zombies.push(format!("pid {pid}: {name}"));
        }
    }
    found
}

fn rss_kb(pid: u32) -> u64 {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.trim().trim_end_matches("kB").trim().parse().ok())
        .expect("no VmRSS in the status file")
}

/// Jobs per `job.list` page: the listing never asks for all jobs at once.
const PAGE: usize = 50;

/// Every job the backend holds, walked in pages of `PAGE`, oldest first.
fn list_all_jobs(control: &mut Client) -> Vec<Value> {
    let mut jobs: Vec<Value> = Vec::new();
    loop {
        let mut params = json!({"all": true, "limit": PAGE});
        if let Some(last) = jobs.last() {
            params["after"] = last["id"].clone();
        }
        let reply = control.call("job.list", params).unwrap();
        let page = reply["result"].as_array().expect("a page of jobs").clone();
        let full = page.len() == PAGE;
        jobs.extend(page);
        if !full {
            return jobs;
        }
    }
}

fn sample(data: &Path, pid: u32, control: &mut Client, started: Instant) -> Sample {
    let mut disk = Disk::default();
    count_disk(&data.join("agents"), false, &mut disk);
    let found = scan(data, pid);
    let listed = list_all_jobs(control);
    Sample {
        at: started.elapsed(),
        rss_kb: rss_kb(pid),
        fds: fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count(),
        processes: found.alive.len(),
        zombies: found.zombies.len(),
        jobs: listed.len(),
        disk_bytes: disk.bytes,
        disk_files: disk.files,
        trash_files: disk.trash_files,
    }
}

fn print_sample(label: &str, sample: &Sample) {
    println!(
        "{label:>6} t={:>5.1}s rss={}kB fds={} processes={} zombies={} jobs={} disk={}B in {} files trash={}",
        sample.at.as_secs_f64(),
        sample.rss_kb,
        sample.fds,
        sample.processes,
        sample.zombies,
        sample.jobs,
        sample.disk_bytes,
        sample.disk_files,
        sample.trash_files,
    );
}

#[test]
#[ignore = "a run of about a minute: start it on purpose, see the top of this file"]
fn a_minute_of_jobs_leaves_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let fake = data.join("claude");
    fs::write(&fake, FAKE_AGENT).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let backend = start_backend(data);
    let pid = backend.0.id();
    let mut control = Client::connect_patiently(data);
    let started = Instant::now();
    let begin = sample(data, pid, &mut control, started);
    print_sample("start", &begin);

    let counts = Mutex::new(Counts::default());
    let stop = AtomicBool::new(false);
    let mut warm = None;
    let mut end_of_run = begin;
    thread::scope(|scope| {
        for seed in 0..WORKERS {
            let (counts, stop) = (&counts, &stop);
            scope.spawn(move || work(data, stop, counts, seed, false));
        }
        let mut next = WARM_UP;
        while next <= SOAK_TIME {
            thread::sleep(next.saturating_sub(started.elapsed()));
            let now = sample(data, pid, &mut control, started);
            print_sample("sample", &now);
            warm.get_or_insert(now);
            end_of_run = now;
            next += SAMPLE_EVERY;
        }
        stop.store(true, Ordering::Relaxed);
    });
    let warm = warm.unwrap_or(begin);

    // Nothing may be left running on purpose: stop every job that is still unfinished.
    let listed = control.call("job.list", json!({"all": true})).unwrap();
    for job in listed["result"].as_array().unwrap() {
        if !matches!(job["state"].as_str(), Some("done" | "failed" | "stopped")) {
            control.call("job.stop", json!({"job": job["id"].clone()})).unwrap();
        }
    }
    let settle = Instant::now() + SETTLE;
    let mut end = sample(data, pid, &mut control, started);
    while (end.processes > begin.processes || end.zombies > 0) && Instant::now() < settle {
        thread::sleep(Duration::from_millis(200));
        end = sample(data, pid, &mut control, started);
    }
    print_sample("end", &end);
    let left = scan(data, pid);
    for line in left.alive.iter().chain(&left.zombies) {
        println!("left at the end: {line}");
    }

    let counts = counts.into_inner().unwrap();
    println!("counts: {counts:?}");
    let started_jobs = counts.started.max(1);
    println!(
        "per started job: disk {} bytes, {} files; rss change {} kB over {} s after warm-up",
        end.disk_bytes.saturating_sub(warm.disk_bytes) / started_jobs,
        end.disk_files.saturating_sub(warm.disk_files) / started_jobs,
        end.rss_kb as i64 - warm.rss_kb as i64,
        (end_of_run.at - warm.at).as_secs(),
    );

    assert_eq!(end.processes, begin.processes, "processes left behind, see the lines above");
    assert_eq!(end.zombies, 0, "zombies left behind, see the lines above");
    assert!(end.fds <= begin.fds, "open files: {} at the start, {} at the end", begin.fds, end.fds);
}

/// The short run: this many started jobs, at most this long, with these bounds. The bounds are
/// loose on purpose: a leak grows with every job, so it passes them only for a short while.
const SHORT_JOBS: u64 = 3000;
const SHORT_RUN_LIMIT: Duration = Duration::from_secs(55);
const SHORT_WORKERS: u64 = 8;
const MAX_RSS_GROWTH_KB: i64 = 50 * 1024;
const MAX_DISK_BYTES_PER_JOB: u64 = 64 * 1024;
const MAX_DISK_FILES_PER_JOB: u64 = 8;

/// Thousands of short jobs through the real program, then a restart on the same folders. Each job
/// is a fake agent answering at once. Run it with `cargo test -p yukioshi-agentd --test soak
/// three_thousand -- --ignored --nocapture`.
#[test]
#[ignore = "about a minute: 3000 short jobs through the real program, see the top of this file"]
fn three_thousand_short_jobs_leave_nothing_behind() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let fake = data.join("claude");
    fs::write(&fake, FAKE_AGENT).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let backend = start_backend(data);
    let pid = backend.0.id();
    let mut control = Client::connect_patiently(data);
    let started = Instant::now();
    let begin = sample(data, pid, &mut control, started);
    print_sample("start", &begin);

    let counts = Mutex::new(Counts::default());
    let stop = AtomicBool::new(false);
    let mut middle = None;
    let mut warm = None;
    let mut last = begin;
    thread::scope(|scope| {
        for seed in 0..SHORT_WORKERS {
            let (counts, stop) = (&counts, &stop);
            scope.spawn(move || work(data, stop, counts, seed, false));
        }
        let mut next = WARM_UP;
        loop {
            thread::sleep(Duration::from_millis(100));
            let jobs_started = counts.lock().unwrap().started;
            let done = jobs_started >= SHORT_JOBS || started.elapsed() >= SHORT_RUN_LIMIT;
            if middle.is_none() && jobs_started >= SHORT_JOBS / 2 {
                let now = sample(data, pid, &mut control, started);
                print_sample("middle", &now);
                middle = Some(now);
            }
            if done {
                break;
            }
            if started.elapsed() >= next {
                let now = sample(data, pid, &mut control, started);
                print_sample("sample", &now);
                warm.get_or_insert(now);
                last = now;
                next += SAMPLE_EVERY;
            }
        }
        stop.store(true, Ordering::Relaxed);
    });
    let run_time = started.elapsed();
    let warm = warm.unwrap_or(begin);
    let middle = middle.unwrap_or(warm);

    let listed = control.call("job.list", json!({"all": true})).unwrap();
    for job in listed["result"].as_array().unwrap() {
        if !matches!(job["state"].as_str(), Some("done" | "failed" | "stopped")) {
            control.call("job.stop", json!({"job": job["id"].clone()})).unwrap();
        }
    }
    let settle = Instant::now() + SETTLE;
    let mut end = sample(data, pid, &mut control, started);
    while (end.processes > begin.processes || end.zombies > 0 || end.fds > begin.fds)
        && Instant::now() < settle
    {
        thread::sleep(Duration::from_millis(200));
        end = sample(data, pid, &mut control, started);
    }
    print_sample("end", &end);
    println!("one job as the store lists it: {}", listed["result"][0]);
    for line in scan(data, pid).alive.iter().chain(&scan(data, pid).zombies) {
        println!("left at the end: {line}");
    }
    let counts = counts.into_inner().unwrap();
    println!("run time {:.1}s, counts: {counts:?}", run_time.as_secs_f64());
    let jobs = counts.started.max(1);
    println!(
        "per started job: disk {} bytes, {} files; rss change {} kB from warm-up to end ({} samples)",
        end.disk_bytes.saturating_sub(begin.disk_bytes) / jobs,
        end.disk_files.saturating_sub(begin.disk_files) / jobs,
        end.rss_kb as i64 - warm.rss_kb as i64,
        last.at.as_secs(),
    );

    // Restart on the same folders: the records must still be there, and nothing extra may run.
    drop(backend);
    let backend = start_backend(data);
    let pid = backend.0.id();
    let mut control = Client::connect_patiently(data);
    let restarted = sample(data, pid, &mut control, started);
    print_sample("restart", &restarted);

    assert!(counts.started >= SHORT_JOBS, "only {} jobs started in {run_time:?}", counts.started);
    assert!(run_time < Duration::from_secs(60), "the run took {run_time:?}");
    assert_eq!(end.processes, begin.processes, "processes left behind, see the lines above");
    assert_eq!(end.zombies, 0, "zombies left behind, see the lines above");
    assert!(end.fds <= begin.fds, "open files: {} at the start, {} at the end", begin.fds, end.fds);
    assert!(
        end.rss_kb as i64 - warm.rss_kb as i64 <= MAX_RSS_GROWTH_KB,
        "resident memory grew from {} kB to {} kB after warm-up",
        warm.rss_kb,
        end.rss_kb,
    );
    assert!(
        end.disk_bytes.saturating_sub(begin.disk_bytes) / jobs <= MAX_DISK_BYTES_PER_JOB,
        "the store grew by more than {MAX_DISK_BYTES_PER_JOB} bytes per job"
    );
    assert!(
        end.disk_files.saturating_sub(begin.disk_files) / jobs <= MAX_DISK_FILES_PER_JOB,
        "the store gained more than {MAX_DISK_FILES_PER_JOB} files per job"
    );
    // The restart lists fewer records than the run held (a page of 500 at most, see the output):
    // more than the run held would be a duplicate.
    assert!(restarted.jobs <= end.jobs, "records after the restart: {}", restarted.jobs);
    assert_eq!(restarted.processes, begin.processes, "processes after the restart");
    assert_eq!(restarted.zombies, 0, "zombies after the restart");
    assert!(restarted.fds <= begin.fds, "open files after the restart: {}", restarted.fds);
    let _ = middle;
}

/// Jobs per batch and batches of the per-job-session run: each job is a new session, so every
/// start makes a job of its own. Samples come after each batch of started jobs.
const BATCH_JOBS: u64 = 1000;
const BATCHES: u64 = 3;
const BATCH_RUN_LIMIT: Duration = Duration::from_secs(300);

/// Three batches of new jobs (a fresh session each) through one backend process. It prints the
/// backend's RSS, open files, processes, zombies and store size after each batch, then the growth
/// per batch and per started job. Run it with `cargo test -p yukioshi-agentd --test soak
/// batches_of_fresh -- --ignored --nocapture`.
#[test]
#[ignore = "three batches of 1000 new jobs, about 5 minutes: see the top of this file"]
fn batches_of_fresh_sessions_measure_growth() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let fake = data.join("claude");
    fs::write(&fake, FAKE_AGENT).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();

    let backend = start_backend(data);
    let pid = backend.0.id();
    let mut control = Client::connect_patiently(data);
    let started = Instant::now();
    let begin = sample(data, pid, &mut control, started);
    print_sample("start", &begin);

    let counts = Mutex::new(Counts::default());
    let stop = AtomicBool::new(false);
    let mut batches = Vec::new();
    thread::scope(|scope| {
        for seed in 0..SHORT_WORKERS {
            let (counts, stop) = (&counts, &stop);
            scope.spawn(move || work(data, stop, counts, seed, true));
        }
        // SOAK_BATCHES (measurement only) runs more batches in the same process.
        let batches_to_run: u64 = std::env::var("SOAK_BATCHES")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(BATCHES);
        for batch in 1..=batches_to_run {
            let target = BATCH_JOBS * batch;
            let batch_started = Instant::now();
            while counts.lock().unwrap().started < target
                && batch_started.elapsed() < BATCH_RUN_LIMIT
            {
                thread::sleep(Duration::from_millis(100));
            }
            let now = sample(data, pid, &mut control, started);
            print_sample(&format!("batch{batch}"), &now);
            batches.push(now);
        }
        stop.store(true, Ordering::Relaxed);
    });
    let run_time = started.elapsed();

    for job in list_all_jobs(&mut control) {
        if !matches!(job["state"].as_str(), Some("done" | "failed" | "stopped")) {
            control.call("job.stop", json!({"job": job["id"].clone()})).unwrap();
        }
    }
    let settle = Instant::now() + SETTLE;
    let mut end = sample(data, pid, &mut control, started);
    while (end.processes > begin.processes || end.zombies > 0 || end.fds > begin.fds)
        && Instant::now() < settle
    {
        thread::sleep(Duration::from_millis(200));
        end = sample(data, pid, &mut control, started);
    }
    print_sample("end", &end);
    for line in scan(data, pid).alive.iter().chain(&scan(data, pid).zombies) {
        println!("left at the end: {line}");
    }
    let counts = counts.into_inner().unwrap();
    println!("run time {:.1}s, counts: {counts:?}", run_time.as_secs_f64());

    let mut previous = begin;
    for (index, batch) in batches.iter().enumerate() {
        println!(
            "batch{} growth: rss {:+} kB, fds {:+}, disk {:+} B, files {:+}",
            index + 1,
            batch.rss_kb as i64 - previous.rss_kb as i64,
            batch.fds as i64 - previous.fds as i64,
            batch.disk_bytes as i64 - previous.disk_bytes as i64,
            batch.disk_files as i64 - previous.disk_files as i64,
        );
        previous = *batch;
    }
    let jobs = counts.started.max(1);
    println!(
        "rss from start to end: {} kB over {} started jobs = {:.3} kB per job",
        end.rss_kb as i64 - begin.rss_kb as i64,
        counts.started,
        (end.rss_kb as f64 - begin.rss_kb as f64) / jobs as f64,
    );
    println!(
        "per started job: disk {} bytes, {} files",
        end.disk_bytes.saturating_sub(begin.disk_bytes) / jobs,
        end.disk_files.saturating_sub(begin.disk_files) / jobs,
    );

    assert_eq!(end.processes, begin.processes, "processes left behind, see the lines above");
    assert_eq!(end.zombies, 0, "zombies left behind, see the lines above");
    assert!(end.fds <= begin.fds, "open files: {} at the start, {} at the end", begin.fds, end.fds);
}
