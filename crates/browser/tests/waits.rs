//! The `wait` tool against a real headless browser: text, address, load and a delay.
//! The pages come from `support::TestServer`, on 127.0.0.1 only.

mod support;

use std::path::Path;

use serde_json::{Value, json};
use support::TestServer;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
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

async fn call(browser: &mut Browser, name: &str, args: Value) -> String {
    tools::run(browser, name, &args).await.unwrap_or_else(|error| panic!("{name}: {error}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_for_text_address_and_load() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    // The page adds "Ready text" after 400 ms; the wait ends when it shows.
    call(&mut browser, "open", json!({ "url": server.url("/js") })).await;
    let text = call(&mut browser, "wait", json!({ "text": "Ready text" })).await;
    assert!(text.contains("text is on the page"), "{text}");

    // The redirect has landed on /second, so the address matches at once.
    call(&mut browser, "open", json!({ "url": server.url("/redirect") })).await;
    let address = call(&mut browser, "wait", json!({ "address": "/second" })).await;
    assert!(address.contains("address matches"), "{address}");

    let missing =
        call(&mut browser, "wait", json!({ "address": "/nowhere", "seconds": 0.2 })).await;
    assert!(missing.contains("address did not match in time"), "{missing}");

    let loaded = call(&mut browser, "wait", json!({ "load": true })).await;
    assert!(loaded.contains("page is loaded"), "{loaded}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_needs_a_condition_or_seconds() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/") })).await;

    let refused = tools::run(&mut browser, "wait", &json!({})).await;
    let message = refused.expect_err("a wait with nothing to wait for is refused").to_string();
    assert!(message.contains("text, address, load or seconds"), "{message}");

    let empty = tools::run(&mut browser, "wait", &json!({ "address": "" })).await;
    assert!(empty.is_err(), "an empty address is refused");
}
