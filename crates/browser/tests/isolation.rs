//! Which pages may reach which local services. A granted local service counts only for tabs whose
//! top page is that granted address, or that the user's own `open` answer opened. A public page
//! never reaches loopback, private or link-local addresses, and a link, redirect or pop-up to an
//! address without a grant is stopped.
//!
//! Tests have no internet. A test server on 127.0.0.2 or 127.0.0.3 stands in for a public site
//! (`Browser::start_simulating_public`): the browser treats those addresses as public. Every server
//! here counts the connections it accepts and the request paths it reads, so a test sees whether a
//! request reached it. Each test runs real headless Brave with a profile of its own.

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio::task::JoinHandle;
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_browser::tools;
use yukioshi_agent_supervisor::Supervisor;

/// The addresses that play public sites in these tests.
const PUBLIC_A: &str = "127.0.0.2";
const PUBLIC_B: &str = "127.0.0.3";

/// What a test server answers for one path.
#[derive(Clone)]
enum Reply {
    Html(String),
    Script(String),
    Redirect(String),
}

/// A server on one address. It counts every connection it accepts and every request path it reads.
struct Site {
    host: &'static str,
    port: u16,
    connections: Arc<AtomicUsize>,
    paths: Arc<Mutex<Vec<String>>>,
    task: JoinHandle<()>,
}

impl Drop for Site {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Site {
    async fn start(host: &'static str, routes: Vec<(&str, Reply)>) -> Self {
        let listener = TcpListener::bind((host, 0)).await.expect("a free test port");
        let port = listener.local_addr().expect("the port is known").port();
        let connections = Arc::new(AtomicUsize::new(0));
        let paths = Arc::new(Mutex::new(Vec::new()));
        let routes: HashMap<String, Reply> =
            routes.into_iter().map(|(path, reply)| (path.to_owned(), reply)).collect();
        let (count, seen) = (Arc::clone(&connections), Arc::clone(&paths));
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                count.fetch_add(1, Ordering::SeqCst);
                let (routes, seen) = (routes.clone(), Arc::clone(&seen));
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let read =
                        tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buffer))
                            .await
                            .ok()
                            .and_then(Result::ok)
                            .unwrap_or(0);
                    let text = String::from_utf8_lossy(&buffer[..read]).to_string();
                    // A TLS hello is not a request: it is counted as a connection and nothing else.
                    let is_request = text.split_whitespace().next().is_some_and(|method| {
                        matches!(method, "GET" | "POST" | "OPTIONS" | "HEAD")
                    });
                    if !is_request {
                        return;
                    }
                    let path = text.split_whitespace().nth(1).unwrap_or("/").to_owned();
                    seen.lock().await.push(path.clone());
                    let response = match routes.get(&path) {
                        Some(Reply::Html(body)) => http(200, body, None),
                        Some(Reply::Script(body)) => {
                            http_as(200, body, None, "application/javascript")
                        }
                        Some(Reply::Redirect(to)) => http(302, "", Some(to)),
                        None => http(404, "not here", None),
                    };
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { host, port, connections, paths, task }
    }

    fn url(&self, path: &str) -> String {
        format!("http://{}:{}{path}", self.host, self.port)
    }

    fn connections(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    /// Requests whose path starts with `prefix`, such as "/hit".
    async fn requests(&self, prefix: &str) -> usize {
        self.paths.lock().await.iter().filter(|path| path.starts_with(prefix)).count()
    }
}

fn http(status: u16, body: &str, location: Option<&str>) -> String {
    http_as(status, body, location, "text/html; charset=utf-8")
}

fn http_as(status: u16, body: &str, location: Option<&str>, content_type: &str) -> String {
    let reason = match status {
        200 => "OK",
        302 => "Found",
        _ => "Not Found",
    };
    let location = location.map(|to| format!("Location: {to}\r\n")).unwrap_or_default();
    format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{location}Connection: close\r\n\r\n{body}",
        body.len()
    )
}

/// Starts a headless browser with the two "public" addresses simulated. Nothing is granted yet.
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
    let simulated = [PUBLIC_A, PUBLIC_B]
        .iter()
        .map(|address| IpAddr::from_str(address).expect("an address"))
        .collect();
    let browser = Browser::start_simulating_public(&supervisor, state, options, simulated)
        .await
        .expect("a headless browser starts");
    (supervisor, browser)
}

/// Runs one tool and returns its answer.
async fn call(browser: &mut Browser, name: &str, args: Value) -> String {
    tools::run(browser, name, &args).await.unwrap_or_else(|error| panic!("{name} failed: {error}"))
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

/// Gives the pages of a test the time to make their requests.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(1500)).await;
}

/// Clicks the element on the current tab whose outline line contains `needle`.
async fn click(browser: &mut Browser, needle: &str) -> String {
    let outline = call(browser, "read", json!({})).await;
    let reference = element(&outline, needle);
    call(browser, "click", json!({ "ref": reference })).await
}

/// A page on a public address whose scripts reach `target` in every way a page can: fetch, image,
/// script, frame, plain and secure WebSocket.
fn public_page(target: &str) -> String {
    let ws = target.replacen("http://", "ws://", 1);
    let wss = target.replacen("http://", "wss://", 1);
    format!(
        r#"<!doctype html><title>Public</title><h1>Public page</h1>
<script>
fetch('{target}/hit/fetch').catch(function () {{}});
var img = new Image(); img.src = '{target}/hit/img';
var script = document.createElement('script'); script.src = '{target}/hit/script.js';
document.head.appendChild(script);
var frame = document.createElement('iframe'); frame.src = '{target}/hit/frame';
document.body.appendChild(frame);
new WebSocket('{ws}/hit/ws').onerror = function () {{}};
new WebSocket('{wss}/hit/wss').onerror = function () {{}};
</script>"#
    )
}

#[tokio::test]
async fn a_public_page_cannot_reach_a_granted_local_service() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start("127.0.0.1", vec![("/", Reply::Html("<h1>Local</h1>".into()))]).await;
    let public = Site::start(PUBLIC_A, vec![("/", Reply::Html(public_page(&local.url(""))))]).await;
    let (_supervisor, mut browser) = start(state.path()).await;
    // The local service is granted (its own tab opens it), and so is the public site.
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    // The local page may still ask for its icon: the baseline is taken after that.
    settle().await;
    let before = local.connections();
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the public page opens");
    settle().await;
    assert_eq!(local.requests("/hit").await, 0, "the public page reached the local service");
    assert_eq!(local.connections(), before, "a connection reached the local service");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_page_cannot_post_a_form_or_redirect_into_a_granted_local_service() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start("127.0.0.1", vec![("/", Reply::Html("<h1>Local</h1>".into()))]).await;
    let form = format!(
        r#"<!doctype html><form id="f" method="post" action="{}"><input name="x" value="1"></form>
<script>document.getElementById('f').submit();</script>"#,
        local.url("/hit/form")
    );
    let public = Site::start(
        PUBLIC_A,
        vec![
            ("/form", Reply::Html(form)),
            ("/redirect", Reply::Redirect(local.url("/hit/redirect"))),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/form")).await.expect("the form page opens");
    settle().await;
    assert_eq!(local.requests("/hit/form").await, 0, "the form was posted to the local service");
    // The redirect is stopped, so the page does not open: the browser says why.
    let _ = browser.open_tab(&public.url("/redirect")).await;
    settle().await;
    assert_eq!(local.requests("/hit/redirect").await, 0, "a redirect reached the local service");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_pop_up_cannot_reach_a_granted_local_service() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start("127.0.0.1", vec![("/", Reply::Html("<h1>Local</h1>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<!doctype html><h1>Popups</h1><button id="ok" onclick="window.open('{}')">Open local</button>"#,
                local.url("/hit/popup")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the public page opens");
    click(&mut browser, "Open local").await;
    settle().await;
    assert_eq!(local.requests("/hit/popup").await, 0, "the pop-up reached the local service");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_page_cannot_open_websockets_to_a_granted_local_service() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start("127.0.0.1", vec![("/", Reply::Html("<h1>Local</h1>".into()))]).await;
    let public = Site::start(PUBLIC_A, vec![("/", Reply::Html(public_page(&local.url(""))))]).await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    let before = local.connections();
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the public page opens");
    settle().await;
    assert_eq!(local.connections(), before, "a WebSocket reached the local service");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_granted_local_page_reaches_its_own_address_but_not_another_granted_one() {
    let state = tempfile::tempdir().expect("a state folder");
    let other = Site::start("127.0.0.1", vec![("/", Reply::Html("<h1>Other</h1>".into()))]).await;
    // The page asks its own address (allowed) and the other granted address (not allowed).
    let own = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Own</h1><script>
fetch('/hit/own').catch(function () {{}});
fetch('{}').catch(function () {{}});
</script>"#,
                other.url("/hit/other")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", own.port).expect("granted");
    browser.grant_local("127.0.0.1", other.port).expect("granted");
    browser.open_tab(&own.url("/")).await.expect("the own page opens");
    settle().await;
    assert_eq!(own.requests("/hit/own").await, 1, "the page cannot reach its own address");
    assert_eq!(other.requests("/hit/other").await, 0, "the page reached another granted address");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_granted_local_page_cannot_embed_an_address_without_a_grant() {
    let state = tempfile::tempdir().expect("a state folder");
    let public = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Public</h1>".into()))]).await;
    let local = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Local</h1><iframe src="{}"></iframe>"#,
                public.url("/hit/frame")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(public.requests("/hit/frame").await, 0, "the frame of a local page loaded");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_granted_local_page_loads_a_frame_of_its_own_address() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start(
        "127.0.0.1",
        vec![
            ("/", Reply::Html(r#"<h1>Local</h1><iframe src="/frame"></iframe>"#.into())),
            ("/frame", Reply::Html("<p>Own frame</p>".into())),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(
        local.requests("/frame").await,
        1,
        "the frame of the page's own address did not load"
    );
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_link_to_an_address_without_a_grant_is_stopped_and_says_so() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Links</h1><a href="{}">Go on</a>"#,
                target.url("/hit/link")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    let answer = click(&mut browser, "Go on").await;
    settle().await;
    assert_eq!(target.requests("/hit/link").await, 0, "the link reached the address");
    let after = call(&mut browser, "read", json!({})).await;
    assert!(
        format!("{answer}{after}").contains("needs the same permission as open"),
        "the answer does not say what the model must do: {answer} {after}"
    );
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_redirect_to_an_address_without_a_grant_is_stopped() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let public =
        Site::start(PUBLIC_A, vec![("/bounce", Reply::Redirect(target.url("/hit/bounce")))]).await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/bounce")).await.ok();
    settle().await;
    assert_eq!(target.requests("/hit/bounce").await, 0, "the redirect reached the address");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_pop_up_to_an_address_without_a_grant_is_stopped_before_anything_asks_for_tabs() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Popups</h1><button id="ok" onclick="window.open('{}')">Open elsewhere</button>"#,
                target.url("/hit/popup")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    click(&mut browser, "Open elsewhere").await;
    settle().await;
    // Nothing called `tabs`: the pop-up must already be stopped.
    assert_eq!(target.requests("/hit/popup").await, 0, "the pop-up reached the address");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_pop_up_to_the_same_address_is_released_and_loads() {
    let state = tempfile::tempdir().expect("a state folder");
    let public = Site::start(
        PUBLIC_A,
        vec![
            (
                "/",
                Reply::Html(
                    r#"<h1>Popups</h1><button id="ok" onclick="window.open('/second')">Open page</button>"#
                        .into(),
                ),
            ),
            ("/second", Reply::Html("<h1>Second page</h1>".into())),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    click(&mut browser, "Open page").await;
    settle().await;
    assert_eq!(public.requests("/second").await, 1, "the pop-up did not load");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_link_to_a_granted_local_address_is_stopped_and_says_to_open_it() {
    let state = tempfile::tempdir().expect("a state folder");
    let local =
        Site::start("127.0.0.1", vec![("/hit/link", Reply::Html("<h1>Local</h1>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Links</h1><a href="{}">Go local</a>"#,
                local.url("/hit/link")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    let answer = click(&mut browser, "Go local").await;
    settle().await;
    assert_eq!(local.requests("/hit/link").await, 0, "the link reached the local service");
    assert!(
        answer.contains("open it with open"),
        "the answer does not say to open the local address: {answer}"
    );
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_link_to_another_granted_public_address_just_works() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![
            (
                "/",
                Reply::Html(format!(
                    r#"<h1>Links</h1><a href="{}">Go on</a>"#,
                    target.url("/hit/link")
                )),
            ),
            ("/bounce", Reply::Redirect(target.url("/hit/bounce"))),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.grant_local(PUBLIC_B, target.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    let answer = click(&mut browser, "Go on").await;
    settle().await;
    assert_eq!(target.requests("/hit/link").await, 1, "the granted link did not load");
    assert!(!answer.contains("refused"), "a granted public link was refused: {answer}");
    browser.open_tab(&public.url("/bounce")).await.expect("the redirect page opens");
    settle().await;
    assert_eq!(target.requests("/hit/bounce").await, 1, "the granted redirect did not load");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_frame_of_an_ungranted_public_address_is_not_loaded_and_the_outline_says_so() {
    let state = tempfile::tempdir().expect("a state folder");
    let video =
        Site::start(PUBLIC_B, vec![("/hit/frame", Reply::Html("<p>Video</p>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Embeds</h1><iframe src="{}"></iframe>"#,
                video.url("/hit/frame")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens");
    settle().await;
    assert_eq!(video.requests("/hit/frame").await, 0, "the frame of an ungranted address loaded");
    let outline = call(&mut browser, "read", json!({})).await;
    assert!(
        outline.contains(&format!("frame from {PUBLIC_B} not loaded")),
        "the outline does not say the frame was not loaded: {outline}"
    );
    // A grant for that host lets the frame load when the page is opened again.
    browser.grant_local(PUBLIC_B, video.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the page opens again");
    settle().await;
    assert_eq!(video.requests("/hit/frame").await, 1, "the granted frame did not load");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_frame_of_a_granted_public_address_loads_from_a_public_and_from_a_local_page() {
    let state = tempfile::tempdir().expect("a state folder");
    let video =
        Site::start(PUBLIC_B, vec![("/hit/frame", Reply::Html("<p>Video</p>".into()))]).await;
    let public = Site::start(
        PUBLIC_A,
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Embeds</h1><iframe src="{}"></iframe>"#,
                video.url("/hit/frame")
            )),
        )],
    )
    .await;
    let local = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Local</h1><iframe src="{}"></iframe>"#,
                video.url("/hit/frame")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.grant_local(PUBLIC_B, video.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the public page opens");
    settle().await;
    assert_eq!(video.requests("/hit/frame").await, 1, "the frame of a public page did not load");
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(video.requests("/hit/frame").await, 2, "the frame of a local page did not load");
    browser.close().await.expect("the browser ends");
}

/// Prints how long open and click take on a granted page, for comparison with earlier builds. Not
/// a check: run it by hand with `-- --ignored --nocapture`.
#[tokio::test]
#[ignore = "measurement, run by hand"]
async fn timings_of_open_and_click() {
    let state = tempfile::tempdir().expect("a state folder");
    let site = Site::start(
        "127.0.0.1",
        vec![
            (
                "/",
                Reply::Html(
                    r#"<h1>Start</h1><a href="/second">Next page</a><button id="b" onclick="this.textContent='Pressed'">Press</button>"#
                        .into(),
                ),
            ),
            ("/second", Reply::Html("<h1>Second</h1>".into())),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", site.port).expect("granted");
    let (mut opens, mut navigating, mut quiet) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..5 {
        let started = std::time::Instant::now();
        let opened = browser.open_tab(&site.url("/")).await.expect("the page opens");
        opens.push(started.elapsed());
        let outline = call(&mut browser, "read", json!({})).await;
        let link = element(&outline, "Next page");
        let started = std::time::Instant::now();
        call(&mut browser, "click", json!({ "ref": link })).await;
        navigating.push(started.elapsed());
        call(&mut browser, "back", json!({})).await;
        let outline = call(&mut browser, "read", json!({})).await;
        let button = element(&outline, "Press");
        let started = std::time::Instant::now();
        call(&mut browser, "click", json!({ "ref": button })).await;
        quiet.push(started.elapsed());
        browser.close_tab(opened).await.expect("closes");
    }
    let median = |mut list: Vec<std::time::Duration>| {
        list.sort();
        list[list.len() / 2]
    };
    eprintln!(
        "open median {:?}, click navigating median {:?}, click without navigation median {:?}",
        median(opens),
        median(navigating),
        median(quiet)
    );
    browser.close().await.expect("the browser ends");
}

/// The refusal text of an `open` that must not happen.
async fn refusal(browser: &mut Browser, url: &str) -> String {
    match tools::run(browser, "open", &json!({ "url": url })).await {
        Ok(answer) => panic!("{url} opened: {answer}"),
        Err(error) => error.to_string(),
    }
}

/// A public page that moves to an address without a grant by one of three means. The target counts
/// its requests; the answers must say what to do.
async fn stopped_redirect(target: &Site, page: Reply) {
    let state = tempfile::tempdir().expect("a state folder");
    let public = Site::start(PUBLIC_A, vec![("/bounce", page)]).await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    // The stop is reported on the answer of the next call: the open itself, or the read after it.
    let opened =
        match tools::run(&mut browser, "open", &json!({ "url": public.url("/bounce") })).await {
            Ok(answer) => answer,
            Err(error) => error.to_string(),
        };
    settle().await;
    assert_eq!(target.requests("/hit/bounce").await, 0, "the redirect reached the address");
    let after = call(&mut browser, "read", json!({})).await;
    assert!(
        format!("{opened}{after}").contains("needs the same permission as open"),
        "the answers do not say what to do: {opened} {after}"
    );
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_302_redirect_to_an_address_without_a_grant_is_stopped_and_says_so() {
    let target = Site::start(PUBLIC_B, vec![]).await;
    stopped_redirect(&target, Reply::Redirect(target.url("/hit/bounce"))).await;
}

#[tokio::test]
async fn a_meta_refresh_to_an_address_without_a_grant_is_stopped_and_says_so() {
    let target = Site::start(PUBLIC_B, vec![]).await;
    let page = format!(
        r#"<meta http-equiv="refresh" content="0; url={}"><h1>Moving</h1>"#,
        target.url("/hit/bounce")
    );
    stopped_redirect(&target, Reply::Html(page)).await;
}

#[tokio::test]
async fn a_script_redirect_to_an_address_without_a_grant_is_stopped_and_says_so() {
    let target = Site::start(PUBLIC_B, vec![]).await;
    let page = format!(
        r#"<h1>Moving</h1><script>location.replace('{}');</script>"#,
        target.url("/hit/bounce")
    );
    stopped_redirect(&target, Reply::Html(page)).await;
}

/// Grants are per host and port. A grant of the http port opens the https port of its host and
/// nothing else; a grant of the https port opens nothing on the http port.
#[tokio::test]
async fn a_grant_opens_only_its_host_and_its_port_with_the_https_companion_for_port_80() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let (_supervisor, mut browser) = start(state.path()).await;
    // The http grant of PUBLIC_B (port 80) is the only grant. The target listens on another port.
    browser.grant_local(PUBLIC_B, 80).expect("granted");
    let other_port = target.url("/hit/other-port");
    let message = refusal(&mut browser, &other_port).await;
    assert!(message.contains("is not granted"), "{message}");
    let other_host = format!("http://{PUBLIC_A}:{}/hit/other-host", target.port);
    let message = refusal(&mut browser, &other_host).await;
    assert!(message.contains("is not granted"), "{message}");
    // A grant of only the https port (443) does not open the http port (80) of the same host.
    browser.grant_local(PUBLIC_A, 443).expect("granted");
    let message = refusal(&mut browser, &format!("http://{PUBLIC_A}/hit/http-port")).await;
    assert!(message.contains("is not granted"), "{message}");
    assert_eq!(target.requests("/hit").await, 0, "a refused address was reached");
    browser.close().await.expect("the browser ends");
}

/// A worker's own fetches and the fetches it makes for its page: a worker of a granted local page
/// must not reach an ungranted host. The worker also fetches its own address, so a worker that
/// runs is seen, and the test is not passing because nothing ran.
fn worker_script(target: &str) -> String {
    format!(
        r#"self.addEventListener('install', function (event) {{
  self.skipWaiting();
  event.waitUntil(Promise.allSettled([fetch('{target}/install'), fetch('/sw-ok')]));
}});
self.addEventListener('activate', function (event) {{ event.waitUntil(self.clients.claim()); }});
self.addEventListener('fetch', function (event) {{
  if (new URL(event.request.url).pathname === '/go') {{
    event.respondWith(fetch('{target}/for-page').catch(function () {{ return new Response('blocked'); }}));
  }}
}});"#
    )
}

#[tokio::test]
async fn a_service_worker_of_a_granted_local_page_cannot_reach_an_ungranted_host() {
    let state = tempfile::tempdir().expect("a state folder");
    let target = Site::start(PUBLIC_B, vec![("/", Reply::Html("<h1>Target</h1>".into()))]).await;
    let hit = target.url("/hit");
    let local = Site::start(
        "127.0.0.1",
        vec![
            (
                "/",
                Reply::Html(format!(
                    r#"<h1>Local</h1><script>navigator.serviceWorker.register('/sw.js'); fetch('/go').catch(function () {{}}); fetch('{}').catch(function () {{}});</script>"#,
                    target.url("/hit/page")
                )),
            ),
            ("/sw.js", Reply::Script(worker_script(&hit))),
            ("/sw-ok", Reply::Html("ok".into())),
            ("/go", Reply::Html("page fetch".into())),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    // The first load is not controlled yet; a second load is, and its page fetch goes to the worker.
    browser.open_tab(&local.url("/")).await.expect("the local page opens again");
    settle().await;
    assert!(local.requests("/sw-ok").await >= 1, "the worker did not run: the test proves nothing");
    let seen = target.paths.lock().await.clone();
    assert_eq!(target.requests("/hit").await, 0, "a worker reached an ungranted host: {seen:?}");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_service_worker_of_a_public_page_cannot_reach_a_local_service() {
    let state = tempfile::tempdir().expect("a state folder");
    let local = Site::start(
        "127.0.0.1",
        vec![
            ("/hit/install", Reply::Html("local".into())),
            ("/hit/for-page", Reply::Html("local".into())),
        ],
    )
    .await;
    let hit = local.url("/hit");
    let public = Site::start(
        PUBLIC_A,
        vec![
            (
                "/",
                Reply::Html(
                    r#"<h1 id="state">Public</h1><script>navigator.serviceWorker.register('/sw.js').then(function () { document.getElementById('state').textContent = 'registered'; }, function () {}); fetch('/go').catch(function () {});</script>"#
                        .into(),
                ),
            ),
            ("/sw.js", Reply::Script(worker_script(&hit))),
            ("/sw-ok", Reply::Html("ok".into())),
            ("/go", Reply::Html("page fetch".into())),
        ],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local(PUBLIC_A, public.port).expect("granted");
    browser.open_tab(&public.url("/")).await.expect("the public page opens");
    settle().await;
    browser.open_tab(&public.url("/")).await.expect("the public page opens again");
    settle().await;
    let outline = call(&mut browser, "read", json!({})).await;
    assert!(outline.contains("registered"), "the worker did not register: {outline}");
    assert_eq!(local.requests("/hit").await, 0, "a public page's worker reached a local service");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_granted_local_page_request_to_an_ungranted_public_address_is_blocked_and_says_so() {
    let state = tempfile::tempdir().expect("a state folder");
    let public =
        Site::start(PUBLIC_B, vec![("/hit/fetch", Reply::Html("<p>Public</p>".into()))]).await;
    let local = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Local</h1><script>fetch('{}').catch(function () {{}});</script>"#,
                public.url("/hit/fetch")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(
        public.requests("/hit/fetch").await,
        0,
        "the fetch reached an ungranted public address"
    );
    // The model is not told by the page, so the answer must say what was blocked and how to allow it.
    let answer = call(&mut browser, "read", json!({})).await;
    let target = format!("{PUBLIC_B}:{}", public.port);
    assert!(answer.contains(&target), "the blocked request does not name its address: {answer}");
    assert!(answer.contains("open"), "the answer does not say how to allow it: {answer}");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_granted_local_page_request_to_another_local_address_is_blocked_and_says_so() {
    let state = tempfile::tempdir().expect("a state folder");
    let other =
        Site::start("127.0.0.1", vec![("/hit/fetch", Reply::Html("<p>Other</p>".into()))]).await;
    let local = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(r#"<h1>Local</h1><img src="{}">"#, other.url("/hit/fetch"))),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(other.requests("/hit/fetch").await, 0, "the image reached another local address");
    let answer = call(&mut browser, "read", json!({})).await;
    let target = format!("127.0.0.1:{}", other.port);
    assert!(answer.contains(&target), "the blocked request does not name its address: {answer}");
    assert!(answer.contains("open"), "the answer does not say how to see it: {answer}");
    browser.close().await.expect("the browser ends");
}

#[tokio::test]
async fn a_public_address_granted_after_the_block_is_reached_by_the_granted_local_page() {
    let state = tempfile::tempdir().expect("a state folder");
    let public =
        Site::start(PUBLIC_B, vec![("/hit/fetch", Reply::Html("<p>Public</p>".into()))]).await;
    let local = Site::start(
        "127.0.0.1",
        vec![(
            "/",
            Reply::Html(format!(
                r#"<h1>Local</h1><script>fetch('{}').catch(function () {{}});</script>"#,
                public.url("/hit/fetch")
            )),
        )],
    )
    .await;
    let (_supervisor, mut browser) = start(state.path()).await;
    browser.grant_local("127.0.0.1", local.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens");
    settle().await;
    assert_eq!(
        public.requests("/hit/fetch").await,
        0,
        "the blocked fetch reached the public address"
    );
    // The text of the block says that an `open` the user approves allows the address: this checks it.
    browser.grant_local(PUBLIC_B, public.port).expect("granted");
    browser.open_tab(&local.url("/")).await.expect("the local page opens again");
    settle().await;
    assert_eq!(public.requests("/hit/fetch").await, 1, "the granted address was still blocked");
    browser.close().await.expect("the browser ends");
}
