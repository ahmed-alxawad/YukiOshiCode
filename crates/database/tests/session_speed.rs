//! Timed comparison of this crate with the TypeScript program on one database file: opening, listing 2,000 sessions,
//! and loading one session with 5,000 messages. Ignored by default; it runs bun through the wrapper, so it needs
//! `YUKIOSHI_GEN_SH`:
//!   YUKIOSHI_GEN_SH=/path/to/gen.sh cargo test -p yukioshi-database --test session_speed -- --ignored --nocapture
//! The numbers are printed, not asserted, since they depend on the machine.

mod session_common;

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

use serde_json::Value;
use yukioshi_database::session::{self, MessageQuery, Order, Scope, SessionQuery};
use yukioshi_database::{Database, Layout};

const BIG: &str = "ses_speed_big";

/// The peak resident memory of this process in kilobytes, from the kernel's high-water mark. `None` off Linux.
fn peak_rss_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmHWM:"))?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn run_bun(gen_sh: &str, wt_root: &PathBuf, args: &[&str]) -> String {
    let output = Command::new("bash")
        .arg(gen_sh)
        .arg("crates/database/tests/golden/session/speed.ts")
        .args(args)
        .current_dir(wt_root)
        .output()
        .expect("bun through the wrapper");
    assert!(output.status.success(), "bun failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().last().unwrap_or_default().to_owned()
}

#[test]
#[ignore = "needs YUKIOSHI_GEN_SH; prints timings"]
fn rust_and_typescript_open_list_and_load_the_same_file() {
    let gen_sh = std::env::var("YUKIOSHI_GEN_SH").expect("YUKIOSHI_GEN_SH names the wrapper");
    let wt_root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let folder = tempfile::tempdir().expect("folder");
    let file = folder.path().join("speed.db");
    let file_text = file.to_string_lossy().into_owned();
    run_bun(&gen_sh, &wt_root, &["make", &file_text]);

    let data = folder.path().join("data");
    let state = folder.path().join("state");
    std::fs::create_dir_all(&data).expect("data");
    std::fs::create_dir_all(&state).expect("state");
    let layout = Layout::new(&data, &state);

    let start = Instant::now();
    let database = Database::open(&file, &layout).expect("open");
    let open_ms = start.elapsed().as_secs_f64() * 1000.0;

    let start = Instant::now();
    let query =
        SessionQuery { scope: Scope::Directory("/speed/project"), ..SessionQuery::default() };
    let sessions = session::list_sessions(database.connection(), &query).expect("list");
    let list_ms = start.elapsed().as_secs_f64() * 1000.0;

    let start = Instant::now();
    let page =
        MessageQuery { session_id: BIG, kind: None, order: Order::Asc, limit: None, cursor: None };
    let messages = session::messages_with_parts(database.connection(), &page).expect("messages");
    let load_ms = start.elapsed().as_secs_f64() * 1000.0;

    assert_eq!(sessions.len(), 2001);
    assert_eq!(messages.len(), 5000);
    let rust_peak = peak_rss_kb();
    drop(messages);
    drop(sessions);
    drop(database);

    let ts_open_list_load = run_bun(&gen_sh, &wt_root, &["measure", &file_text]);
    let ts: Value = serde_json::from_str(&ts_open_list_load).expect("TypeScript summary");
    println!(
        "rust: open {open_ms:.1} ms, list {} sessions {list_ms:.1} ms, load {} messages {load_ms:.1} ms, peak {} KB",
        2001,
        5000,
        rust_peak.map_or("n/a".to_owned(), |kb| kb.to_string())
    );
    println!(
        "typescript: open {:.1} ms, list {:.1} ms, load {:.1} ms, peak {} KB",
        ts["openedMs"].as_f64().unwrap_or(0.0),
        ts["listMs"].as_f64().unwrap_or(0.0),
        ts["loadMs"].as_f64().unwrap_or(0.0),
        ts["peakRssKb"]
    );
    let _ = PathBuf::new();
}
