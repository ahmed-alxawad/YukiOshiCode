//! JSON-RPC 2.0 messages: reading requests and building answers.

use serde_json::{Map, Value, json};
use yukioshi_agent_protocol::{PROTOCOL_VERSION, RpcError};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const UNSUPPORTED_PROTOCOL: i64 = -32010;
pub const TOO_MANY_CALLS: i64 = -32011;
pub const STOPPING: i64 = -32012;
pub const TOO_MANY_CLIENTS: i64 = -32013;

/// What one line from a client means.
#[derive(Debug)]
pub enum Incoming {
    /// A call. Without an id it is a notification and gets no answer.
    Call { id: Option<Value>, method: String, params: Value },
    /// Something that is answered at once, such as broken JSON.
    Answer(Value),
    /// Answer this, then close the connection. The line is too long to skip past.
    Fatal(Value),
}

pub fn parse(line: &[u8]) -> Incoming {
    let message: Value = match serde_json::from_slice(line) {
        Ok(message) => message,
        Err(error) => {
            let text = format!("the line is not valid JSON: {error}");
            return Incoming::Answer(error_message(&Value::Null, RpcError::new(PARSE_ERROR, text)));
        }
    };
    if message.is_array() {
        return invalid(&Value::Null, "batches are not supported: send one call per line");
    }
    let id = message.get("id").cloned();
    if message.get("jsonrpc") != Some(&json!("2.0")) {
        return invalid(&id_or_null(&id), "the message must say \"jsonrpc\": \"2.0\"");
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return invalid(&id_or_null(&id), "the message needs a \"method\" text");
    };
    if id.as_ref().is_some_and(|id| !(id.is_string() || id.is_number() || id.is_null())) {
        return invalid(&Value::Null, "the \"id\" must be a text, a number or null");
    }
    Incoming::Call {
        id,
        method: method.to_owned(),
        params: message.get("params").cloned().unwrap_or(Value::Null),
    }
}

fn id_or_null(id: &Option<Value>) -> Value {
    match id {
        Some(id) if id.is_string() || id.is_number() => id.clone(),
        _ => Value::Null,
    }
}

fn invalid(id: &Value, text: &str) -> Incoming {
    Incoming::Answer(error_message(id, RpcError::new(INVALID_REQUEST, text)))
}

pub fn result(id: &Value, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": value})
}

pub fn error(id: &Value, error: RpcError) -> Value {
    error_message(id, error)
}

fn error_message(id: &Value, error: RpcError) -> Value {
    let mut body = json!({"code": error.code, "message": error.message});
    if let Some(data) = error.data {
        body["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": body})
}

/// One item of a stream, sent as a notification. `id` names the call that asked for the stream,
/// so that two streams on one connection stay apart.
pub fn event(id: &Value, value: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "event", "params": {"id": id, "value": value}})
}

/// The key of a stream item that is sent as a notification with the method it names, the rest of
/// the item as its params.
pub const NOTIFY: &str = "$notify";

pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

/// The last notification of a stream: no more items follow.
pub fn stream_end(id: &Value) -> Value {
    json!({"jsonrpc": "2.0", "method": "event", "params": {"id": id, "end": true}})
}

/// Adds the facts a backend tells in its answer to `hello`. The protocol version is never replaced.
pub fn with_extras(mut answer: Value, extras: Map<String, Value>) -> Value {
    if let Some(answer) = answer.as_object_mut() {
        for (key, value) in extras {
            answer.entry(key).or_insert(value);
        }
    }
    answer
}

/// Reads the version a client asks for in `hello`.
pub fn check_hello(params: &Value) -> Result<Value, RpcError> {
    let Some(asked) = params.get("protocol_version").and_then(Value::as_u64) else {
        return Err(RpcError::new(
            RpcError::INVALID_PARAMS,
            "hello needs \"protocol_version\": a number",
        ));
    };
    if asked != u64::from(PROTOCOL_VERSION) {
        return Err(RpcError {
            code: UNSUPPORTED_PROTOCOL,
            message: format!(
                "protocol version {asked} is not supported: this backend speaks version {PROTOCOL_VERSION}; update the client or the backend"
            ),
            data: Some(json!({"expected": PROTOCOL_VERSION, "got": asked})),
        });
    }
    Ok(json!({"protocol_version": PROTOCOL_VERSION}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The facts of a backend are added to the answer to `hello`, and never replace the protocol version.
    #[test]
    fn extras_are_added_and_the_protocol_version_is_kept() {
        let answer = json!({"protocol_version": PROTOCOL_VERSION});
        let extras = json!({"protocol_version": 99, "max_running": 2});
        let merged = with_extras(answer, extras.as_object().unwrap().clone());
        assert_eq!(merged["protocol_version"], json!(PROTOCOL_VERSION));
        assert_eq!(merged["max_running"], json!(2));
    }
}
