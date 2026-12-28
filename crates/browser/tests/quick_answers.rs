//! The time that a click without navigation and a typed text take, against a real headless browser.
//! This test has a test binary of its own: cargo runs the test binaries one after another, so no
//! other test starts a browser while the times are taken (inside session.rs, about twenty tests
//! run at once and a type took 410 ms there, against 65 to 90 ms alone).

mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::TestServer;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

/// Starts a headless browser under a new state folder. The supervisor is returned too: it must
/// live as long as the browser does.
async fn start(state: &Path) -> (Supervisor, Browser) {
    let supervisor =
        Supervisor::start_for_pipes(state.to_path_buf()).expect("the state folder is usable");
    // Public addresses are off: the browser's own background requests would reach other servers.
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

/// Runs one tool and reports how long it took and how big the answer was.
async fn call(browser: &mut Browser, name: &str, args: Value) -> String {
    let started = Instant::now();
    let text = tools::run(browser, name, &args)
        .await
        .unwrap_or_else(|error| panic!("{name} failed: {error}"));
    eprintln!("{name}: {:?}, answer {} bytes", started.elapsed(), text.len());
    text
}

/// The number of the element on the line that contains `needle`, as the outline writes it.
fn element(text: &str, needle: &str) -> u64 {
    let line = text
        .lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?} in:\n{text}"));
    let digits: String = line
        .split("@e")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or_else(|_| panic!("no element number on {line:?}"))
}

/// A click that does not navigate and a typed text must answer quickly. The time is printed so
/// that the runs before and after a change can be compared.
#[tokio::test]
async fn click_and_type_without_navigation_answer_quickly() {
    let state = tempfile::tempdir().expect("temp folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    let toggle = call(&mut browser, "open", json!({ "url": server.url("/toggle") })).await;
    let button = element(&toggle, "button \"Press\"");
    let started = Instant::now();
    let clicked = call(&mut browser, "click", json!({ "ref": button })).await;
    let click_time = started.elapsed();
    assert!(clicked.contains("Pressed"), "the click changes the text:\n{clicked}");

    let form = call(&mut browser, "open", json!({ "url": server.url("/form") })).await;
    let name = element(&form, "textbox \"Name\"");
    let started = Instant::now();
    let typed = call(&mut browser, "type", json!({ "ref": name, "text": "Ada" })).await;
    let type_time = started.elapsed();
    assert!(typed.contains("\"Ada\""), "the typed text shows:\n{typed}");

    eprintln!("click without navigation: {click_time:?}; type without navigation: {type_time:?}");
    let limit = Duration::from_millis(350);
    assert!(click_time < limit, "a click took {click_time:?}");
    assert!(type_time < limit, "a type took {type_time:?}");
}
