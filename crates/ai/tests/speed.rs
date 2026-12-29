//! Timed checks of the two hot paths: decoding one streamed token and building a request
//! from a long history. Run with `--nocapture` to see the numbers.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use yukioshi_ai::{Request, compile, protocols};

const DELTAS: usize = 20_000;

fn request(protocol: &str, messages: Vec<Value>) -> Request {
    serde_json::from_value(json!({
        "model": {
            "id": "made-up-model",
            "provider": "made-up",
            "api": "test",
            "protocol": protocol,
            "baseURL": "http://127.0.0.1:1/v1"
        },
        "messages": messages
    }))
    .expect("request loads")
}

/// One frame carrying the text `token`, and the frames that open the block it belongs to.
fn frames(protocol: &str) -> (Vec<String>, String) {
    let (opening, delta) = match protocol {
        "anthropic-messages" => (
            vec![json!({"type": "content_block_start", "index": 0,
                        "content_block": {"type": "text", "text": ""}})],
            json!({"type": "content_block_delta", "index": 0,
                   "delta": {"type": "text_delta", "text": "token "}}),
        ),
        "openai-chat" => {
            (vec![], json!({"choices": [{"index": 0, "delta": {"content": "token "}}]}))
        }
        "openai-responses" => (
            vec![json!({"type": "response.output_item.added", "output_index": 0,
                        "item": {"type": "message", "id": "msg_1", "role": "assistant", "content": []}})],
            json!({"type": "response.output_text.delta", "item_id": "msg_1", "delta": "token "}),
        ),
        _ => (
            vec![],
            json!({"candidates": [{"content": {"role": "model", "parts": [{"text": "token "}]}}]}),
        ),
    };
    (opening.iter().map(Value::to_string).collect(), delta.to_string())
}

#[test]
fn decoding_is_linear_in_tokens() {
    for protocol in ["anthropic-messages", "openai-chat", "openai-responses", "gemini"] {
        let wire = protocols::for_id(protocol).expect("known protocol");
        let mut decoder = wire.decoder(&request(protocol, Vec::new()));
        let (opening, delta) = frames(protocol);
        let mut events = Vec::new();
        for frame in &opening {
            decoder.push(frame, &mut events).expect("opening frame");
        }
        let start = Instant::now();
        for _ in 0..DELTAS {
            decoder.push(&delta, &mut events).expect("delta frame");
        }
        let took = start.elapsed();
        println!("{protocol}: {DELTAS} deltas in {took:?}");
        assert!(events.len() >= DELTAS, "{protocol}: only {} events", events.len());
        // Far above the real figure; only a quadratic decoder reaches it.
        assert!(took < Duration::from_secs(10), "{protocol} took {took:?}");
    }
}

#[test]
fn building_a_long_history_is_fast() {
    let text = "x".repeat(10_000);
    let messages: Vec<Value> = (0..400)
        .map(|index| {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            json!({"role": role, "content": [{"type": "text", "text": text}]})
        })
        .collect();
    for protocol in ["anthropic-messages", "openai-chat", "openai-responses", "gemini"] {
        let wire = protocols::for_id(protocol).expect("known protocol");
        let input = request(protocol, messages.clone());
        let start = Instant::now();
        let compiled = compile(wire, input).expect("compiles");
        let built = start.elapsed();
        let bytes = compiled.body.to_string().len();
        println!(
            "{protocol}: {bytes} byte body built in {built:?}, encoded in {:?}",
            start.elapsed() - built
        );
        assert!(start.elapsed() < Duration::from_secs(5), "{protocol} is slow");
    }
}
