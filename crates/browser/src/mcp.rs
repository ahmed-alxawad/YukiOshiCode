//! The browser tools as an MCP server over stdio: JSON-RPC lines, the tools capability, and
//! nothing else. It has the same shape as the job tools in crates/jobtools, so one client code
//! path serves both.

use std::io;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::actions::ActionError;
use crate::cdp::CdpError;
use crate::contract::{self, EFFECT_METHOD, GRANT_METHOD, HANDOFF_METHOD, LOGIN_METHOD};
use crate::error::BrowserError;
use crate::session::Browser;
use crate::tools;

const PROTOCOL: &str = "2025-06-18";
/// Longest request line accepted. A longer one ends the server, so nothing is buffered without limit.
pub const MAX_LINE: usize = 1024 * 1024;

/// How `serve_until_idle` ended: the input ended, no request came within the idle limit, or a call
/// found the browser lost (stopped, or its connection closed). `answered` says whether this browser
/// had answered a call successfully before it was lost. `Handoff` means the user asked to take the
/// browser over (`hold`) or to give it back; the caller ends this browser and starts it again.
#[derive(Debug, PartialEq, Eq)]
pub enum Served {
    Ended,
    Idle,
    Lost { answered: bool },
    Handoff { hold: bool },
}

/// The answer to a model call while the user holds the browser. Nothing is run and no page is read.
pub const HELD_TEXT: &str = "The user has the browser now. Nothing is run or read in it until the user gives it back; wait for that and do not try another way.";

/// What a reply says about the browser. Only a tool call can change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Health {
    Other,
    Answered,
    Lost,
}

/// Serves requests until the input ends. Each line is one request or notification; notifications
/// have no id and get no answer.
pub async fn serve<R, W>(input: R, output: W, browser: &mut Browser) -> io::Result<()>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    serve_until_idle(input, output, browser, None).await.map(|_| ())
}

/// Like `serve`, and ends with `Served::Idle` when no request arrives for `idle`. Nothing is read
/// in that wait: the request that ends it is still in the input for the next call.
pub async fn serve_until_idle<R, W>(
    input: R,
    output: W,
    browser: &mut Browser,
    idle: Option<Duration>,
) -> io::Result<Served>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    serve_session(input, output, browser, idle, false).await
}

/// Like `serve_until_idle`, for a browser that the user may hold (`held`). While it is held, the
/// model's calls and the client's effect questions are refused without reading the page, and the
/// idle limit does not end the browser: the user is using it. The client's handoff request ends the
/// loop with `Served::Handoff`.
pub async fn serve_session<R, W>(
    mut input: R,
    mut output: W,
    browser: &mut Browser,
    idle: Option<Duration>,
    held: bool,
) -> io::Result<Served>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut answered = false;
    // A held browser is never ended for being idle.
    let idle = if held { None } else { idle };
    loop {
        if let Some(limit) = idle {
            // `fill_buf` only looks at the next bytes, so a request that arrives after the wait is kept.
            match tokio::time::timeout(limit, input.fill_buf()).await {
                Err(_) => return Ok(Served::Idle),
                Ok(Err(error)) => return Err(error),
                Ok(Ok(next)) => {
                    if next.is_empty() {
                        return Ok(Served::Ended);
                    }
                }
            }
        }
        let mut line = String::new();
        let read = (&mut input).take(MAX_LINE as u64).read_line(&mut line).await?;
        if read == 0 {
            return Ok(Served::Ended);
        }
        if !line.ends_with('\n') && line.len() >= MAX_LINE {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "request too long"));
        }
        let Ok(request) = serde_json::from_str::<Value>(&line) else {
            write(&mut output, &error(Value::Null, -32700, "not JSON")).await?;
            continue;
        };
        let Some(id) = request.get("id").cloned() else { continue };
        if request.get("method").and_then(Value::as_str) == Some(HANDOFF_METHOD) {
            let Some(hold) = request.pointer("/params/held").and_then(Value::as_bool) else {
                let refused = error(id, -32602, "yukioshi/handoff needs {\"held\": true or false}");
                write(&mut output, &refused).await?;
                continue;
            };
            write(&mut output, &result(id, json!({"held": hold}))).await?;
            // Only a change of state ends the loop, and the answer is written first: the caller starts
            // the browser again (headed while held) before the next request. A repeat keeps it as it is.
            if hold != held {
                return Ok(Served::Handoff { hold });
            }
            continue;
        }
        let (reply, health) = handle(&request, id, browser, held).await;
        write(&mut output, &reply).await?;
        match health {
            // The lost call is answered first; the caller starts a browser again before the next request.
            Health::Lost => return Ok(Served::Lost { answered }),
            Health::Answered => answered = true,
            Health::Other => {}
        }
    }
}

async fn handle(request: &Value, id: Value, browser: &mut Browser, held: bool) -> (Value, Health) {
    let method = request.get("method").and_then(Value::as_str);
    // While the user holds the browser, a call or an effect question would read or run in it: refused.
    if held && method == Some("tools/call") {
        let text = json!({"content": [{"type": "text", "text": HELD_TEXT}], "isError": true});
        return (result(id, text), Health::Other);
    }
    if held && method == Some(EFFECT_METHOD) {
        return (error(id, -32000, HELD_TEXT), Health::Other);
    }
    if method == Some("tools/call") {
        return call(request, id, browser).await;
    }
    (route(request, id, browser).await, Health::Other)
}

/// The requests that are not tool calls. Tool calls go through `call`, which says what it found.
async fn route(request: &Value, id: Value, browser: &mut Browser) -> Value {
    match request.get("method").and_then(Value::as_str) {
        Some("initialize") => result(
            id,
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "yukioshi-browser", "version": env!("CARGO_PKG_VERSION")},
            }),
        ),
        Some("ping") => result(id, json!({})),
        Some("tools/list") => result(id, json!({"tools": tools::mcp_tools()})),
        // The client's own requests, not tools: see contract::EFFECT_METHOD and GRANT_METHOD.
        Some(EFFECT_METHOD) => effect(request, id, browser).await,
        Some(GRANT_METHOD) => grant(request, id, browser),
        Some(LOGIN_METHOD) => login(request, id, browser).await,
        Some(other) => error(id, -32601, &format!("no method '{other}'")),
        None => error(id, -32600, "no method"),
    }
}

async fn call(request: &Value, id: Value, browser: &mut Browser) -> (Value, Health) {
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    if !tools::tool_names().contains(&name) {
        return (
            error(
                id,
                -32602,
                &format!(
                    "no tool '{name}'; the browser tools are {}",
                    tools::tool_names().join(", ")
                ),
            ),
            Health::Other,
        );
    }
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    // In MCP the _meta sits beside `name` and `arguments`, so the model cannot write it.
    let approved = contract::is_approved(params.get("_meta"));
    if let Err(refused) = tools::check_approval(browser, name, &args, approved).await {
        return (
            result(
                id,
                json!({"content": [{"type": "text", "text": refused.to_string()}], "isError": true}),
            ),
            Health::Other,
        );
    }
    browser.set_approved(approved);
    let answer = tools::run(browser, name, &args).await;
    browser.set_approved(false);
    match answer {
        Ok(text) => {
            (result(id, json!({"content": [{"type": "text", "text": text}]})), Health::Answered)
        }
        Err(error) if connection_lost(&error) => (
            result(
                id,
                json!({"content": [{"type": "text", "text": lost_text(name)}], "isError": true}),
            ),
            Health::Lost,
        ),
        Err(error) => {
            let text = error.to_string();
            (
                result(id, json!({"content": [{"type": "text", "text": text}], "isError": true})),
                Health::Other,
            )
        }
    }
}

/// Whether a call failed because the browser stopped or its connection closed (not a timeout or a
/// page error). The browser then has to be started again by the caller.
fn connection_lost(error: &BrowserError) -> bool {
    matches!(
        error,
        BrowserError::Cdp(CdpError::Closed(_))
            | BrowserError::Cdp(CdpError::Io(_))
            | BrowserError::Action(ActionError::Browser(CdpError::Closed(_) | CdpError::Io(_)))
    )
}

/// What the model reads when its call found the browser lost. Nothing is repeated: a click, typing
/// or another action that may have had an effect has an unknown outcome, and the model must look first.
fn lost_text(name: &str) -> String {
    let restart = "The program starts the browser again before the next call: its tabs and \
        references from before are gone, so open the page again.";
    let may_have_effect = tools::specs().iter().any(|spec| spec.name == name && spec.effect);
    if may_have_effect {
        format!(
            "The browser stopped during {name}. Whether {name} had an effect is unknown, and it was not repeated: read the page before you act again. {restart}"
        )
    } else {
        format!("The browser stopped during {name}; the call was not repeated. {restart}")
    }
}

/// What a call would need from the user: the permission and whether the client must ask. The client
/// asks before it calls the tool; this does not run the tool.
async fn effect(request: &Value, id: Value, browser: &mut Browser) -> Value {
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let permission = match contract::permission(name, &args) {
        Ok(permission) => permission,
        Err(refused) => return error(id, -32602, &refused.to_string()),
    };
    let ask = tools::asks(browser, name, &args).await;
    // The page as the question sees it: an approved call checks that it has not changed since.
    tools::remember_question(browser, name, &args).await;
    result(id, json!({"permission": permission.resource(), "ask": ask}))
}

/// Fills the saved sign-in of `origin` into the password field of the current page. Only the client sends
/// this request, after the user's answer. The password is not echoed: an answer names the origin only.
async fn login(request: &Value, id: Value, browser: &mut Browser) -> Value {
    // Switched off (see login::ENABLED): nothing is typed and the password is not read.
    if !crate::login::ENABLED {
        return error(id, -32601, "site sign-ins are switched off in this version");
    }
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let (Some(origin), Some(password)) = (params["origin"].as_str(), params["password"].as_str())
    else {
        return error(id, -32602, "the sign-in needs an origin and a password");
    };
    let session = match browser.tabs.get(None) {
        Ok(tab) => tab.session.clone(),
        Err(refused) => return error(id, -32602, &refused.to_string()),
    };
    let username = params["username"].as_str();
    let private = &mut browser.private_fields;
    match crate::login::fill(&browser.client, &session, origin, username, password, private).await {
        Ok(()) => result(id, json!({"filled": true})),
        Err(refused) => error(id, -32602, &refused.to_string()),
    }
}

/// Grants one local address for the rest of the session. Only the client sends this request.
fn grant(request: &Value, id: Value, browser: &mut Browser) -> Value {
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let granted =
        contract::grant_from_request(&params).map_err(|refused| refused.to_string()).and_then(
            |(host, port)| browser.grant_local(&host, port).map_err(|refused| refused.to_string()),
        );
    match granted {
        Ok(()) => result(id, json!({"granted": true})),
        Err(refused) => error(id, -32602, &refused),
    }
}

async fn write<W: AsyncWrite + Unpin>(output: &mut W, message: &Value) -> io::Result<()> {
    let mut bytes = message.to_string().into_bytes();
    bytes.push(b'\n');
    output.write_all(&bytes).await?;
    output.flush().await
}

fn result(id: Value, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": value})
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

#[cfg(test)]
mod lost_tests {
    use super::*;

    #[test]
    fn a_broken_pipe_to_the_browser_counts_as_a_lost_browser() {
        // A write to a browser that died fails with a pipe error, not with a closed connection: the
        // call must still be answered as lost, so that the browser is started again.
        let broken = BrowserError::Cdp(CdpError::Io(io::Error::from(io::ErrorKind::BrokenPipe)));
        assert!(connection_lost(&broken));
        let timed_out = BrowserError::Cdp(CdpError::Timeout {
            method: "Page.navigate".to_owned(),
            limit: Duration::from_secs(60),
        });
        assert!(!connection_lost(&timed_out));
    }
}
