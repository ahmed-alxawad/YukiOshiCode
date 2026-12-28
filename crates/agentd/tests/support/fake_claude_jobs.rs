//! A stand-in for `claude` in the end-to-end test of the job tools. It speaks the stream-json
//! protocol that the adapter expects. For each prompt it makes the job-tool calls that the prompt
//! names, through the MCP server that the backend wrote for the job, and answers with what they
//! returned.
//!
//! The prompt is JSON: `{"calls": [{"tool": "job_start", "args": {...}}]}`. Any other text is
//! answered with "done". `{"hang": true}` is never answered. A call with `"wrong_secret": true`
//! uses a secret that the backend does not know. `"$LAST"` in an argument stands for the id of the
//! job that the previous call named.
//!
//! `{"permission": "<command>"}` first raises a permission request for a Bash call of that command,
//! in the form Claude Code sends it, and waits for the backend's reply. The answer records whether it
//! was allowed or denied, and the reply's message when it was denied, before any calls.

use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

use serde_json::{Value, json};

const SERVER: &str = "yukioshi-jobs";
const SECRET_ENV: &str = "YUKIOSHI_JOB_SECRET";

fn main() {
    let config = config_path();
    let mut lines = std::io::stdin().lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        match message["type"].as_str() {
            Some("control_request") => answer_control(&message),
            Some("user") => run(&prompt_text(&message), config.as_deref(), &mut lines),
            _ => {}
        }
    }
}

/// The file of `--mcp-config`, when the backend gave the job tools.
fn config_path() -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.windows(2).find(|pair| pair[0] == "--mcp-config").map(|pair| pair[1].clone())
}

fn prompt_text(message: &Value) -> String {
    match &message["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(|part| part["text"].as_str()).collect(),
        _ => String::new(),
    }
}

fn answer_control(message: &Value) {
    if message["request"]["subtype"] != "initialize" {
        return;
    }
    let id = message["request_id"].clone();
    let reply = json!({"type": "control_response", "response": {
        "subtype": "success", "request_id": id, "response": {}}});
    println!("{reply}");
}

fn run(
    text: &str,
    config: Option<&str>,
    lines: &mut impl Iterator<Item = std::io::Result<String>>,
) {
    println!(
        "{}",
        json!({"type": "system", "subtype": "init", "session_id": "s-1", "model": "fake"})
    );
    let Ok(prompt) = serde_json::from_str::<Value>(text) else { return finish("done") };
    if prompt["hang"] == true {
        return;
    }
    let mut answers = Vec::new();
    if let Some(command) = prompt["permission"].as_str() {
        answers.push(permission(command, lines));
    }
    let mut last = String::new();
    for call in prompt["calls"].as_array().cloned().unwrap_or_default() {
        let tool = call["tool"].as_str().unwrap_or_default().to_owned();
        let mut args = call["args"].clone();
        substitute(&mut args, &last);
        let wrong = call["wrong_secret"] == true;
        let (answer, failed) = match config {
            None => ("no job tools here".to_owned(), false),
            Some(path) => match call_tool(path, &tool, &args, wrong) {
                Ok(reply) => reply,
                Err(error) => (error, true),
            },
        };
        if let Some(id) = serde_json::from_str::<Value>(&answer)
            .ok()
            .and_then(|value| value["id"].as_str().map(str::to_owned))
        {
            last = id;
        }
        let label = if failed { format!("{tool} error") } else { tool };
        answers.push(format!("{label}: {answer}"));
    }
    if answers.is_empty() {
        return finish("done");
    }
    finish(&answers.join("\n"));
}

/// Raises a permission request for a Bash call, the way Claude Code does, and reads the backend's reply to
/// it. Returns what the fake saw: whether the call was allowed, or denied with the reply's message.
fn permission(command: &str, lines: &mut impl Iterator<Item = std::io::Result<String>>) -> String {
    const ID: &str = "fake-permission-1";
    let request = json!({"type": "control_request", "request_id": ID, "request": {
        "subtype": "can_use_tool", "tool_name": "Bash", "display_name": "Bash",
        "input": {"command": command, "description": "Run a command the fake names"},
        "description": "Run a command the fake names", "tool_use_id": "toolu_fake_permission"}});
    println!("{request}");
    for line in lines.map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
        if message["type"] != "control_response" || message["response"]["request_id"] != ID {
            continue;
        }
        let reply = &message["response"]["response"];
        return match reply["behavior"].as_str() {
            Some("allow") => "permission allow".to_owned(),
            Some(_) => {
                format!("permission deny: {}", reply["message"].as_str().unwrap_or_default())
            }
            None => "permission error".to_owned(),
        };
    }
    "permission: no reply".to_owned()
}

/// Every answer the fake gives goes to `answers.log` in the job's folder, one JSON string a line, so
/// that a test can find the answer of an earlier turn after a later note has come in.
fn finish(text: &str) {
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open("answers.log") {
        let _ = writeln!(log, "{}", json!(text));
    }
    let assistant = json!({"type": "assistant", "message": {"role": "assistant",
        "content": [{"type": "text", "text": text}]}});
    println!("{assistant}");
    let result = json!({"type": "result", "subtype": "success", "is_error": false,
        "result": text, "session_id": "s-1"});
    println!("{result}");
}

fn substitute(value: &mut Value, last: &str) {
    match value {
        Value::String(text) if text == "$LAST" => *text = last.to_owned(),
        Value::Array(items) => items.iter_mut().for_each(|item| substitute(item, last)),
        Value::Object(map) => map.values_mut().for_each(|item| substitute(item, last)),
        _ => {}
    }
}

/// One tool call through the job tools' MCP server, started the way Claude Code starts it.
/// Returns the text of the answer and whether the server called it an error.
fn call_tool(path: &str, tool: &str, args: &Value, wrong: bool) -> Result<(String, bool), String> {
    let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let config: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let server = &config["mcpServers"][SERVER];
    let program = server["command"].as_str().ok_or("no command in the job tools config")?;
    let mut command = Command::new(program);
    for arg in server["args"].as_array().into_iter().flatten() {
        command.arg(arg.as_str().unwrap_or_default());
    }
    for (name, value) in server["env"].as_object().into_iter().flatten() {
        let value = value.as_str().unwrap_or_default();
        command.env(name, if wrong && name == SECRET_ENV { "not-the-secret" } else { value });
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut input = child.stdin.take().ok_or("no input to the job tools")?;
    let initialize = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": tool, "arguments": args}});
    writeln!(input, "{initialize}").map_err(|error| error.to_string())?;
    writeln!(input, "{call}").map_err(|error| error.to_string())?;
    drop(input);
    let mut answer = Err("the job tools gave no answer".to_owned());
    let output = child.stdout.take().ok_or("no output from the job tools")?;
    for line in BufReader::new(output).lines() {
        let line = line.map_err(|error| error.to_string())?;
        let Ok(reply) = serde_json::from_str::<Value>(&line) else { continue };
        if reply["id"] != 2 {
            continue;
        }
        answer = Ok(match reply.get("error") {
            Some(error) => (error["message"].as_str().unwrap_or_default().to_owned(), true),
            None => {
                let result = &reply["result"];
                let text = result["content"][0]["text"].as_str().unwrap_or_default().to_owned();
                (text, result["isError"] == true)
            }
        });
    }
    let _ = child.wait();
    // Without an answer, the reason is what the job tools wrote to stderr.
    match (answer, child.stderr.take()) {
        (Err(_), Some(mut stderr)) => {
            let mut text = String::new();
            let _ = std::io::Read::read_to_string(&mut stderr, &mut text);
            Err(format!("the job tools gave no answer: {}", text.trim()))
        }
        (answer, _) => answer,
    }
}
