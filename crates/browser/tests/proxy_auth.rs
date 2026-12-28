//! The browser's proxy asks for a secret that only the browser knows. These tests run a real
//! headless browser (installed Brave, Chrome, Chromium or Edge) with a profile of its own. The
//! pages come from `support::TestServer` on 127.0.0.1.

mod support;

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use support::TestServer;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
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

/// Sends one request to the proxy as a local client would, and returns the status line.
async fn proxy_status(port: u16, authorization: Option<&str>) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.expect("the proxy accepts");
    let auth =
        authorization.map(|value| format!("Proxy-Authorization: {value}\r\n")).unwrap_or_default();
    let request = format!("GET http://127.0.0.1:9/ HTTP/1.1\r\nHost: 127.0.0.1:9\r\n{auth}\r\n");
    stream.write_all(request.as_bytes()).await.expect("request is sent");
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    String::from_utf8_lossy(&answer).lines().next().unwrap_or_default().to_string()
}

#[tokio::test]
async fn a_local_client_without_the_session_secret_gets_407() {
    let state = tempfile::tempdir().expect("temp folder");
    let (_supervisor, browser) = start(state.path()).await;
    let port = browser.proxy_port();

    let status = proxy_status(port, None).await;
    assert!(status.contains(" 407 "), "{status}");
    let status = proxy_status(port, Some("Basic eXVraTp3cm9uZw==")).await;
    assert!(status.contains(" 407 "), "{status}");
}

#[tokio::test]
async fn pages_load_after_the_warm_up_without_a_new_challenge() {
    let state = tempfile::tempdir().expect("temp folder");
    let granted = TestServer::start().await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", granted.port).expect("the test port is granted");

    // The first page of the browser, then a new tab and a second page: neither is answered by hand,
    // so both reach the server only if the browser kept the warm-up's answer.
    let first = Instant::now();
    browser.open_tab(&granted.url("/first")).await.expect("the first page opens");
    let first_ms = first.elapsed().as_millis();
    let mut later = Vec::new();
    for n in 0..5 {
        let started = Instant::now();
        browser.open_tab(&granted.url(&format!("/later-{n}"))).await.expect("a later tab opens");
        later.push(started.elapsed().as_millis());
    }
    println!("proxy auth timing ms: first page {first_ms}, later tabs {later:?}");
    let hits = granted.hits.load(Ordering::SeqCst);
    assert!(hits >= 6, "the server saw {hits} requests");
}
