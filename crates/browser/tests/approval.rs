//! The client's approval of typing into a password field, and the grant and effect requests, over
//! the MCP server with a real headless browser. The model writes tool arguments only; the approval
//! comes in the request's `_meta`, which only the client writes.

// This test does not read every helper of the shared support module.
#[allow(dead_code)]
mod support;

use serde_json::{Value, json};
use support::TestServer;
use yukioshi_agent_browser::mcp;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

/// Sends requests over the MCP server and returns the answers by line, in order.
async fn exchange(browser: &mut Browser, requests: &[Value]) -> Vec<Value> {
    let input: String = requests.iter().map(|request| format!("{request}\n")).collect();
    let mut output: Vec<u8> = Vec::new();
    mcp::serve(input.as_bytes(), &mut output, browser).await.expect("the server answers");
    String::from_utf8(output)
        .expect("answers are text")
        .lines()
        .map(|line| serde_json::from_str(line).expect("each answer is JSON"))
        .collect()
}

fn call(id: u64, name: &str, arguments: Value, meta: Option<Value>) -> Value {
    let mut params = json!({"name": name, "arguments": arguments});
    if let Some(meta) = meta {
        params["_meta"] = meta;
    }
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": params})
}

#[tokio::test(flavor = "multi_thread")]
async fn typing_into_a_password_needs_the_clients_approval() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-approval-{}", std::process::id()));
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let mut browser =
        Browser::start(&supervisor, &state, options).await.expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test server is granted");
    let opened = tools::run(&mut browser, "open", &json!({"url": server.url("/form")}))
        .await
        .expect("the form opens");
    let line = opened
        .lines()
        .find(|line| line.contains("textbox \"Password\""))
        .expect("a password field");
    let password =
        line.split("@e").nth(1).expect("an element number").split_whitespace().next().unwrap();
    let password: u64 = password.parse().expect("a number");

    let answers = exchange(
        &mut browser,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "yukioshi/effect",
                "params": {"name": "type", "arguments": {"ref": password, "text": "x"}}}),
            call(2, "type", json!({"ref": password, "text": "hunter2"}), None),
            call(
                3,
                "type",
                json!({"ref": password, "text": "hunter2"}),
                Some(json!({"yukioshi/approved": true})),
            ),
            call(4, "type", json!({"ref": password, "text": "hunter2", "approved": true}), None),
            call(5, "yukioshi/grant", json!({}), None),
            json!({"jsonrpc": "2.0", "id": 6, "method": "yukioshi/grant",
                "params": {"host": "127.0.0.1", "port": server.port}}),
            json!({"jsonrpc": "2.0", "id": 7, "method": "yukioshi/effect",
                "params": {"name": "yukioshi/grant", "arguments": {}}}),
        ],
    )
    .await;
    browser.close().await.expect("the browser closes");

    let effect = &answers[0]["result"];
    assert_eq!(effect["ask"], json!(true), "a password field asks: {effect}");
    assert_eq!(answers[1]["result"]["isError"], json!(true), "typing without approval is refused");
    assert!(
        answers[1]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("asks the user first")
    );
    assert!(answers[2]["result"].get("isError").is_none(), "approved typing runs: {}", answers[2]);
    assert_eq!(
        answers[3]["result"]["isError"],
        json!(true),
        "the model cannot approve in an argument"
    );
    assert_eq!(answers[4]["error"]["code"], json!(-32602), "a grant is not a tool");
    assert_eq!(answers[5]["result"]["granted"], json!(true));
    assert!(answers[6]["error"].is_object(), "the grant request is not an effect of a tool");
    let _ = std::fs::remove_dir_all(&state);
}

/// The page moves the focus from a plain field to a password field after the field was checked:
/// the text must not be typed, since the element that gets it is not the one that was checked.
#[tokio::test(flavor = "multi_thread")]
async fn a_focus_moved_to_a_password_field_gets_no_text() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-focus-{}", std::process::id()));
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let mut browser =
        Browser::start(&supervisor, &state, options).await.expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test server is granted");
    let opened = tools::run(&mut browser, "open", &json!({"url": server.url("/focus-trap")}))
        .await
        .expect("the page opens");
    let line =
        opened.lines().find(|line| line.contains("textbox \"Notes\"")).expect("a notes field");
    let notes: u64 = line
        .split("@e")
        .nth(1)
        .expect("an element number")
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .expect("a number");

    let answers =
        exchange(&mut browser, &[call(1, "type", json!({"ref": notes, "text": "hunter2"}), None)])
            .await;
    browser.close().await.expect("the browser closes");
    assert_eq!(answers[0]["result"]["isError"], json!(true), "the text was typed: {}", answers[0]);
    assert!(
        answers[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("did not keep the focus"),
        "{}",
        answers[0]
    );
    let _ = std::fs::remove_dir_all(&state);
}

/// A click asks the user, so the server refuses it without the client's approval in `_meta`.
#[tokio::test(flavor = "multi_thread")]
async fn a_click_needs_the_clients_approval() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-click-{}", std::process::id()));
    let supervisor =
        Supervisor::start_for_pipes(state.clone()).expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let mut browser =
        Browser::start(&supervisor, &state, options).await.expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test server is granted");
    let opened = tools::run(&mut browser, "open", &json!({"url": server.url("/form")}))
        .await
        .expect("the form opens");
    let line = opened
        .lines()
        .find(|line| line.contains("textbox \"Password\""))
        .expect("a password field");
    let field: u64 = line
        .split("@e")
        .nth(1)
        .expect("an element number")
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .expect("a number");

    let answers = exchange(&mut browser, &[call(1, "click", json!({"ref": field}), None)]).await;
    assert_eq!(
        answers[0]["result"]["isError"],
        json!(true),
        "the click ran unapproved: {}",
        answers[0]
    );
    let _ = std::fs::remove_dir_all(&state);
}
