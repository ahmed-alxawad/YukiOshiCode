//! Size limit for downloads. Chromium reports the progress of each download to the client; a
//! download that grows past the limit is cancelled and its file is deleted, so that a page cannot
//! fill the session folder. A download that starts outside a call the user approved is cancelled
//! at once. The model is told about both through `Browser::refused_downloads`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::cdp::{CdpError, Client, Events};

/// Downloads that were cancelled for their size, as file names, in the order they were refused.
pub type Refused = Arc<Mutex<Vec<String>>>;

/// Watches the downloads of the browser. A download that starts while `approved` is false is
/// cancelled; one that grows past `limit` bytes is cancelled too. Runs until the browser connection closes.
/// It subscribes before it returns, so that no event of a download started later is missed.
pub async fn watch(
    client: Arc<Client>,
    folder: PathBuf,
    limit: u64,
    refused: Refused,
    approved: Arc<AtomicBool>,
) -> Result<(), CdpError> {
    let events = client.subscribe().await?;
    tokio::spawn(run(client, events, folder, limit, refused, approved));
    Ok(())
}

/// A download that the watcher has seen start and has not seen end yet.
struct Download {
    /// Chromium names a download by the guid of its start event; progress events carry only the guid.
    guid: String,
    /// The file name in the download folder. Empty when the page gave none.
    name: String,
    /// Set once the download is refused. It is cancelled, and its file is removed when it ends.
    refused: bool,
}

/// Handles the download events until the events end.
async fn run(
    client: Arc<Client>,
    mut events: Events,
    folder: PathBuf,
    limit: u64,
    refused: Refused,
    approved: Arc<AtomicBool>,
) {
    let mut downloads: Vec<Download> = Vec::new();
    // Set once events were lost: a download may have started unseen, so downloads are denied
    // from then on and every progress event of a download that is not known is cancelled.
    let mut lost = false;
    loop {
        let event = match events.next().await {
            Ok(event) => event,
            Err(CdpError::EventsMissed(_)) => {
                lost = true;
                let _ =
                    client.call("Browser.setDownloadBehavior", json!({ "behavior": "deny" })).await;
                continue;
            }
            // The connection is gone: nothing more can be cancelled.
            Err(_) => break,
        };
        match event.method.as_str() {
            "Browser.downloadWillBegin" => {
                let guid = text(&event.params, "guid");
                if guid.is_empty() {
                    continue;
                }
                let name = file_name(&text(&event.params, "suggestedFilename"));
                // An approval covers one download: the first that starts during the approved
                // call. A later one, from the same page or another, needs its own approval.
                let covered = approved.swap(false, Ordering::SeqCst);
                // A download without a usable name is never kept: it cannot be approved or sized.
                let refuse = name.is_empty() || !covered;
                // Not started by a call the user approved: cancelled before any byte is kept.
                if refuse {
                    cancel(&client, &guid).await;
                }
                downloads.push(Download { guid: guid.clone(), name, refused: refuse });
            }
            "Browser.downloadProgress" => {
                let guid = text(&event.params, "guid");
                let received = event.params["receivedBytes"].as_u64().unwrap_or(0);
                let total = event.params["totalBytes"].as_u64().unwrap_or(0);
                let over = received.max(total) > limit;
                let index = match downloads.iter().position(|d| d.guid == guid) {
                    Some(index) => index,
                    None if lost => {
                        // It may have started unseen: refused, as one that was not approved.
                        cancel(&client, &guid).await;
                        downloads.push(Download {
                            guid: guid.clone(),
                            name: String::new(),
                            refused: true,
                        });
                        downloads.len() - 1
                    }
                    None => continue,
                };
                if over && !downloads[index].refused {
                    downloads[index].refused = true;
                    cancel(&client, &guid).await;
                }
                if !matches!(text(&event.params, "state").as_str(), "completed" | "canceled") {
                    continue;
                }
                // Chromium may write the file until the download ends, after a cancel was
                // answered. So a refused file is removed here, when it ends, and only then is
                // the refusal reported.
                let download = downloads.swap_remove(index);
                if download.refused {
                    remove_ended(&folder, &download.name, &event.params);
                    let shown =
                        if download.name.is_empty() { UNNAMED.to_owned() } else { download.name };
                    record(&refused, shown);
                }
            }
            _ => {}
        }
    }
}

/// Cancels a download. Browser.cancelDownload finds a download only in the browser context it
/// names, and the downloads of a granted address are in their own context: each context is tried.
async fn cancel(client: &Client, guid: &str) {
    let listed = client.call("Target.getBrowserContexts", json!({})).await.unwrap_or_default();
    let contexts = listed["browserContextIds"].as_array().cloned().unwrap_or_default();
    let mut tries = vec![json!({ "guid": guid })];
    tries.extend(contexts.iter().map(|id| json!({ "guid": guid, "browserContextId": id })));
    for params in tries {
        if client.call("Browser.cancelDownload", params).await.is_ok() {
            return;
        }
    }
}

/// How a download with no usable file name is shown to the model.
const UNNAMED: &str = "(download without a file name)";

/// Keeps a refused name for the model. The name is cut short: it comes from the page.
fn record(refused: &Refused, name: String) {
    if let Ok(mut list) = refused.lock() {
        list.push(name.chars().take(MAX_SHOWN_NAME).collect());
    }
}

const MAX_SHOWN_NAME: usize = 80;

/// The name the file gets in the download folder. Only the last part of the suggested name is
/// used, so that a page cannot choose a folder.
fn file_name(suggested: &str) -> String {
    match suggested.rsplit(['/', '\\']).next().unwrap_or("") {
        "." | ".." => String::new(),
        name => name.to_string(),
    }
}

/// Deletes the file of a refused download that has ended: the file Chromium reports, and the
/// file under the name the page gave.
fn remove_ended(folder: &Path, name: &str, params: &Value) {
    if let Some(path) = params["filePath"].as_str() {
        let _ = std::fs::remove_file(path);
    }
    if !name.is_empty() {
        remove_partial(folder, name);
    }
}

/// Deletes the file and the partial file that Chromium writes while a download runs.
fn remove_partial(folder: &Path, name: &str) {
    for candidate in [name.to_string(), format!("{name}.crdownload")] {
        let _ = std::fs::remove_file(folder.join(candidate));
    }
}

fn text(params: &Value, key: &str) -> String {
    params[key].as_str().unwrap_or("").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_only_the_last_part() {
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name("a\\b.txt"), "b.txt");
        assert_eq!(file_name("note.txt"), "note.txt");
    }

    /// A name that leaves no file name (empty, a folder, or "." and "..") must not pass as one.
    #[test]
    fn names_without_a_file_are_empty() {
        assert_eq!(file_name(""), "");
        assert_eq!(file_name("docs/"), "");
        assert_eq!(file_name("docs\\"), "");
        assert_eq!(file_name(".."), "");
        assert_eq!(file_name("a/."), "");
    }
}

#[cfg(test)]
mod watch_tests {
    use std::time::Duration;

    use tokio::sync::broadcast;

    use super::*;
    use crate::cdp::CdpEvent;
    use crate::cdp::fake::{FakeBrowser, fake_browser};

    const LIMIT: u64 = 100 * 1024 * 1024;

    fn event(method: &str, params: Value) -> CdpEvent {
        CdpEvent { session_id: None, method: method.to_string(), params }
    }

    /// Takes the next request the watcher sends and answers it. Fails if it sends none in time.
    async fn next_answered(browser: &mut FakeBrowser) -> Value {
        let request = tokio::time::timeout(Duration::from_secs(5), browser.next_request())
            .await
            .expect("the watcher sends a request");
        browser.send(json!({ "id": request["id"], "result": {} })).await;
        request
    }

    /// Answers the requests of the watcher until one cancels a download, and returns that request.
    async fn next_cancel(browser: &mut FakeBrowser) -> Value {
        loop {
            let request = next_answered(browser).await;
            if request["method"] == "Browser.cancelDownload" {
                return request;
            }
        }
    }

    /// Starts the watcher on the events of `channel`; its requests go to the fake browser.
    fn start(
        client: Arc<Client>,
        channel: &broadcast::Sender<CdpEvent>,
        folder: &Path,
        approved: &Arc<AtomicBool>,
        refused: &Refused,
    ) {
        let events = Events::from_receiver(channel.subscribe());
        tokio::spawn(run(
            client,
            events,
            folder.to_path_buf(),
            LIMIT,
            Arc::clone(refused),
            Arc::clone(approved),
        ));
    }

    /// Waits until `name` is in the refusals, for up to five seconds.
    async fn told(refused: &Refused, name: &str) -> bool {
        for _ in 0..500 {
            if refused.lock().unwrap().iter().any(|shown| shown == name) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// An approval covers one download: the first that starts in the approved call is kept, a later
    /// one is cancelled. Without that, the second download of a call would run unchecked.
    #[tokio::test]
    async fn an_approval_covers_one_download_only() {
        let folder = tempfile::tempdir().unwrap();
        let (client, mut browser) = fake_browser(Duration::from_secs(10));
        let (channel, _) = broadcast::channel(16);
        let approved = Arc::new(AtomicBool::new(true));
        start(Arc::new(client), &channel, folder.path(), &approved, &Refused::default());

        let begin = |guid: &str, name: &str| {
            event("Browser.downloadWillBegin", json!({ "guid": guid, "suggestedFilename": name }))
        };
        channel.send(begin("first", "one.txt")).unwrap();
        channel.send(begin("second", "two.txt")).unwrap();

        // The first download is not cancelled, so the cancel is for the second one.
        let cancelled = next_cancel(&mut browser).await;
        assert_eq!(cancelled["params"]["guid"], "second");
        assert!(!approved.load(Ordering::SeqCst), "the approval is used up");
    }

    /// Events were lost (the subscriber fell behind). The watcher goes on: it denies downloads from
    /// then on, and cancels a download that it never saw start.
    #[tokio::test]
    async fn the_watch_goes_on_after_events_were_missed() {
        let folder = tempfile::tempdir().unwrap();
        let (client, mut browser) = fake_browser(Duration::from_secs(10));
        // A channel of 2 that is sent 5 events before the watcher reads any: it misses some.
        let (channel, _) = broadcast::channel(2);
        let approved = Arc::new(AtomicBool::new(false));
        start(Arc::new(client), &channel, folder.path(), &approved, &Refused::default());
        for _ in 0..5 {
            channel.send(event("Page.frameNavigated", json!({}))).unwrap();
        }
        let denied = next_answered(&mut browser).await;
        assert_eq!(denied["method"], "Browser.setDownloadBehavior");
        assert_eq!(denied["params"]["behavior"], "deny");
        // Let the watcher read the events that are left, so that the progress below is not lost too.
        tokio::time::sleep(Duration::from_millis(50)).await;

        // A download the watcher never saw start: it is cancelled. The lost events may be reported
        // again on the way, and each report is answered with another deny.
        channel
            .send(event(
                "Browser.downloadProgress",
                json!({ "guid": "unseen", "receivedBytes": 10, "totalBytes": 20 }),
            ))
            .unwrap();
        let cancelled = next_cancel(&mut browser).await;
        assert_eq!(cancelled["params"]["guid"], "unseen");
    }

    /// Chromium writes a refused download's file until the download ends, even after the cancel
    /// was answered. The file must go when the download ends, and the refusal is reported then.
    /// Before, the file was removed at the cancel and then written, and it stayed.
    #[tokio::test]
    async fn a_refused_download_is_removed_when_it_ends() {
        let folder = tempfile::tempdir().unwrap();
        let (client, mut browser) = fake_browser(Duration::from_secs(10));
        let (channel, _) = broadcast::channel(16);
        let approved = Arc::new(AtomicBool::new(true));
        let refused = Refused::default();
        start(Arc::new(client), &channel, folder.path(), &approved, &refused);

        channel
            .send(event(
                "Browser.downloadWillBegin",
                json!({ "guid": "big", "suggestedFilename": "big.bin" }),
            ))
            .unwrap();
        channel
            .send(event(
                "Browser.downloadProgress",
                json!({ "guid": "big", "receivedBytes": 0, "totalBytes": LIMIT + 1, "state": "inProgress" }),
            ))
            .unwrap();
        next_cancel(&mut browser).await;
        // The cancel was answered; the file is written after it.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let file = folder.path().join("big.bin");
        std::fs::write(&file, b"x").unwrap();
        channel
            .send(event(
                "Browser.downloadProgress",
                json!({
                    "guid": "big", "receivedBytes": LIMIT + 1, "totalBytes": LIMIT + 1,
                    "state": "completed", "filePath": file.display().to_string(),
                }),
            ))
            .unwrap();

        assert!(told(&refused, "big.bin").await, "the refusal was not reported");
        assert!(!file.exists(), "the file of the refused download stayed");
    }

    /// The cancel names each browser context in turn: the download may be in the context of a
    /// granted address, which the default context does not know.
    #[tokio::test]
    async fn a_cancel_tries_the_browser_contexts() {
        let folder = tempfile::tempdir().unwrap();
        let (client, mut browser) = fake_browser(Duration::from_secs(10));
        let (channel, _) = broadcast::channel(16);
        let approved = Arc::new(AtomicBool::new(false));
        start(Arc::new(client), &channel, folder.path(), &approved, &Refused::default());
        channel
            .send(event(
                "Browser.downloadWillBegin",
                json!({ "guid": "lane", "suggestedFilename": "x.bin" }),
            ))
            .unwrap();

        let listed = tokio::time::timeout(Duration::from_secs(5), browser.next_request())
            .await
            .expect("the watcher lists the contexts");
        assert_eq!(listed["method"], "Target.getBrowserContexts");
        browser
            .send(json!({ "id": listed["id"], "result": { "browserContextIds": ["lane"] } }))
            .await;
        // The default context does not know the download: Chromium refuses the cancel there.
        let default = browser.next_request().await;
        assert_eq!(default["method"], "Browser.cancelDownload");
        assert!(default["params"].get("browserContextId").is_none());
        browser
            .send(json!({
                "id": default["id"],
                "error": { "code": -32602, "message": "No download item found for the given GUID" },
            }))
            .await;
        let lane = browser.next_request().await;
        assert_eq!(lane["method"], "Browser.cancelDownload");
        assert_eq!(lane["params"]["browserContextId"], "lane");
    }
}
