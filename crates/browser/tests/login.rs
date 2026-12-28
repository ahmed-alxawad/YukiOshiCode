//! The client's sign-in request (`yukioshi/login`) against local pages. The password is a fake one and
//! the browser is a real headless one; the pages come from `support::TestServer` on 127.0.0.1, and the
//! frame of another origin is a data: frame (an opaque origin).
mod support;

use std::path::Path;

use serde_json::{Value, json};
use support::TestServer;
use yukioshi_agent_browser::mcp;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

/// A fake password, 14 characters. It must never show in an answer.
const PASSWORD: &str = "fake-pass-7731";
/// A fake username. It must never show in an answer or in an outline.
const USERNAME: &str = "fake.user@example.test";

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

async fn call(browser: &mut Browser, name: &str, args: Value) -> String {
    tools::run(browser, name, &args).await.unwrap_or_else(|error| panic!("{name} failed: {error}"))
}

/// Sends the client's request and returns the reply to it.
async fn login(browser: &mut Browser, origin: &str, password: &str) -> Value {
    login_with(browser, origin, None, password).await
}

async fn login_with(
    browser: &mut Browser,
    origin: &str,
    username: Option<&str>,
    password: &str,
) -> Value {
    let mut params = json!({ "origin": origin, "password": password });
    if let Some(name) = username {
        params["username"] = json!(name);
    }
    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "yukioshi/login",
        "params": params,
    });
    let mut output = Vec::new();
    let input = format!("{request}\n");
    mcp::serve(input.as_bytes(), &mut output, browser).await.expect("the server answers");
    let text = String::from_utf8(output).expect("the answer is text");
    let line = text.lines().find(|line| line.contains("\"id\":9")).expect("a reply to the request");
    serde_json::from_str(line).expect("the reply is JSON")
}

/// Runs in the default build only: the product answers "switched off" and types nothing.
#[cfg(not(feature = "sign-in-test-only"))]
#[tokio::test]
async fn the_default_build_answers_switched_off() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login") })).await;

    let origin = format!("http://127.0.0.1:{}", server.port);
    let reply = login_with(&mut browser, &origin, Some(USERNAME), PASSWORD).await;
    assert!(
        reply["error"]["message"].as_str().unwrap_or_default().contains("switched off"),
        "{reply}"
    );
    assert!(!reply.to_string().contains(PASSWORD) && !reply.to_string().contains(USERNAME));
    let read = call(&mut browser, "read", json!({})).await;
    assert!(!read.contains("typed 14"), "nothing was typed:\n{read}");
}

#[tokio::test]
#[cfg_attr(
    not(feature = "sign-in-test-only"),
    ignore = "needs the test-only build: cargo test --features sign-in-test-only"
)]
async fn fills_the_one_password_field_of_the_saved_origin() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login") })).await;

    let origin = format!("http://127.0.0.1:{}", server.port);
    let reply = login(&mut browser, &origin, PASSWORD).await;
    assert_eq!(reply["result"]["filled"], json!(true), "the sign-in is filled: {reply}");
    assert!(!reply.to_string().contains(PASSWORD), "the reply never shows the password");

    let read = call(&mut browser, "read", json!({})).await;
    assert!(read.contains("typed 14"), "the field got the 14 typed characters:\n{read}");
}

/// The username goes into the username field of the same form, and its value never shows afterwards.
/// Without the private mark of the field (`Browser::private_fields`), the read below shows the username.
#[tokio::test]
#[cfg_attr(
    not(feature = "sign-in-test-only"),
    ignore = "needs the test-only build: cargo test --features sign-in-test-only"
)]
async fn fills_the_username_and_the_password_and_the_username_never_shows() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login") })).await;

    let origin = format!("http://127.0.0.1:{}", server.port);
    let reply = login_with(&mut browser, &origin, Some(USERNAME), PASSWORD).await;
    assert_eq!(reply["result"]["filled"], json!(true), "the sign-in is filled: {reply}");
    assert!(!reply.to_string().contains(USERNAME), "the reply never shows the username");

    let read = call(&mut browser, "read", json!({})).await;
    assert!(read.contains("typed 14"), "the password field got its 14 characters:\n{read}");
    assert!(!read.contains(USERNAME), "the username is private in every outline:\n{read}");
    let later = call(&mut browser, "read", json!({})).await;
    assert!(!later.contains(USERNAME), "a later outline does not show it:\n{later}");
}

/// A form with no username field gets no typing at all, not even the password.
#[tokio::test]
#[cfg_attr(
    not(feature = "sign-in-test-only"),
    ignore = "needs the test-only build: cargo test --features sign-in-test-only"
)]
async fn a_username_without_a_username_field_in_the_form_types_nothing() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login-frame") })).await;

    let origin = format!("http://127.0.0.1:{}", server.port);
    let reply = login_with(&mut browser, &origin, Some(USERNAME), PASSWORD).await;
    assert!(reply["error"].is_object(), "refused: {reply}");
    assert!(!reply.to_string().contains(USERNAME) && !reply.to_string().contains(PASSWORD));
    let read = call(&mut browser, "read", json!({})).await;
    assert!(!read.contains("typed 14"), "nothing was typed:\n{read}");
}

#[tokio::test]
#[cfg_attr(
    not(feature = "sign-in-test-only"),
    ignore = "needs the test-only build: cargo test --features sign-in-test-only"
)]
async fn a_frame_of_another_origin_is_never_filled() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login-cross") })).await;

    // The only password field is in a data: frame (another origin); the saved origin is 127.0.0.1.
    let origin = format!("http://127.0.0.1:{}", server.port);
    let reply = login(&mut browser, &origin, PASSWORD).await;
    assert!(reply["error"].is_object(), "no field of this origin: refused: {reply}");
    assert!(!reply.to_string().contains(PASSWORD), "the refusal never shows the password");

    let read = call(&mut browser, "read", json!({})).await;
    assert!(!read.contains("typed 14"), "the other frame was not typed into:\n{read}");
}

#[tokio::test]
async fn the_sign_in_is_not_a_tool_the_model_can_call() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/login") })).await;

    let request = json!({
        "jsonrpc": "2.0",
        "id": 9,
        "method": "tools/call",
        "params": { "name": "yukioshi/login", "arguments": { "origin": "http://127.0.0.1", "password": PASSWORD } },
    });
    let mut output = Vec::new();
    let input = format!("{request}\n");
    mcp::serve(input.as_bytes(), &mut output, &mut browser).await.expect("the server answers");
    let text = String::from_utf8(output).expect("the answer is text");
    assert!(text.contains("no tool"), "a tool call with the name is refused: {text}");
    assert!(!text.contains(PASSWORD));
    let read = call(&mut browser, "read", json!({})).await;
    assert!(!read.contains("typed 14"), "nothing was typed:\n{read}");
}
