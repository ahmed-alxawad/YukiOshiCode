//! Reading a large page with the browser tools: the size of each answer and the time of each
//! step, and the scoped reads (`scope`, `offset`). The pages come from `support::TestServer`.

mod support;

use std::path::Path;
use std::time::Instant;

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

/// The number of the first outline line that contains `needle`, as the `@eN` reference.
fn ref_of(outline: &str, needle: &str) -> u64 {
    let line =
        outline.lines().find(|line| line.contains(needle)).expect("the line is in the outline");
    let after = line.split("@e").nth(1).expect("the line has a reference");
    after.split_whitespace().next().unwrap_or_default().parse().expect("a number")
}

/// Prints one measured step: bytes of the answer, estimated tokens (bytes / 4), milliseconds.
fn report(step: &str, answer: &str, started: Instant) {
    println!(
        "MEASURE | {step} | {} bytes | ~{} tokens | {} ms",
        answer.len(),
        answer.len() / 4,
        started.elapsed().as_millis()
    );
    // MEASURE_SHOW=1 prints the answer itself, to see what the model reads.
    if std::env::var_os("MEASURE_SHOW").is_some() {
        println!("{answer}\n----");
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "measurement: run with --ignored --nocapture"]
async fn measure_reading_a_large_page() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    let started = Instant::now();
    let answer = call(&mut browser, "open", json!({ "url": server.url("/measure") })).await;
    report("open /measure (4000 chars)", &answer, started);

    let started = Instant::now();
    let answer = call(&mut browser, "read", json!({})).await;
    report("read default", &answer, started);

    let started = Instant::now();
    let outline = call(&mut browser, "read", json!({ "max_chars": 20000 })).await;
    report("read max_chars 20000", &outline, started);

    let toggle = ref_of(&outline, "button \"Toggle heading\"");
    let started = Instant::now();
    let answer = call(&mut browser, "click", json!({ "ref": toggle })).await;
    report("click toggle (same page)", &answer, started);

    let note = ref_of(&outline, "\"Note\"");
    let started = Instant::now();
    let answer = call(&mut browser, "type", json!({ "ref": note, "text": "hello" })).await;
    report("type into Note", &answer, started);

    let started = Instant::now();
    let answer = call(&mut browser, "scroll", json!({ "direction": "down" })).await;
    report("scroll down", &answer, started);

    let next = ref_of(&outline, "\"Go next\"");
    let started = Instant::now();
    let answer = call(&mut browser, "click", json!({ "ref": next })).await;
    report("click Go next (navigates)", &answer, started);

    let started = Instant::now();
    let answer = call(&mut browser, "open", json!({ "url": server.url("/big") })).await;
    report("open /big (400 paragraphs)", &answer, started);
}

/// The outline lines of an answer: the element lines, which start with a reference.
fn element_lines(answer: &str) -> Vec<String> {
    answer.lines().filter(|line| line.trim_start().starts_with("@e")).map(str::to_owned).collect()
}

/// The offset that a cut answer names: "read with offset N".
fn offset_named(answer: &str) -> usize {
    let rest = answer.split("read with offset ").nth(1).expect("the cut answer names an offset");
    rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse().expect("a number")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scope_reads_one_landmark_or_element_only() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/measure") })).await;
    let outline = call(&mut browser, "read", json!({ "max_chars": 20000 })).await;

    let form = call(&mut browser, "read", json!({ "scope": "form", "max_chars": 20000 })).await;
    assert!(form.contains("scope form"), "{form}");
    assert!(form.contains("textbox \"Note\""), "{form}");
    assert!(!form.contains("Section link 5"), "{form}");
    assert!(!form.contains("Paragraph 3."), "{form}");

    let note = ref_of(&outline, "textbox \"Note\"");
    let one = call(&mut browser, "read", json!({ "scope": format!("@e{note}") })).await;
    assert!(one.contains("textbox \"Note\""), "{one}");
    assert!(element_lines(&one).len() == 1, "{one}");

    let navigation =
        call(&mut browser, "read", json!({ "scope": "navigation", "max_chars": 20000 })).await;
    assert!(navigation.contains("Section link 399"), "{navigation}");

    let refused = tools::run(&mut browser, "read", &json!({ "scope": "sidebar" })).await;
    assert!(refused.is_err_and(|error| error.to_string().contains("scope must be")));
    let missing = tools::run(&mut browser, "read", &json!({ "scope": 99_999_999 })).await;
    assert!(missing.is_err_and(|error| error.to_string().contains("not in the outline")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_read_folds_the_navigation_and_says_how_to_open_it() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    let answer = call(&mut browser, "open", json!({ "url": server.url("/measure") })).await;
    assert!(answer.contains("lines folded: read with scope @e"), "{answer}");
    assert!(!answer.contains("Section link 1\""), "{answer}");
    assert!(answer.contains("textbox \"Note\""), "{answer}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_read_continues_at_the_offset_it_names() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");
    call(&mut browser, "open", json!({ "url": server.url("/big") })).await;

    let whole = element_lines(&call(&mut browser, "read", json!({ "max_chars": 20000 })).await);
    let first = call(&mut browser, "read", json!({ "max_chars": 1000 })).await;
    let offset = offset_named(&first);
    let second = call(&mut browser, "read", json!({ "max_chars": 1000, "offset": offset })).await;
    let (first, second) = (element_lines(&first), element_lines(&second));
    assert!(!second.is_empty(), "the next part has lines");
    let joined: Vec<String> = first.iter().chain(second.iter()).cloned().collect();
    assert_eq!(
        joined,
        whole[..joined.len()],
        "the two parts are the start of the whole outline, in order"
    );
}
