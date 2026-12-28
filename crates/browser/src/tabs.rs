//! The tabs of one browser. The model names a tab by its number. A number stays with its tab
//! while other tabs open and close, so a number from an earlier answer is still right.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::cdp::{CdpError, Client};
use crate::contract;
use crate::error::BrowserError;
use crate::gate::{self, Adopted, Gate};
use crate::outline::Outline;
use crate::page;
use crate::session::Browser;

/// Longest time a new tab or pop-up may take to be released by the gate.
const ADOPT_LIMIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub struct Tabs {
    list: Vec<Tab>,
    current: Option<u32>,
    last_number: u32,
    /// Dialogs that were dismissed and that no tool answer has reported yet.
    dialogs: Dialogs,
    /// Pages the gate released that no call has taken yet.
    ready: VecDeque<Adopted>,
}

/// Dialogs that were dismissed, as the model is told them. The watchers of the pages share it.
pub type Dialogs = Arc<Mutex<Vec<String>>>;

/// How much of a dialog's text is kept for the model.
const DIALOG_TEXT_MAX: usize = 200;

pub struct Tab {
    pub number: u32,
    pub target: String,
    pub session: String,
    /// The outline last shown to the model. The next read or action is compared with it.
    pub outline: Option<Outline>,
}

impl Tabs {
    pub fn list(&self) -> &[Tab] {
        &self.list
    }

    /// The tab with this number, or the current tab when no number is given.
    pub fn get(&self, number: Option<u32>) -> Result<&Tab, BrowserError> {
        let wanted = number.or(self.current).ok_or(BrowserError::NoTab(0))?;
        self.list.iter().find(|tab| tab.number == wanted).ok_or(BrowserError::NoTab(wanted))
    }

    pub fn get_mut(&mut self, number: u32) -> Result<&mut Tab, BrowserError> {
        self.list.iter_mut().find(|tab| tab.number == number).ok_or(BrowserError::NoTab(number))
    }

    fn add(&mut self, target: String, session: String) -> u32 {
        self.last_number += 1;
        let number = self.last_number;
        self.list.push(Tab { number, target, session, outline: None });
        number
    }

    fn remove(&mut self, number: u32) -> Result<(), BrowserError> {
        let index = self
            .list
            .iter()
            .position(|tab| tab.number == number)
            .ok_or(BrowserError::NoTab(number))?;
        self.list.remove(index);
        if self.current == Some(number) {
            self.current = self.list.last().map(|tab| tab.number);
        }
        Ok(())
    }

    fn knows(&self, target: &str) -> bool {
        self.list.iter().any(|tab| tab.target == target)
    }

    /// The shared list of dismissed dialogs, for the watchers of the pages.
    pub(crate) fn dialogs(&self) -> Dialogs {
        Arc::clone(&self.dialogs)
    }

    /// Returns the dismissed dialogs that no tool answer has reported yet, and marks them reported.
    pub fn take_dialogs(&self) -> Vec<String> {
        self.dialogs.lock().map(|mut list| std::mem::take(&mut *list)).unwrap_or_default()
    }
}

impl Browser {
    /// Opens a new tab at `url` and makes it the current tab. Returns its number.
    pub async fn open_tab(&mut self, url: &str) -> Result<u32, BrowserError> {
        let context = self.context_for(url).await?;
        let created = self
            .client
            .call(
                "Target.createTarget",
                json!({ "url": "about:blank", "browserContextId": context }),
            )
            .await?;
        let target = text_field(&created, "targetId")?;
        let session = adopt(&mut self.gate, &mut self.tabs, &target).await?;
        let number = self.tabs.add(target, session.clone());
        self.tabs.current = Some(number);
        if url != "about:blank" {
            // A tab whose address is refused is closed again, so that no error page is left behind.
            if let Err(error) = page::navigate(&self.client, &session, url).await {
                self.close_tab(number).await?;
                return Err(self.refusal_or(&session, error));
            }
        }
        Ok(number)
    }

    /// The reason the gate gave for stopping a navigation, when it stopped one. It says more than
    /// the browser's own error text.
    pub(crate) fn refusal_or(&self, session: &str, error: BrowserError) -> BrowserError {
        let reasons = self.gate.take_refusals_of(session);
        if reasons.is_empty() { error } else { BrowserError::Refused(reasons.join("; ")) }
    }

    /// The browser context of a new tab: the tab of a granted address gets that address's own
    /// context, every other tab the public one.
    pub(crate) async fn context_for(&mut self, url: &str) -> Result<String, BrowserError> {
        if let Ok((host, port)) = contract::open_target(url) {
            let origin = gate::origin_key(&host, port);
            if self.gate.is_granted(&origin) {
                return self.lane_of(origin).await;
            }
        }
        Ok(self.public_context())
    }

    /// Makes a tab current. Its number must be one of the open tabs.
    pub fn select_tab(&mut self, number: u32) -> Result<(), BrowserError> {
        self.tabs.get(Some(number))?;
        self.tabs.current = Some(number);
        Ok(())
    }

    /// Closes a tab. The tab that was current before is current again, or the last one.
    pub async fn close_tab(&mut self, number: u32) -> Result<(), BrowserError> {
        close_in(&self.client, &mut self.tabs, number).await
    }

    /// Adds the pages that were opened by the page itself, such as pop-ups, and forgets the
    /// tabs whose page has closed. Returns the tabs with their address and title.
    pub async fn tab_list(&mut self) -> Result<Vec<(u32, String, String)>, BrowserError> {
        let answer = self.client.call("Target.getTargets", json!({})).await?;
        let pages: Vec<&Value> = answer["targetInfos"]
            .as_array()
            .map(|infos| infos.iter().filter(|info| info["type"] == "page").collect())
            .unwrap_or_default();
        let live: Vec<String> =
            pages.iter().filter_map(|info| info["targetId"].as_str().map(str::to_owned)).collect();
        let gone: Vec<u32> = self
            .tabs
            .list()
            .iter()
            .filter(|tab| !live.contains(&tab.target))
            .map(|tab| tab.number)
            .collect();
        for number in gone {
            self.tabs.remove(number)?;
        }
        // Pages the gate released since the last list: pop-ups, and tabs that no call has taken.
        let mut released: Vec<Adopted> = self.tabs.ready.drain(..).collect();
        while let Some(ready) = self.gate.try_next_ready() {
            released.push(ready);
        }
        for ready in released {
            if live.contains(&ready.target) && !self.tabs.knows(&ready.target) {
                self.tabs.add(ready.target, ready.session);
            }
        }
        let mut rows = Vec::new();
        for tab in self.tabs.list() {
            let info =
                self.client.call("Target.getTargetInfo", json!({ "targetId": tab.target })).await?;
            let title = info["targetInfo"]["title"].as_str().unwrap_or_default().to_owned();
            let url = info["targetInfo"]["url"].as_str().unwrap_or_default().to_owned();
            rows.push((tab.number, title, url));
        }
        Ok(rows)
    }
}

/// Waits until the gate has released the page of this target, and returns its session. Pages that
/// are released meanwhile are kept in the tabs for the next list.
pub(crate) async fn adopt(
    gate: &mut Gate,
    tabs: &mut Tabs,
    target: &str,
) -> Result<String, BrowserError> {
    if let Some(index) = tabs.ready.iter().position(|ready| ready.target == target) {
        return Ok(tabs.ready.remove(index).map(|ready| ready.session).unwrap_or_default());
    }
    let waited = tokio::time::timeout(ADOPT_LIMIT, async {
        loop {
            match gate.next_ready().await {
                Some(ready) if ready.target == target => return Ok(ready.session),
                Some(ready) => tabs.ready.push_back(ready),
                None => {
                    return Err(BrowserError::Protocol(
                        "the browser connection closed before the new tab was ready".to_owned(),
                    ));
                }
            }
        }
    })
    .await;
    waited.unwrap_or_else(|_| {
        Err(BrowserError::Refused(format!(
            "the browser did not release the new tab within {} s",
            ADOPT_LIMIT.as_secs()
        )))
    })
}

/// How often, and how many times, a closed page is looked for until the browser dropped it.
/// Asks the browser to close a tab and waits until the page is gone. A tab that is still listed
/// after the wait stays in `tabs` and an error is returned: a tab that is dropped while the browser
/// still has it would be adopted again later under a new number.
async fn close_in(client: &Client, tabs: &mut Tabs, number: u32) -> Result<(), BrowserError> {
    let target = tabs.get(Some(number))?.target.clone();
    client.call("Target.closeTarget", json!({ "targetId": target })).await?;
    // The browser answers before the page is gone. A list taken in that moment would adopt
    // the closing page again, and the calls on it fail or are never answered.
    for _ in 0..CLOSE_CHECKS {
        let answer = client.call("Target.getTargets", json!({})).await?;
        let listed = answer["targetInfos"]
            .as_array()
            .is_some_and(|infos| infos.iter().any(|info| info["targetId"] == target.as_str()));
        if !listed {
            return tabs.remove(number);
        }
        tokio::time::sleep(CLOSE_CHECK_PAUSE).await;
    }
    Err(BrowserError::Refused(format!("tab {number} did not close; it is still open")))
}

const CLOSE_CHECK_PAUSE: std::time::Duration = std::time::Duration::from_millis(20);
const CLOSE_CHECKS: u32 = 100;

/// Turns on the events the tools rely on for a page: loads and the answers of its requests.
pub(crate) async fn prepare_session(
    client: &Arc<Client>,
    session: &str,
    dialogs: &Dialogs,
) -> Result<(), BrowserError> {
    watch_dialogs(Arc::clone(client), session.to_owned(), Arc::clone(dialogs)).await?;
    // The calls are independent, so they are sent together: a new tab waits for them before it runs.
    // Without the file chooser setting the browser answers every file chooser on its own, and the
    // page gets no file dialog event. The tools never choose a file, so the chooser is refused here.
    tokio::try_join!(
        client.call_in(session, "Page.enable", json!({})),
        client.call_in(session, "DOM.enable", json!({})),
        client.call_in(session, "Network.enable", json!({})),
        client.call_in(session, "Page.setInterceptFileChooserDialog", json!({ "enabled": true })),
    )?;
    Ok(())
}

/// Dismisses the dialogs of one page (alert, confirm, prompt, beforeunload). A page that has a
/// dialog open answers no call, so an answered dialog is closed here without accepting it, and its
/// text is kept for the model as page data. The watcher ends when the page is detached.
async fn watch_dialogs(
    client: Arc<Client>,
    session: String,
    dialogs: Dialogs,
) -> Result<(), CdpError> {
    // Subscribed before the page is enabled, so that no dialog of the page is missed.
    let mut events = client.subscribe().await?;
    tokio::spawn(async move {
        loop {
            let event = match events.next().await {
                Ok(event) => event,
                // Missed events are not the end: the next one may be a dialog.
                Err(CdpError::EventsMissed(_)) => continue,
                Err(_) => break,
            };
            if event.method == "Target.detachedFromTarget"
                && event.params["sessionId"] == session.as_str()
            {
                break;
            }
            if event.method != "Page.javascriptDialogOpening"
                || event.session_id.as_deref() != Some(session.as_str())
            {
                continue;
            }
            let kind = event.params["type"].as_str().unwrap_or("dialog");
            let text: String = event.params["message"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(DIALOG_TEXT_MAX)
                .collect();
            if let Ok(mut list) = dialogs.lock() {
                list.push(format!("{kind} {text:?}"));
            }
            let _ = client
                .call_in(&session, "Page.handleJavaScriptDialog", json!({ "accept": false }))
                .await;
        }
    });
    Ok(())
}

fn text_field(answer: &Value, key: &str) -> Result<String, BrowserError> {
    answer[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| BrowserError::Protocol(format!("no {key} in the answer")))
}

#[cfg(test)]
mod file_chooser_tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    use serde_json::json;
    use yukioshi_agent_supervisor::Supervisor;

    use super::*;
    use crate::session::{DEFAULT_MAX_DOWNLOAD_BYTES, Options};
    use crate::tools;

    /// A page with a file input that the button opens. A chosen file would show as "changed".
    const UPLOAD: &str = r#"<!doctype html><title>Upload</title><h1>Upload</h1>
<input type="file" id="f" aria-label="Pick file" style="display:none">
<button id="choose" onclick="document.getElementById('f').click()">Choose file</button>
<p id="state">none</p>
<script>document.getElementById('f').addEventListener('change', function () {
  document.getElementById('state').textContent = 'changed';
});</script>"#;

    /// A page with a button that opens the upload page in a pop-up.
    const OPENER: &str = r#"<!doctype html><title>Opener</title><h1>Opener</h1>
<button id="open" onclick="window.open('/upload')">Open upload</button>"#;

    /// A page whose button opens an alert. Until the alert is answered the page answers no call.
    const DIALOG: &str = r#"<!doctype html><title>Dialog</title><h1>Dialog</h1>
<button id="warn" onclick="alert('Pay now')">Warn</button>"#;

    /// Answers the requests on 127.0.0.1 only: the upload page, the dialog page, or the opener for
    /// any other path.
    fn serve() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a free test port");
        let port = listener.local_addr().expect("the port is known").port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut request = [0u8; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                let body = if request[..read].starts_with(b"GET /upload") {
                    UPLOAD
                } else if request[..read].starts_with(b"GET /dialog") {
                    DIALOG
                } else {
                    OPENER
                };
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body.as_bytes());
            }
        });
        port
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

    /// Starts a headless browser with the test port granted.
    async fn start(state: &std::path::Path, port: u16) -> (Supervisor, Browser) {
        let supervisor = Supervisor::start_for_pipes(state.to_path_buf()).expect("state folder");
        let options = Options {
            program: None,
            headless: true,
            public_web: false,
            max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
            environment: Default::default(),
        };
        let browser =
            Browser::start(&supervisor, state, options).await.expect("a headless browser");
        browser.grant_local("127.0.0.1", port).expect("the test port is granted");
        (supervisor, browser)
    }

    /// Clicks the "Choose file" button of a tab and waits for the browser to report the file
    /// chooser (Page.fileChooserOpened). The browser reports it only with the interception on.
    async fn choose_file(browser: &mut Browser, tab: u32, reference: u64) {
        let mut events = browser.client.subscribe().await.expect("events are open");
        tools::run(browser, "click", &json!({ "ref": reference, "tab": tab }))
            .await
            .expect("click answers");
        let chooser = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                match events.next().await {
                    Ok(event) if event.method == "Page.fileChooserOpened" => return true,
                    Ok(_) => {}
                    Err(_) => return false,
                }
            }
        })
        .await;
        assert_eq!(chooser, Ok(true), "the file chooser was not intercepted");
    }

    /// A file chooser opened by a click on the page is intercepted, and the page gets no file.
    #[tokio::test]
    async fn a_file_chooser_is_intercepted_and_no_file_is_handed_over() {
        let state = tempfile::tempdir().expect("temp folder");
        let port = serve();
        let (_supervisor, mut browser) = start(state.path(), port).await;
        let page = tools::run(
            &mut browser,
            "open",
            &json!({ "url": format!("http://127.0.0.1:{port}/upload") }),
        )
        .await
        .expect("the page opens");
        let tab = browser.tabs.list().iter().map(|tab| tab.number).max().expect("a tab");
        choose_file(&mut browser, tab, element(&page, "button \"Choose file\"")).await;
        let after = tools::run(&mut browser, "read", &json!({})).await.expect("read answers");
        assert!(!after.contains("changed"), "the page got a file:\n{after}");
    }

    /// An alert opened by a click does not hang the tab: it is dismissed, and the next answer says so.
    #[tokio::test]
    async fn a_dialog_is_dismissed_and_the_tab_keeps_working() {
        let state = tempfile::tempdir().expect("temp folder");
        let port = serve();
        let (_supervisor, mut browser) = start(state.path(), port).await;
        let page = tools::run(
            &mut browser,
            "open",
            &json!({ "url": format!("http://127.0.0.1:{port}/dialog") }),
        )
        .await
        .expect("the page opens");
        let warn = element(&page, "button \"Warn\"");
        let clicked = tokio::time::timeout(
            Duration::from_secs(20),
            tools::run(&mut browser, "click", &json!({ "ref": warn })),
        )
        .await;
        let clicked = clicked.expect("the open alert hung the tab").expect("click answers");
        // The dialog is reported on the first answer that follows it: the click or the read.
        let after = tools::run(&mut browser, "read", &json!({})).await.expect("read answers");
        let report = format!("{clicked}\n{after}");
        assert!(report.contains("Pay now"), "the dismissed dialog is not reported:\n{report}");
        assert!(report.contains("dismissed without an answer"), "no notice:\n{report}");
    }

    /// The same for a file chooser in a pop-up: the pop-up is adopted as a tab, and its chooser
    /// is intercepted too.
    #[tokio::test]
    async fn a_file_chooser_in_a_popup_is_intercepted_and_no_file_is_handed_over() {
        let state = tempfile::tempdir().expect("temp folder");
        let port = serve();
        let (_supervisor, mut browser) = start(state.path(), port).await;
        let url = json!({ "url": format!("http://127.0.0.1:{port}/") });
        let page = tools::run(&mut browser, "open", &url).await.expect("the page opens");
        let opener = element(&page, "button \"Open upload\"");
        tools::run(&mut browser, "click", &json!({ "ref": opener })).await.expect("click answers");
        // Listing the tabs adopts the pop-up, which gets the same session settings as any tab.
        tools::run(&mut browser, "tabs", &json!({})).await.expect("tabs answer");
        let popup = browser.tabs.list().iter().map(|tab| tab.number).max().expect("a tab");
        let read = tools::run(&mut browser, "read", &json!({ "tab": popup })).await.expect("read");
        choose_file(&mut browser, popup, element(&read, "button \"Choose file\"")).await;
        let after = tools::run(&mut browser, "read", &json!({ "tab": popup })).await.expect("read");
        assert!(!after.contains("changed"), "the pop-up got a file:\n{after}");
    }
}

#[cfg(test)]
mod close_tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::cdp::fake::{FakeBrowser, fake_browser};

    /// A browser that answers every request. Its page is listed while `listed` is true.
    async fn serve(mut browser: FakeBrowser, listed: bool) {
        loop {
            let request = browser.next_request().await;
            let infos =
                if listed { json!([{ "targetId": "page-1", "type": "page" }]) } else { json!([]) };
            let answer = match request["method"].as_str() {
                Some("Target.getTargets") => json!({ "targetInfos": infos }),
                _ => json!({}),
            };
            browser.send(json!({ "id": request["id"], "result": answer })).await;
        }
    }

    fn one_tab() -> Tabs {
        let mut tabs = Tabs::default();
        tabs.add("page-1".to_string(), "session-1".to_string());
        tabs
    }

    /// A page the browser still lists after the wait is not dropped: it would be adopted again later
    /// under a new number while it is open.
    #[tokio::test]
    async fn a_tab_the_browser_still_lists_is_kept() {
        let (client, browser) = fake_browser(Duration::from_secs(10));
        let server = tokio::spawn(serve(browser, true));
        let mut tabs = one_tab();
        let result = close_in(&client, &mut tabs, 1).await;
        server.abort();
        assert!(result.is_err(), "a tab that did not close is reported as not closed");
        assert_eq!(tabs.list().len(), 1, "the tab is still in the list");
    }

    #[tokio::test]
    async fn a_tab_that_closed_is_removed() {
        let (client, browser) = fake_browser(Duration::from_secs(10));
        let server = tokio::spawn(serve(browser, false));
        let mut tabs = one_tab();
        let result = close_in(&client, &mut tabs, 1).await;
        server.abort();
        assert!(result.is_ok());
        assert!(tabs.list().is_empty());
    }
}
