//! The time zone, language and window size given at start reach the page's own scripts, by a real
//! headless browser. A bad value is refused before any browser starts.

mod support;

use serde_json::json;
use support::TestServer;
use yukioshi_agent_browser::contract::Environment;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

#[tokio::test(flavor = "multi_thread")]
async fn the_page_sees_the_time_zone_language_and_window_given_at_start() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf())
        .expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Environment {
            time_zone: Some("Europe/Berlin".to_owned()),
            language: Some("de-DE".to_owned()),
            width: 1024,
            height: 768,
        },
    };
    let mut browser = Browser::start(&supervisor, state.path(), options)
        .await
        .expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    tools::run(&mut browser, "open", &json!({ "url": server.url("/environment") }))
        .await
        .expect("the page opens");
    let answer = tools::run(
        &mut browser,
        "wait",
        &json!({ "text": "zone=Europe/Berlin language=de-DE width=1024", "seconds": 5 }),
    )
    .await
    .expect("the wait runs");
    assert!(answer.contains("text is on the page"), "{answer}");
}

/// A frame of a granted page gets the user's time zone and language too: the frame reports them to
/// its parent. (A frame of another host is not loaded unless that host is granted to the page, so it
/// is not tested here.)
#[tokio::test(flavor = "multi_thread")]
async fn a_frame_sees_the_time_zone_and_language_given_at_start() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let server = TestServer::start().await;
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf())
        .expect("the state folder is usable");
    let options = Options {
        program: None,
        headless: true,
        public_web: false,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: Environment {
            time_zone: Some("Europe/Berlin".to_owned()),
            language: Some("de-DE".to_owned()),
            width: 1024,
            height: 768,
        },
    };
    let mut browser = Browser::start(&supervisor, state.path(), options)
        .await
        .expect("a headless browser starts");
    browser.grant_local("127.0.0.1", server.port).expect("the test port is granted");

    let opened =
        tools::run(&mut browser, "open", &json!({ "url": server.url("/environment-frames") }))
            .await
            .expect("the page opens");
    let answer = tools::run(
        &mut browser,
        "wait",
        &json!({ "text": "frame zone=Europe/Berlin language=de-DE", "seconds": 5 }),
    )
    .await
    .expect("the wait runs");
    assert!(answer.contains("text is on the page"), "{answer}\n--- open:\n{opened}");
}

#[tokio::test]
async fn a_bad_start_setting_is_refused_before_a_browser_starts() {
    let state = tempfile::tempdir().expect("a temporary folder");
    let supervisor = Supervisor::start_for_pipes(state.path().to_path_buf())
        .expect("the state folder is usable");
    for environment in [
        Environment { time_zone: Some("../etc".to_owned()), ..Environment::default() },
        Environment { language: Some("en US".to_owned()), ..Environment::default() },
        Environment { width: 10, ..Environment::default() },
    ] {
        let options = Options {
            program: Some("/nonexistent/browser".into()),
            headless: true,
            public_web: false,
            max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
            environment,
        };
        let error = match Browser::start(&supervisor, state.path(), options).await {
            Ok(_) => panic!("a bad setting started a browser"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("start setting refused"), "{error}");
    }
}
