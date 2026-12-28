//! After a browser ends, no process of it is left behind: not its crash-report helper, not its
//! renderers. Each test runs a real installed Brave, Chrome, Chromium or Edge in headless mode, and
//! counts the processes whose command line names the session folder (the profile is inside it).
//! The count is taken from /proc, so it also sees helpers that left the browser's process group.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_supervisor::Supervisor;

async fn start(state: &Path) -> (Supervisor, Browser) {
    let supervisor =
        Supervisor::start_for_pipes(state.to_path_buf()).expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let browser =
        Browser::start(&supervisor, state, options).await.expect("a headless browser starts");
    (supervisor, browser)
}

/// Processes whose command line contains `needle`. Processes that vanish while being read do not
/// count.
fn processes_naming(needle: &str) -> Vec<u32> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .map(|line| {
                    let text = String::from_utf8_lossy(&line).replace('\0', " ");
                    text.contains(needle)
                })
                .unwrap_or(false)
        })
        .collect()
}

/// Waits up to `limit` until no process names `needle`; returns what is left at the end.
async fn left_after(needle: &str, limit: Duration) -> Vec<u32> {
    let deadline = Instant::now() + limit;
    loop {
        let left = processes_naming(needle);
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn kill_hard(pid: u32) {
    let _ = Command::new("kill").arg("-KILL").arg(pid.to_string()).status();
}

#[tokio::test]
async fn closing_the_browser_leaves_no_process_of_it() {
    let state = tempfile::tempdir().expect("temp folder");
    let (_supervisor, browser) = start(state.path()).await;
    let folder: PathBuf = browser.folder().to_path_buf();
    let needle = folder.display().to_string();
    browser.close().await.expect("the browser closes");
    let left = left_after(&needle, Duration::from_secs(10)).await;
    assert!(left.is_empty(), "processes still name {needle}: {left:?}");
}

#[tokio::test]
async fn a_browser_that_crashes_leaves_no_process_of_it() {
    let state = tempfile::tempdir().expect("temp folder");
    let (_supervisor, browser) = start(state.path()).await;
    let folder: PathBuf = browser.folder().to_path_buf();
    let needle = folder.display().to_string();
    let pid = browser.pid().expect("the browser has a process");
    kill_hard(pid);
    let left = left_after(&needle, Duration::from_secs(15)).await;
    drop(browser);
    assert!(left.is_empty(), "processes still name {needle} after the crash: {left:?}");
}

#[tokio::test]
async fn dropping_the_browser_leaves_no_process_of_it() {
    let state = tempfile::tempdir().expect("temp folder");
    let (_supervisor, browser) = start(state.path()).await;
    let folder: PathBuf = browser.folder().to_path_buf();
    let needle = folder.display().to_string();
    drop(browser);
    let left = left_after(&needle, Duration::from_secs(15)).await;
    assert!(left.is_empty(), "processes still name {needle}: {left:?}");
}

/// Runs the real program with a real browser, as `restart.rs` does, and kills the program itself.
/// Nothing in the program runs after SIGKILL, so only the processes that the browser and the
/// supervisor set up can end the browser's tree.
#[tokio::test]
async fn killing_the_program_leaves_no_browser_process_behind() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = support::TestServer::start().await;
    let page = server.url("/");
    let grant = page.trim_start_matches("http://").trim_end_matches('/').to_owned();
    let mut program = std::process::Command::new(env!("CARGO_BIN_EXE_yukioshi-browser"))
        .arg("--state")
        .arg(state.path())
        .args(["--local-only", "--grant"])
        .arg(grant)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the program starts");
    let needle = format!("{}/browser/", state.path().display());
    {
        use std::io::{BufRead, Write};
        let stdin = program.stdin.as_mut().expect("stdin is piped");
        let request = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "open", "arguments": { "url": page } },
        });
        writeln!(stdin, "{request}").expect("the request is written");
        let mut line = String::new();
        std::io::BufReader::new(program.stdout.as_mut().expect("stdout is piped"))
            .read_line(&mut line)
            .expect("the answer is read");
    }
    assert!(!processes_naming(&needle).is_empty(), "the browser runs before the kill");
    kill_hard(program.id());
    let _ = program.wait();
    let left = left_after(&needle, Duration::from_secs(15)).await;
    assert!(
        left.is_empty(),
        "processes still name {needle} after the program was killed: {left:?}"
    );
}
