//! A stand-in for `claude` in the tests. It replays a transcript from its working folder.
//!
//! Transcript lines:
//! - `> <json>`: the next line on stdin must be a message of the same kind. Ids are not compared.
//! - `< <json>` or `< <text>`: printed as it is. Ids that the transcript took from the recording
//!   are changed to the ids the caller sent, so that the answers match.
//! - `!exit <code>`: ends at once, as a process that crashes.
//! - `!wait`: reads stdin until it is closed, and never answers.
//!
//! Every line received on stdin is appended to `received.jsonl`, and the arguments are written to
//! `argv.txt`, so that the tests can check what the adapter sent.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::process::exit;

use serde_json::Value;

fn fail(message: &str, code: i32) -> ! {
    eprintln!("fake-claude: {message}");
    exit(code)
}

/// The kind of a message: its type, and the subtype or behaviour where there is one.
fn kind(message: &Value) -> String {
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    let request = message.get("request").and_then(|request| request.get("subtype"));
    let response = message.get("response");
    let answer = response.and_then(|response| response.get("subtype"));
    let behaviour = response
        .and_then(|response| response.get("response"))
        .and_then(|inner| inner.get("behavior"));
    let priority = message.get("priority");
    format!("{kind} {request:?} {answer:?} {behaviour:?} {priority:?}")
}

fn request_id(message: &Value) -> Option<String> {
    message.get("request_id").and_then(Value::as_str).map(str::to_string)
}

fn main() {
    let transcript = fs::read_to_string("transcript.jsonl")
        .unwrap_or_else(|error| fail(&format!("cannot read the transcript: {error}"), 2));
    let argv: Vec<String> = std::env::args().skip(1).collect();
    fs::write("argv.txt", argv.join("\n"))
        .unwrap_or_else(|error| fail(&format!("cannot write argv.txt: {error}"), 2));
    let mut received = OpenOptions::new()
        .create(true)
        .append(true)
        .open("received.jsonl")
        .unwrap_or_else(|error| fail(&format!("cannot open received.jsonl: {error}"), 2));

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    let mut stdout = io::stdout().lock();
    let mut ids: HashMap<String, String> = HashMap::new();

    for entry in transcript.lines().filter(|line| !line.trim().is_empty()) {
        if let Some(expected) = entry.strip_prefix("> ") {
            let expected: Value = serde_json::from_str(expected)
                .unwrap_or_else(|error| fail(&format!("bad transcript line: {error}"), 2));
            let Some(Ok(line)) = lines.next() else {
                fail(&format!("expected `{}` but stdin ended", kind(&expected)), 3);
            };
            writeln!(received, "{line}").unwrap_or_else(|error| fail(&error.to_string(), 2));
            let got: Value = serde_json::from_str(&line)
                .unwrap_or_else(|error| fail(&format!("not JSON on stdin: {error}"), 4));
            if kind(&got) != kind(&expected) {
                fail(&format!("expected `{}` but got `{}`", kind(&expected), kind(&got)), 4);
            }
            if let (Some(recorded), Some(sent)) = (request_id(&expected), request_id(&got)) {
                ids.insert(recorded, sent);
            }
        } else if let Some(printed) = entry.strip_prefix("< ") {
            let mut printed = printed.to_string();
            for (recorded, sent) in &ids {
                printed = printed.replace(recorded.as_str(), sent);
            }
            writeln!(stdout, "{printed}").unwrap_or_else(|error| fail(&error.to_string(), 5));
            stdout.flush().unwrap_or_else(|error| fail(&error.to_string(), 5));
        } else if let Some(code) = entry.strip_prefix("!exit ") {
            let code: i32 = code.trim().parse().unwrap_or(1);
            exit(code);
        } else if entry.trim() == "!wait" {
            for line in lines.by_ref() {
                let line = line.unwrap_or_default();
                writeln!(received, "{line}").unwrap_or_else(|error| fail(&error.to_string(), 2));
            }
            exit(0);
        } else {
            fail(&format!("unknown transcript line: {entry}"), 2);
        }
    }

    // The transcript is over. Like `claude`, end when the input is closed.
    for line in lines.by_ref() {
        let line = line.unwrap_or_default();
        writeln!(received, "{line}").unwrap_or_else(|error| fail(&error.to_string(), 2));
    }
}
