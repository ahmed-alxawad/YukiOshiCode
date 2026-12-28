//! An approved click, press, select or check acts only on the page and the element that the
//! client's question (`yukioshi/effect`) saw. When either changed in between, nothing is done, the
//! answer says so and carries the new outline. Real headless browser, MCP server, one test each.

// This test does not read every helper of the shared support module.
#[allow(dead_code)]
mod support;

use std::time::Duration;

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

/// The text of a tool answer, or the error text.
fn text_of(answer: &Value) -> String {
    answer["result"]["content"][0]["text"]
        .as_str()
        .or_else(|| answer["error"]["message"].as_str())
        .unwrap_or_default()
        .to_owned()
}

/// The element number on the outline line that contains `needle`.
fn element(outline: &str, needle: &str) -> u64 {
    let line = outline
        .lines()
        .find(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line with {needle:?} in:\n{outline}"));
    let digits: String = line
        .split("@e")
        .nth(1)
        .unwrap_or_default()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().unwrap_or_else(|_| panic!("no element number on {line:?}"))
}

/// Opens the changing page of `case` and returns the browser and the outline of the page.
async fn open_case(
    state: &std::path::Path,
    server: &TestServer,
    case: &str,
) -> (Supervisor, Browser, String) {
    let supervisor =
        Supervisor::start_for_pipes(state.to_path_buf()).expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let mut browser =
        Browser::start(&supervisor, state, options).await.expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test server is granted");
    let opened =
        tools::run(&mut browser, "open", &json!({"url": server.url(&format!("/changing/{case}"))}))
            .await
            .expect("the page opens");
    (supervisor, browser, opened)
}

/// Asks the question about a call, releases the page's change once the question is answered, waits
/// for the change, then sends the call approved, as the client does after the user's yes. The
/// change comes only after the question: a page that changed first would make the question see the
/// new element, and the approved call would then act on it. Returns the answer text.
async fn ask_then_approved_call(
    server: &TestServer,
    browser: &mut Browser,
    name: &str,
    arguments: Value,
) -> String {
    let question = json!({"jsonrpc": "2.0", "id": 1, "method": "yukioshi/effect",
        "params": {"name": name, "arguments": arguments}});
    let asked = exchange(browser, &[question]).await;
    assert_eq!(asked[0]["result"]["ask"], json!(true), "the call does not ask: {}", asked[0]);
    server.release();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": name, "arguments": arguments, "_meta": {"yukioshi/approved": true}}});
    let answered = exchange(browser, &[call]).await;
    text_of(&answered[0])
}

/// Asserts that nothing was done and that the answer carries the new outline.
fn assert_nothing_done(answer: &str, title_not_to_show: &str) {
    assert!(answer.contains("nothing was done"), "the answer does not say so: {answer}");
    assert!(answer.contains("tab "), "the answer has no new outline: {answer}");
    assert!(
        !answer.contains(title_not_to_show),
        "the action was done after all ({title_not_to_show}): {answer}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_name_changed_does_nothing() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-changes-name-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "name").await;
    let reference = element(&opened, "button \"Send\"");
    let answer =
        ask_then_approved_call(&server, &mut browser, "click", json!({"ref": reference})).await;
    assert_nothing_done(&answer, "CLICKED");
    assert!(answer.contains("Delete account"), "the new name is not in the outline: {answer}");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_element_was_replaced_does_nothing() {
    let server = TestServer::start().await;
    let state =
        std::env::temp_dir().join(format!("yukioshi-changes-replace-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "replace").await;
    let reference = element(&opened, "button \"Send\"");
    let answer =
        ask_then_approved_call(&server, &mut browser, "click", json!({"ref": reference})).await;
    assert_nothing_done(&answer, "CLICKED");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_form_action_changed_does_nothing() {
    let server = TestServer::start().await;
    let state =
        std::env::temp_dir().join(format!("yukioshi-changes-action-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "action").await;
    let reference = element(&opened, "button \"Send\"");
    let answer =
        ask_then_approved_call(&server, &mut browser, "click", json!({"ref": reference})).await;
    assert_nothing_done(&answer, "SUBMITTED");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_after_the_page_navigated_does_nothing() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-changes-nav-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "navigate").await;
    let reference = element(&opened, "button \"Send\"");
    let answer =
        ask_then_approved_call(&server, &mut browser, "click", json!({"ref": reference})).await;
    assert_nothing_done(&answer, "CLICKED");
    assert!(answer.contains("Second page"), "the new page is not in the outline: {answer}");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_press_after_the_focus_moved_does_nothing() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-changes-focus-{}", std::process::id()));
    let (_supervisor, mut browser, _opened) = open_case(&state, &server, "focus").await;
    let answer =
        ask_then_approved_call(&server, &mut browser, "press", json!({"key": "Enter"})).await;
    assert_nothing_done(&answer, "PRESSED");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_select_after_its_name_changed_does_nothing() {
    let server = TestServer::start().await;
    let state =
        std::env::temp_dir().join(format!("yukioshi-changes-select-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "select").await;
    let reference = element(&opened, "combobox \"Pick\"");
    let answer = ask_then_approved_call(
        &server,
        &mut browser,
        "select",
        json!({"ref": reference, "value": "two"}),
    )
    .await;
    assert_nothing_done(&answer, "CLICKED");
    browser.close().await.expect("the browser ends");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_after_its_name_changed_does_nothing() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-changes-check-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "check").await;
    let reference = element(&opened, "checkbox \"Agree\"");
    let answer = ask_then_approved_call(
        &server,
        &mut browser,
        "check",
        json!({"ref": reference, "on": true}),
    )
    .await;
    assert_nothing_done(&answer, "CLICKED");
    browser.close().await.expect("the browser ends");
}

/// The control: nothing changed, so the approved click is done.
#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_page_and_element_are_acted_on_after_the_question() {
    let server = TestServer::start().await;
    let state = std::env::temp_dir().join(format!("yukioshi-changes-plain-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "plain").await;
    let reference = element(&opened, "button \"Send\"");
    let question = json!({"jsonrpc": "2.0", "id": 1, "method": "yukioshi/effect",
        "params": {"name": "click", "arguments": {"ref": reference}}});
    exchange(&mut browser, &[question]).await;
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "click", "arguments": {"ref": reference},
            "_meta": {"yukioshi/approved": true}}});
    let answered = exchange(&mut browser, &[call]).await;
    assert!(!text_of(&answered[0]).contains("nothing was done"), "{}", text_of(&answered[0]));
    let title = tools::run(&mut browser, "read", &json!({})).await.expect("the page reads");
    assert!(title.contains("CLICKED"), "the approved click was not done: {title}");
    browser.close().await.expect("the browser ends");
}

/// An approved call that nobody asked about is refused: there is no question to check it by.
#[tokio::test(flavor = "multi_thread")]
async fn an_approved_click_without_a_question_is_refused() {
    let server = TestServer::start().await;
    let state =
        std::env::temp_dir().join(format!("yukioshi-changes-noquestion-{}", std::process::id()));
    let (_supervisor, mut browser, opened) = open_case(&state, &server, "plain").await;
    let reference = element(&opened, "button \"Send\"");
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "click", "arguments": {"ref": reference},
            "_meta": {"yukioshi/approved": true}}});
    let answered = exchange(&mut browser, &[call]).await;
    assert_eq!(answered[0]["result"]["isError"], json!(true), "{}", answered[0]);
    assert!(text_of(&answered[0]).contains("without a question"), "{}", text_of(&answered[0]));
    let title = tools::run(&mut browser, "read", &json!({})).await.expect("the page reads");
    assert!(!title.contains("CLICKED"), "the unasked click was done: {title}");
    browser.close().await.expect("the browser ends");
}
