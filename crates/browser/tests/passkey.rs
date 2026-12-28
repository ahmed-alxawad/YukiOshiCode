//! A page that asks for a passkey is refused at once, with the reason, by a real headless browser.
//! The pages come from `support::TestServer`, on 127.0.0.1 only.

mod support;

use serde_json::json;
use support::TestServer;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_request_is_refused_at_once_with_the_reason() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf())
        .expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Default::default(),
    };
    let mut browser = Browser::start(&supervisor, state.path(), options)
        .await
        .expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    tools::run(&mut browser, "open", &json!({ "url": server.url("/passkey") }))
        .await
        .expect("the page opens");
    let answer = tools::run(
        &mut browser,
        "wait",
        &json!({ "text": "refused by the browser control", "seconds": 5 }),
    )
    .await
    .expect("the wait runs");
    assert!(answer.contains("text is on the page"), "{answer}");
}
