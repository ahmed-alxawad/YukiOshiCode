//! A small HTTP server for the browser tests. It runs on 127.0.0.1 inside the test process and
//! serves the pages that the tests need, so no test reaches a server that is not ours.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

pub struct TestServer {
    pub port: u16,
    /// How many connections the server has accepted.
    // Not every test binary that shares this module reads it.
    #[allow(dead_code)]
    pub hits: Arc<AtomicUsize>,
    /// Set by `release`; a changing page's "/go" request waits for it (see `changing_page`).
    released: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl TestServer {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("the test port is free");
        let port = listener.local_addr().expect("the port is known").port();
        let hits = Arc::new(AtomicUsize::new(0));
        let counter = hits.clone();
        let released = Arc::new(AtomicBool::new(false));
        let gate = released.clone();
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else { return };
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(serve(stream, gate.clone()));
            }
        });
        Self { port, hits, released, task }
    }

    /// Lets the changing pages of this server make their change. A test calls it after its
    /// question is answered, so that the question sees the page before the change.
    #[allow(dead_code)]
    pub fn release(&self) {
        self.released.store(true, Ordering::SeqCst);
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

/// Answers one request per connection and closes it.
async fn serve(stream: TcpStream, released: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).await.unwrap_or(0) == 0 {
        return;
    }
    let mut header = String::new();
    loop {
        header.clear();
        match reader.read_line(&mut header).await {
            Ok(0) => break,
            Ok(_) if header == "\r\n" => break,
            Ok(_) => {}
            Err(_) => return,
        }
    }
    let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    let path = path.split('?').next().unwrap_or_default();
    // A changing page asks for its "/go" file when it loads and changes only when the answer comes.
    if path.starts_with("/changing/") && path.ends_with("/go") {
        while !released.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    let response = respond(path);
    let mut stream = reader.into_inner();
    let _ = stream.write_all(&response).await;
    let _ = stream.shutdown().await;
    let mut sink = Vec::new();
    let _ = tokio::time::timeout(Duration::from_millis(50), stream.read_to_end(&mut sink)).await;
}

fn respond(path: &str) -> Vec<u8> {
    let page =
        |body: &str| page_response("200 OK", "text/html; charset=utf-8", body.as_bytes(), &[]);
    match path {
        "/" => page(INDEX),
        "/form" => page(FORM),
        "/focus-trap" => page(FOCUS_TRAP),
        "/after" => page("<!doctype html><title>Thanks</title><h1>Thanks for the form</h1>"),
        "/second" => {
            page("<!doctype html><title>Second</title><h1>Second page</h1><a href=\"/\">Home</a>")
        }
        "/redirect" => page_response("302 Found", "text/plain", b"", &[("Location", "/second")]),
        "/js" => page(JS_PAGE),
        "/toggle" => page(TOGGLE_PAGE),
        "/popup" => page(POPUP_PAGE),
        "/popup-to" => page(POPUP_TO_PAGE),
        // Pages whose element changes after a moment; see tests/element_changes.rs.
        path if path.starts_with("/changing/") && path.ends_with("/go") => page(""),
        path if path.starts_with("/changing/") => page(&changing_page(&path["/changing/".len()..])),
        "/download-link" => page(DOWNLOAD_LINK_PAGE),
        "/big-download-link" => page(BIG_DOWNLOAD_LINK_PAGE),
        "/big-download" => page_response(
            "200 OK",
            "application/octet-stream",
            &vec![b'x'; 8192],
            &[("Content-Disposition", "attachment; filename=\"big.bin\"")],
        ),
        "/download" => page_response(
            "200 OK",
            "application/octet-stream",
            b"file body from the test server\n",
            &[("Content-Disposition", "attachment; filename=\"note.txt\"")],
        ),
        "/rtc" => page(RTC_PAGE),
        // Sign-in tests (tests/login.rs): a page with one password field, a page whose only password field is
        // in a frame of another origin (a data: frame, an opaque origin), and that frame.
        "/login" => page(LOGIN_PAGE),
        "/login-cross" => page(LOGIN_CROSS_PAGE),
        "/login-frame" => page(LOGIN_FRAME_PAGE),
        "/passkey" => page(PASSKEY_PAGE),
        "/environment" => page(ENVIRONMENT_PAGE),
        "/environment-frames" => page(ENVIRONMENT_FRAMES_PAGE),
        "/environment-frame" => page(ENVIRONMENT_FRAME),
        "/big" => page(&big_page()),
        "/measure" => page(&measure_page()),
        "/measure-next" => {
            page("<!doctype html><title>Next</title><h1>Next page</h1><p>After the click.</p>")
        }
        "/shot" => {
            page("<!doctype html><title>Shot</title><h1>Screenshot target</h1><p>Visible text</p>")
        }
        _ => page_response("404 Not Found", "text/plain", b"not here", &[]),
    }
}

fn page_response(status: &str, content_type: &str, body: &[u8], extra: &[(&str, &str)]) -> Vec<u8> {
    let mut head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        body.len()
    );
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body);
    bytes
}

/// A large page for the reading measurements: a navigation of links, a main article with long
/// paragraphs, a table, a list of items, a small form and a button that changes the page.
#[allow(dead_code)]
pub fn measure_page() -> String {
    let mut html = String::from("<!doctype html><title>Measure</title><nav aria-label=\"Site\">");
    for index in 0..400 {
        html.push_str(&format!("<a href=\"/measure-link/{index}\">Section link {index}</a> "));
    }
    html.push_str("</nav><main><h1>Measured article</h1>");
    let form = "<form aria-label=\"Contact\"><label>Name <input type=\"text\" name=\"n\"></label><label>Note <input type=\"text\" name=\"note\"></label><button type=\"button\" id=\"toggle\" onclick=\"document.querySelector('h1').textContent='Changed heading'\">Toggle heading</button><a href=\"/measure-next\">Go next</a></form>";
    html.push_str(form);
    for index in 0..60 {
        html.push_str(&format!(
            "<p>Paragraph {index}. {}</p>",
            "Long article text about the lake, the boats and the weather of the week. ".repeat(8)
        ));
    }
    html.push_str("<table><caption>Readings</caption><tr><th>Day</th><th>A</th><th>B</th><th>C</th><th>D</th><th>E</th></tr>");
    for row in 0..150 {
        html.push_str(&format!(
            "<tr><td>Day {row}</td><td>{row}</td><td>{}</td><td>x</td><td>y</td><td>z</td></tr>",
            row * 2
        ));
    }
    html.push_str("</table><ul>");
    for index in 0..800 {
        html.push_str(&format!("<li><span>Item {index}</span> <em>tag</em></li>"));
    }
    html.push_str("</ul></main><footer>Footer text</footer>");
    html
}

fn big_page() -> String {
    let mut html = String::from("<!doctype html><title>Big</title><h1>Long page</h1>");
    for index in 0..400 {
        html.push_str(&format!("<p>Paragraph {index} with some words of plain text.</p>"));
    }
    html
}

const INDEX: &str = r#"<!doctype html><title>Index</title>
<h1>Lake notes</h1>
<p>Plain text about the lake.</p>
<a href="/second">Read more</a>
<a href="/form">Open the form</a>
<a href="/download">Download the note</a>
<a href="/js">Slow text</a>
<a href="/rtc">Network check</a>
<button id="go" onclick="document.querySelector('h1').textContent='Changed heading'">Change</button>"#;

const FORM: &str = r#"<!doctype html><title>Form</title>
<h1>Contact</h1>
<form action="/after" method="get">
<label>Name <input type="text" name="name" id="name"></label>
<label>Password <input type="password" name="pw" id="pw"></label>
<label>Size <select name="size"><option value="s">Small</option><option value="l">Large</option></select></label>
<label><input type="checkbox" name="news" id="news"> Newsletter</label>
<button type="submit">Send</button>
</form>"#;

/// A plain field whose focus moves to a password field: text typed into the first must not reach the second.
const FOCUS_TRAP: &str = r#"<!doctype html><title>Focus</title><h1>Focus</h1>
<label>Notes <input type="text" id="notes"></label>
<label>Code <input type="password" id="code"></label>
<script>document.getElementById('notes').addEventListener('focus', function () {
    document.getElementById('code').focus();
});</script>"#;

/// A button that changes its own text on click and does not navigate.
const TOGGLE_PAGE: &str = r#"<!doctype html><title>Toggle</title><h1>Toggle</h1>
<button id="b" onclick="this.textContent = 'Pressed'">Press</button>"#;

/// A link to a file: the browser downloads it and the page stays where it is.
const BIG_DOWNLOAD_LINK_PAGE: &str = r#"<!doctype html><title>Links</title><h1>Files</h1>
<a href="/big-download">Get the big file</a>"#;

const DOWNLOAD_LINK_PAGE: &str = r#"<!doctype html><title>Links</title><h1>Files</h1>
<a href="/download">Get the note</a>"#;

/// A button that opens a pop-up to a page of the same server.
const POPUP_PAGE: &str = r#"<!doctype html><title>Popups</title><h1>Popups</h1>
<button id="ok" onclick="window.open('/second')">Open page</button>"#;

/// Opens the address given after the `#` in a pop-up when the button is pressed.
const POPUP_TO_PAGE: &str = r#"<!doctype html><title>Popup to</title><h1>Popup to</h1>
<button id="go" onclick="window.open(decodeURIComponent(location.hash.slice(1)))">Open elsewhere</button>"#;

const JS_PAGE: &str = r#"<!doctype html><title>Slow</title><h1>Loading</h1>
<script>setTimeout(function () { var p = document.createElement('p'); p.textContent = 'Ready text'; document.body.appendChild(p); }, 400);</script>"#;

/// Counts the addresses of local UDP candidates of a WebRTC offer. The heading shows the count
/// once the candidates are gathered.
const RTC_PAGE: &str = r#"<!doctype html><title>Network</title><h1>Network check</h1>
<script>
var pc = new RTCPeerConnection({iceServers: []});
var hosts = 0;
pc.onicecandidate = function (event) {
  // Only addresses count: Chromium may hide a local address behind a `.local` name.
  if (event.candidate && / udp \S+ [0-9a-f:.]+ \d+ typ host/i.test(event.candidate.candidate)) hosts++;
};
pc.onicegatheringstatechange = function () {
  if (pc.iceGatheringState === 'complete') {
    document.querySelector('h1').textContent = 'Network check: udp hosts ' + hosts + ' done';
  }
};
pc.createDataChannel('probe');
pc.createOffer().then(function (offer) { return pc.setLocalDescription(offer); });
</script>"#;

/// A page with one button "Send" (in `case` "plain") or with an element that changes when the test
/// releases the server (see `TestServer::release`), in the way `case` names. A click or key that acts sets the title to "CLICKED" or
/// "PRESSED", so a test sees whether anything was done from the title in the outline.
/// Writes what the page's own scripts see: the time zone of Intl, the language and the window width.
const ENVIRONMENT_PAGE: &str = r#"<!doctype html><title>Environment</title><h1>Environment check</h1>
<script>
document.querySelector('h1').textContent = 'zone=' + Intl.DateTimeFormat().resolvedOptions().timeZone +
  ' language=' + navigator.language + ' width=' + window.innerWidth;
</script>"#;

/// A frame of the same granted host reports its own zone and language to the page.
const ENVIRONMENT_FRAMES_PAGE: &str = r#"<!doctype html><title>Frames</title><h1>Frames check</h1>
<iframe id="other"></iframe>
<script>
window.addEventListener('message', (event) => { document.querySelector('h1').textContent = event.data; });
document.getElementById('other').src = '/environment-frame';
</script>"#;

const ENVIRONMENT_FRAME: &str = r#"<!doctype html><title>Frame</title>
<script>
parent.postMessage('frame zone=' + Intl.DateTimeFormat().resolvedOptions().timeZone +
  ' language=' + navigator.language, '*');
</script>"#;

/// Asks for a passkey at once and shows the answer: the name and the message of the error.
const PASSKEY_PAGE: &str = r#"<!doctype html><title>Passkey</title><h1>Passkey check</h1>
<script>
navigator.credentials.create({publicKey: {challenge: new Uint8Array(16), rp: {name: 'Test'},
  user: {id: new Uint8Array(8), name: 'a', displayName: 'a'}, pubKeyCredParams: [{type: 'public-key', alg: -7}]}})
  .then(function () { document.body.append('answer: created'); },
        function (e) { document.body.append('answer: ' + e.name + ' ' + e.message); });
</script>"#;

fn changing_page(case: &str) -> String {
    let change = match case {
        "name" => "document.getElementById('go').textContent = 'Delete account';",
        "replace" => {
            "var old = document.getElementById('go'); old.replaceWith(old.cloneNode(true));"
        }
        "action" => "document.getElementById('form').action = '/other';",
        "navigate" => "location.href = '/second';",
        "focus" => "document.getElementById('second').focus();",
        "select" => "document.getElementById('go').setAttribute('aria-label', 'Pick again');",
        "check" => "document.getElementById('go').setAttribute('aria-label', 'Agree again');",
        _ => "",
    };
    let body = match case {
        "focus" => r#"<input id="first" aria-label="First" value="first">
<input id="second" aria-label="Second" value="second">
<script>
document.addEventListener('keydown', function () { document.title = 'PRESSED'; });
document.getElementById('first').focus();
"#
        .to_owned(),
        "select" => r#"<select id="go" aria-label="Pick" onchange="document.title = 'CLICKED';">
<option>one</option><option>two</option></select>
<script>"#
            .to_owned(),
        "check" => r#"<input id="go" type="checkbox" aria-label="Agree"
  onchange="document.title = 'CLICKED';">
<script>"#
            .to_owned(),
        "action" => r#"<form id="form" action="/after" method="get"
  onsubmit="document.title = 'CLICKED'; return false;"><button id="go">Send</button></form>
<script>"#
            .to_owned(),
        _ => r#"<button id="go" onclick="document.title = 'CLICKED';">Send</button>
<script>"#
            .to_owned(),
    };
    format!(
        "<!doctype html><title>Changing</title><h1>Changing page</h1>\n{body}\n\
         fetch('/changing/{case}/go').then(function () {{ {change} }});\n</script>"
    )
}

/// One password field; the heading shows how many characters were typed into it.
const LOGIN_PAGE: &str = r#"<!doctype html><title>Sign in</title><h1 id="state">Sign in</h1>
<form><input type="text" name="user" autocomplete="username"><input type="password" id="pw" name="pw" autocomplete="current-password"></form>
<script>document.getElementById('pw').addEventListener('input', (e) => { document.getElementById('state').textContent = 'typed ' + e.target.value.length; });</script>"#;

/// No password field of its own; the only one is in a data: frame (another origin).
const LOGIN_CROSS_PAGE: &str = r#"<!doctype html><title>Sign in elsewhere</title><h1>Elsewhere</h1>
<iframe id="f"></iframe>
<script>document.getElementById('f').src = 'data:text/html,%3Cform%3E%3Cinput%20type%3Dpassword%3E%3C%2Fform%3E';</script>"#;

const LOGIN_FRAME_PAGE: &str = r#"<!doctype html><title>Frame</title><h1 id="state">Frame</h1>
<form><input type="password" id="pw" name="pw" autocomplete="current-password"></form>
<script>document.getElementById('pw').addEventListener('input', (e) => { document.getElementById('state').textContent = 'typed ' + e.target.value.length; });</script>"#;
