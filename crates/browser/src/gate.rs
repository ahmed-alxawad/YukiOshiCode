//! Decides which navigations a page may make, and holds every page until that is in place.
//!
//! Each browser context has one rule. A tab of a granted local address lives in a context of its
//! own, whose proxy reaches that address only; its top page stays on that address. A tab of a
//! granted public address also has a context of its own, but is a public tab. The public tabs
//! live in the public context, whose proxy never reaches a loopback, private or link-local address.
//! A navigation of a page is a Document request: it is checked here before it leaves, so a link, a
//! redirect, a form or a pop-up to an address without a grant is stopped, and a public page never
//! goes to a local address. Frames are checked the same way and, when not allowed, are not loaded
//! (their host is listed in the outline). Only Document requests are intercepted, which keeps the
//! cost of the checks small.
//!
//! Every page and frame is attached with `waitForDebuggerOnStart`. Its rule is set, its watchers
//! are attached and its requests are checked, and only then does it run. A pop-up is held in the
//! same way, so it cannot load before the check is on.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::cdp::{CdpError, Client, Events};
use crate::contract::{self, Environment};
use crate::error::BrowserError;
use crate::tabs::{self, Dialogs};

/// A host and port, lower case, without brackets around an IPv6 address.
pub type Origin = (String, u16);

/// How many pop-ups may be open at once. A page that opens more has the rest closed at once, so
/// that a page cannot fill the browser with tabs; the model is told when that happens.
pub const MAX_OPEN_POPUPS: usize = 20;

/// What a browser context may navigate to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    /// The public context: any address the user granted, and no other local address.
    Public,
    /// The context of one granted address: a local address's pages stay on that address (a
    /// public address's pages are public, see `navigation`).
    Granted(Origin),
}

/// The answer for one request.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// A navigation that is stopped; the text tells the model what to do, and is shown to it.
    Refuse(String),
    /// A frame that is not loaded. Only the page outline says so, with the host.
    NotLoaded,
}

/// A page or frame that was attached and is ready: its tab or pop-up.
#[derive(Debug, PartialEq, Eq)]
pub struct Adopted {
    pub target: String,
    pub session: String,
}

/// Normalizes a host and port into an origin key, the same way for grants and for addresses.
pub fn origin_key(host: &str, port: u16) -> Origin {
    let host = host.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.');
    (host.to_ascii_lowercase(), port)
}

/// The verdict for one Document request. `top` is true for the top page of a tab or pop-up.
/// `granted` tells whether the user granted an address; `local` tells whether a host name is a
/// local address (see `Policy::named_as_local`).
///
/// A tab of a granted local address stays on that address. A public tab (a public address in the
/// public context, or a granted public address with a context of its own) may go to any granted
/// public address, and never to a local one, even a granted one. A frame that is not allowed is not
/// loaded and is not reported as a stopped navigation.
pub fn decide(
    rule: &Rule,
    top: bool,
    url: &str,
    granted: &dyn Fn(&Origin) -> bool,
    local: &dyn Fn(&str) -> bool,
) -> Verdict {
    match navigation(rule, top, url, granted, local) {
        Verdict::Refuse(_) if !top => Verdict::NotLoaded,
        verdict => verdict,
    }
}

fn navigation(
    rule: &Rule,
    top: bool,
    url: &str,
    granted: &dyn Fn(&Origin) -> bool,
    local: &dyn Fn(&str) -> bool,
) -> Verdict {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        // A page of its own, with no address on the network: about, data and blob documents.
        return if ["about:", "data:", "blob:"].iter().any(|scheme| url.starts_with(scheme)) {
            Verdict::Allow
        } else {
            Verdict::Refuse(format!("{:?} is not an address a page may open", scheme_of(url)))
        };
    }
    let Ok((host, port)) = contract::open_target(url) else {
        return Verdict::Refuse("the address is not a plain web address".to_owned());
    };
    let target = origin_key(&host, port);
    let text = format!("{:?}", format!("{}:{}", target.0, target.1));
    let granted_now = granted(&target);
    let local_now = local(&target.0);
    // A tab of a granted public address has a context of its own, like a tab of a local one, but it
    // is a public tab: it goes on to granted public addresses, and never to a local one.
    let rule = match rule {
        Rule::Granted(own) if !local(&own.0) => &Rule::Public,
        other => other,
    };
    let not_granted = || {
        Verdict::Refuse(format!(
            "{text} is not granted: it needs the same permission as open, which asks first"
        ))
    };
    match rule {
        Rule::Granted(own) if *own == target => Verdict::Allow,
        // A frame of a granted public address loads; the page's own address is the only local one.
        Rule::Granted(_) if !top && granted_now && !local_now => Verdict::Allow,
        Rule::Granted(_) if top && !granted_now => not_granted(),
        // Local to anything else, public included, is stopped. The model asks with open, which asks the user.
        Rule::Granted(own) => Verdict::Refuse(format!(
            "{text} is not the address of this page ({}:{}); a granted address opens in a tab of its own, so open it with open",
            own.0, own.1
        )),
        Rule::Public if local_now => {
            if granted_now {
                // Never, not even granted: a public page reaches no local address.
                Verdict::Refuse(format!(
                    "{text} is a local address: a page of a public address may not open it; open it with open"
                ))
            } else {
                not_granted()
            }
        }
        Rule::Public if granted_now => Verdict::Allow,
        Rule::Public => not_granted(),
    }
}

fn scheme_of(url: &str) -> &str {
    url.split_once(':').map_or("", |(scheme, _)| scheme)
}

/// What the gate knows about one attached page or frame.
#[derive(Clone)]
struct Attached {
    rule: Rule,
    /// True for a tab or pop-up: its main frame has the same id as its target.
    page: bool,
    /// True for a pop-up: a page that another page opened. Counted against `MAX_OPEN_POPUPS`.
    popup: bool,
    target: String,
    /// Set while the warm-up of a context answers the proxy's challenge itself.
    warming: bool,
    /// The session the frame was attached under: the page it is in, or a frame of that page.
    parent: Option<String>,
}

/// Frames that are not loaded are listed in the outline of their page; this is the most a page
/// can nest and still be followed up to its tab.
const MAX_FRAME_DEPTH: usize = 32;
/// The longest host shown in an outline line.
const MAX_HOST_CHARS: usize = 64;

struct Shared {
    /// Whether a host name is a local address. See `decide`.
    local: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    /// The time zone, language and window size that every page and frame is set up with.
    environment: Environment,
    rules: Mutex<HashMap<String, Rule>>,
    granted: Mutex<BTreeSet<Origin>>,
    attached: Mutex<HashMap<String, Attached>>,
    /// The stopped navigations, with the session of the page that tried them.
    refusals: Mutex<Vec<(String, String)>>,
    /// Hosts of the frames that were not loaded, per tab (its page session).
    frames: Mutex<HashMap<String, BTreeSet<String>>>,
}

impl Shared {
    fn new(local: Arc<dyn Fn(&str) -> bool + Send + Sync>, environment: Environment) -> Self {
        Self {
            local,
            environment,
            rules: Mutex::default(),
            granted: Mutex::default(),
            attached: Mutex::default(),
            refusals: Mutex::default(),
            frames: Mutex::default(),
        }
    }

    fn is_granted(&self, origin: &Origin) -> bool {
        self.granted.lock().map(|set| set.contains(origin)).unwrap_or(false)
    }

    fn rule(&self, context: &str) -> Option<Rule> {
        self.rules.lock().ok().and_then(|rules| rules.get(context).cloned())
    }

    fn attached(&self, session: &str) -> Option<Attached> {
        self.attached.lock().ok().and_then(|map| map.get(session).cloned())
    }

    /// The tab a session belongs to: the session itself for a page, or the page a frame is in.
    fn top_session(&self, session: &str) -> String {
        let Ok(map) = self.attached.lock() else { return session.to_owned() };
        let mut current = session.to_owned();
        for _ in 0..MAX_FRAME_DEPTH {
            match map.get(&current) {
                Some(frame) if !frame.page => match &frame.parent {
                    Some(parent) => current = parent.clone(),
                    None => break,
                },
                _ => break,
            }
        }
        current
    }

    fn note_frame(&self, top: &str, url: &str) {
        if let Ok(mut frames) = self.frames.lock() {
            frames.entry(top.to_owned()).or_default().insert(shown_host(url));
        }
    }

    /// A page that loads again starts with no frame notes: its frames are checked again.
    fn clear_frames(&self, top: &str) {
        if let Ok(mut frames) = self.frames.lock() {
            frames.remove(top);
        }
    }

    fn refuse(&self, session: &str, text: String) {
        if let Ok(mut list) = self.refusals.lock() {
            list.push((session.to_owned(), text));
        }
    }

    /// Records a page that is about to run, unless it is a pop-up and the pop-ups already open
    /// are at the cap. The count and the record are one step under the lock, so pop-ups that
    /// arrive together cannot pass the cap together. Returns false when the page must be closed.
    fn admit(&self, session: &str, page: Attached) -> bool {
        let Ok(mut map) = self.attached.lock() else { return false };
        if page.popup && map.values().filter(|open| open.popup).count() >= MAX_OPEN_POPUPS {
            return false;
        }
        map.insert(session.to_owned(), page);
        true
    }
}

/// The gate of one browser: the rules, the checks, and the stream of pages that are ready.
pub struct Gate {
    shared: Arc<Shared>,
    adopted: mpsc::UnboundedReceiver<Adopted>,
}

impl Gate {
    /// Turns on automatic attachment for every page, pop-up and frame of the browser. Events of
    /// the browser connection are read from now on, by a task of the gate. `local` tells whether
    /// a host name is a local address.
    pub async fn start(
        client: Arc<Client>,
        dialogs: Dialogs,
        local: Arc<dyn Fn(&str) -> bool + Send + Sync>,
        environment: Environment,
    ) -> Result<Self, CdpError> {
        let shared = Arc::new(Shared::new(local, environment));
        let (sender, adopted) = mpsc::unbounded_channel();
        let events = client.subscribe().await?;
        tokio::spawn(run(client.clone(), Arc::clone(&shared), dialogs, sender, events));
        client
            .call(
                "Target.setAutoAttach",
                json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
            )
            .await?;
        Ok(Self { shared, adopted })
    }

    /// Sets the rule of a browser context. A target in a context without a rule is closed.
    pub fn set_rule(&self, context: &str, rule: Rule) {
        if let Ok(mut rules) = self.shared.rules.lock() {
            rules.insert(context.to_owned(), rule);
        }
    }

    /// Lets the pages of the browser go to this origin, as the user approved it.
    pub fn allow(&self, origin: Origin) {
        if let Ok(mut set) = self.shared.granted.lock() {
            set.insert(origin);
        }
    }

    pub fn is_granted(&self, origin: &Origin) -> bool {
        self.shared.is_granted(origin)
    }

    /// Marks a page whose challenges its owner answers; the gate leaves its requests alone.
    pub fn warming(&self, session: &str) {
        if let Ok(mut map) = self.shared.attached.lock()
            && let Some(page) = map.get_mut(session)
        {
            page.warming = true;
        }
    }

    /// The next page that is attached and ready. None when the browser connection has ended.
    pub async fn next_ready(&mut self) -> Option<Adopted> {
        self.adopted.recv().await
    }

    /// The next page that is ready, if one is waiting now.
    pub fn try_next_ready(&mut self) -> Option<Adopted> {
        self.adopted.try_recv().ok()
    }

    /// Returns the refusals that no answer has reported yet, and forgets them.
    pub fn take_refusals(&self) -> Vec<String> {
        self.shared
            .refusals
            .lock()
            .map(|mut list| std::mem::take(&mut *list).into_iter().map(|(_, text)| text).collect())
            .unwrap_or_default()
    }

    /// The lines that tell the model about the frames of a tab that were not loaded.
    pub fn frame_lines(&self, session: &str) -> Vec<String> {
        let top = self.shared.top_session(session);
        self.shared
            .frames
            .lock()
            .map(|frames| {
                frames
                    .get(&top)
                    .into_iter()
                    .flatten()
                    .map(|host| format!("frame from {host} not loaded"))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the refusals of one page, and forgets them. Other pages keep theirs.
    pub fn take_refusals_of(&self, session: &str) -> Vec<String> {
        let Ok(mut list) = self.shared.refusals.lock() else { return Vec::new() };
        let (mine, rest): (Vec<_>, Vec<_>) =
            std::mem::take(&mut *list).into_iter().partition(|(owner, _)| owner == session);
        *list = rest;
        mine.into_iter().map(|(_, text)| text).collect()
    }
}

/// The task that reads the events of the browser connection.
async fn run(
    client: Arc<Client>,
    shared: Arc<Shared>,
    dialogs: Dialogs,
    ready: mpsc::UnboundedSender<Adopted>,
    mut events: Events,
) {
    loop {
        let event = match events.next().await {
            Ok(event) => event,
            // Missed events: a request that was paused in them stays paused, so its page waits.
            // That is a refusal in effect; the page is never let through unchecked.
            Err(CdpError::EventsMissed(_)) => continue,
            Err(_) => return,
        };
        match event.method.as_str() {
            "Target.attachedToTarget" => {
                let params = event.params.clone();
                // A frame in another process is attached under the page it is in.
                let parent = event.session_id.clone();
                tokio::spawn(attach(
                    Arc::clone(&client),
                    Arc::clone(&shared),
                    Arc::clone(&dialogs),
                    ready.clone(),
                    (params, parent),
                ));
            }
            "Target.detachedFromTarget" => {
                if let Some(session) = event.params["sessionId"].as_str()
                    && let Ok(mut map) = shared.attached.lock()
                {
                    map.remove(session);
                }
            }
            "Fetch.requestPaused" => {
                let client = Arc::clone(&client);
                let shared = Arc::clone(&shared);
                tokio::spawn(check(client, shared, event.session_id.clone(), event.params.clone()));
            }
            _ => {}
        }
    }
}

/// Sets up one attached target and releases it. Nothing runs before the rule, the watchers and
/// the request check are in place; a target whose set-up fails is closed, never released.
async fn attach(
    client: Arc<Client>,
    shared: Arc<Shared>,
    dialogs: Dialogs,
    ready: mpsc::UnboundedSender<Adopted>,
    (params, parent): (Value, Option<String>),
) {
    let Some(session) = params["sessionId"].as_str().map(str::to_owned) else { return };
    let info = &params["targetInfo"];
    let target = info["targetId"].as_str().unwrap_or_default().to_owned();
    let kind = info["type"].as_str().unwrap_or_default().to_owned();
    let waiting = params["waitingForDebugger"] == true;
    let release = |client: Arc<Client>, session: String| async move {
        if waiting {
            let _ = client.call_in(&session, "Runtime.runIfWaitingForDebugger", json!({})).await;
        }
    };
    // Workers and other targets that are not pages or frames run as they are: their requests go
    // through the proxy of their context, like every other request of the page that made them.
    if !matches!(kind.as_str(), "page" | "iframe") {
        release(client, session).await;
        return;
    }
    let context = info["browserContextId"].as_str().unwrap_or_default();
    let Some(rule) = shared.rule(context) else {
        // A page in a context the browser did not make: it is closed, and never released.
        close(&client, &session, &target, &kind).await;
        return;
    };
    let popup = kind == "page" && !info["openerId"].as_str().unwrap_or_default().is_empty();
    let page = Attached {
        rule,
        page: kind == "page",
        popup,
        target: target.clone(),
        warming: false,
        parent,
    };
    if !shared.admit(&session, page) {
        // Told on the next answer of any call. A pop-up that is closed makes room for another.
        shared.refuse(
            "",
            format!(
                "a pop-up was closed at once: {MAX_OPEN_POPUPS} pop-ups are already open; \
                 close one with close to let the page open another"
            ),
        );
        // It is resumed before it is closed: in testing, closing a paused pop-up left the next input
        // of the page that opened it without an answer.
        release(Arc::clone(&client), session.clone()).await;
        close(&client, &session, &target, &kind).await;
        return;
    }
    let ok = set_up(&client, &dialogs, &session, &kind, &shared.environment).await.is_ok();
    if !ok {
        close(&client, &session, &target, &kind).await;
        return;
    }
    release(Arc::clone(&client), session.clone()).await;
    if kind == "page" {
        let _ = ready.send(Adopted { target, session });
    }
}

/// The settings of a page or frame that the browser needs before it may run.
async fn set_up(
    client: &Arc<Client>,
    dialogs: &Dialogs,
    session: &str,
    kind: &str,
    environment: &Environment,
) -> Result<(), BrowserError> {
    // The time zone and language are set for every page and frame, pop-ups included, so that
    // Intl and navigator.language show the user's own values. The window size is set for pages
    // only: a frame takes the size it is given by its page.
    let zone = async {
        if let Some(zone) = &environment.time_zone {
            client
                .call_in(session, "Emulation.setTimezoneOverride", json!({ "timezoneId": zone }))
                .await?;
        }
        Ok::<(), BrowserError>(())
    };
    let language = async {
        if let Some(language) = &environment.language {
            client
                .call_in(session, "Emulation.setLocaleOverride", json!({ "locale": language }))
                .await?;
            // navigator.language and the Accept-Language header follow the user agent override, not
            // the locale. The user agent itself is kept as the browser reports it.
            let version = client.call("Browser.getVersion", json!({})).await?;
            client
                .call_in(
                    session,
                    "Network.setUserAgentOverride",
                    json!({ "userAgent": version["userAgent"], "acceptLanguage": language }),
                )
                .await?;
        }
        Ok::<(), BrowserError>(())
    };
    let size = async {
        if kind == "page" {
            client
                .call_in(
                    session,
                    "Emulation.setDeviceMetricsOverride",
                    json!({
                        "width": environment.width,
                        "height": environment.height,
                        "deviceScaleFactor": 0,
                        "mobile": false,
                    }),
                )
                .await?;
        }
        Ok::<(), BrowserError>(())
    };
    // The settings are independent: they are sent together, and the page waits for all.
    let watched = async {
        if kind == "page" { tabs::prepare_session(client, session, dialogs).await } else { Ok(()) }
    };
    // Frames in another process that this page gets are attached under it, held and checked the
    // same way: the setting goes to this session too.
    let children = client.call_in(
        session,
        "Target.setAutoAttach",
        json!({ "autoAttach": true, "waitForDebuggerOnStart": true, "flatten": true }),
    );
    let documents = client.call_in(
        session,
        "Fetch.enable",
        json!({ "patterns": [{ "urlPattern": "*", "resourceType": "Document" }] }),
    );
    // Passkey requests are refused in every page and frame, pop-ups included: see `passkey`.
    let passkeys = client.call_in(
        session,
        "Page.addScriptToEvaluateOnNewDocument",
        json!({ "source": crate::passkey::REFUSAL_SCRIPT }),
    );
    let (watched, children, documents, passkeys, zone, language, size) =
        tokio::join!(watched, children, documents, passkeys, zone, language, size);
    watched?;
    children?;
    documents?;
    passkeys?;
    zone?;
    language?;
    size?;
    Ok(())
}

/// Closes a page that must not run, or detaches a frame. Errors are not reported: the target is
/// gone or going.
async fn close(client: &Arc<Client>, session: &str, target: &str, kind: &str) {
    if kind == "page" && !target.is_empty() {
        let _ = client.call("Target.closeTarget", json!({ "targetId": target })).await;
    } else {
        let _ = client.call("Target.detachFromTarget", json!({ "sessionId": session })).await;
    }
}

/// Checks one paused Document request and lets it go on or fails it.
async fn check(client: Arc<Client>, shared: Arc<Shared>, session: Option<String>, params: Value) {
    let request_id = params["requestId"].clone();
    let url = params["request"]["url"].as_str().unwrap_or_default().to_owned();
    let Some(session) = session else { return };
    let Some(attached) = shared.attached(&session) else {
        // A request of a session the gate does not know: refused, never let through.
        let _ = fail(&client, &session, &request_id).await;
        return;
    };
    if attached.warming {
        // The warm-up of a context answers its own requests.
        return;
    }
    let top = attached.page && params["frameId"].as_str() == Some(attached.target.as_str());
    let verdict = decide(&attached.rule, top, &url, &|origin| shared.is_granted(origin), &|host| {
        (shared.local)(host)
    });
    match verdict {
        Verdict::Allow => {
            if top {
                // A new page of the tab: the frames it had are not its frames any more.
                shared.clear_frames(&session);
            }
            let _ = client
                .call_in(&session, "Fetch.continueRequest", json!({ "requestId": request_id }))
                .await;
        }
        Verdict::Refuse(text) => {
            shared.refuse(&session, text);
            let _ = fail(&client, &session, &request_id).await;
        }
        Verdict::NotLoaded => {
            shared.note_frame(&shared.top_session(&session), &url);
            let _ = fail(&client, &session, &request_id).await;
        }
    }
}

/// The host of a frame's address, as the outline shows it: letters, digits and the characters of a
/// host name or an IPv6 literal, in lower case and cut short. The page chooses it, so nothing else
/// reaches the outline.
fn shown_host(url: &str) -> String {
    let host = contract::open_target(url).map(|(host, _)| host).unwrap_or_default();
    let clean: String = host
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'))
        .take(MAX_HOST_CHARS)
        .collect::<String>()
        .to_ascii_lowercase();
    if clean.is_empty() { "unknown".to_owned() } else { clean }
}

async fn fail(client: &Arc<Client>, session: &str, request_id: &Value) -> Result<Value, CdpError> {
    client
        .call_in(
            session,
            "Fetch.failRequest",
            json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &Origin) -> bool {
        false
    }

    /// Judges the test's "public" addresses 203.0.113.x and example names public; the rest local.
    fn is_local(host: &str) -> bool {
        host == "localhost" || host == "127.0.0.1" || host == "127.0.0.2"
    }

    fn granted_public(origin: &Origin) -> bool {
        origin == &origin_key("203.0.113.9", 443)
    }

    fn granted_both(origin: &Origin) -> bool {
        granted_public(origin) || origin == &origin_key("127.0.0.2", 8080)
    }

    fn granted_local(origin: &Origin) -> bool {
        origin == &origin_key("127.0.0.1", 3000)
    }

    fn judge(rule: &Rule, top: bool, url: &str, granted: &dyn Fn(&Origin) -> bool) -> Verdict {
        decide(rule, top, url, granted, &is_local)
    }

    #[test]
    fn a_granted_page_stays_on_its_own_address() {
        let rule = Rule::Granted(origin_key("127.0.0.1", 3000));
        assert_eq!(judge(&rule, true, "http://127.0.0.1:3000/a", &none), Verdict::Allow);
        assert_eq!(judge(&rule, false, "http://127.0.0.1:3000/frame", &none), Verdict::Allow);
        assert!(matches!(judge(&rule, true, "http://127.0.0.1:3001/", &none), Verdict::Refuse(_)));
        assert_eq!(judge(&rule, false, "https://example.com/", &none), Verdict::NotLoaded);
    }

    #[test]
    fn a_public_top_page_needs_a_grant_and_a_granted_one_goes_on_without_a_question() {
        assert!(matches!(
            judge(&Rule::Public, true, "https://example.com/", &none),
            Verdict::Refuse(text) if text.contains("needs the same permission as open")
        ));
        assert!(matches!(
            judge(&Rule::Granted(origin_key("127.0.0.1", 1)), true, "https://example.com/", &none),
            Verdict::Refuse(text) if text.contains("needs the same permission as open")
        ));
        assert_eq!(
            judge(&Rule::Public, true, "https://203.0.113.9/", &granted_public),
            Verdict::Allow
        );
        assert_eq!(
            judge(&Rule::Public, true, "https://203.0.113.9/", &granted_both),
            Verdict::Allow
        );
    }

    /// From a granted public page to a granted public address, a link, redirect or pop-up just goes.
    #[test]
    fn a_public_page_goes_to_another_granted_public_address() {
        let rule = Rule::Public;
        let granted =
            |origin: &Origin| origin == &origin_key("203.0.113.9", 443) || granted_both(origin);
        assert_eq!(judge(&rule, true, "https://203.0.113.9/next", &granted), Verdict::Allow);
        assert_eq!(judge(&rule, true, "https://example.org/", &granted), Verdict::Refuse(
            "\"example.org:443\" is not granted: it needs the same permission as open, which asks first"
                .to_owned()
        ));
    }

    /// A granted public address has a context of its own, and its pages are public pages.
    #[test]
    fn a_granted_public_page_goes_to_granted_public_addresses_only() {
        let rule = Rule::Granted(origin_key("203.0.113.9", 443));
        let granted = |origin: &Origin| {
            origin == &origin_key("203.0.113.9", 443)
                || origin == &origin_key("203.0.113.10", 443)
                || origin == &origin_key("127.0.0.1", 3000)
        };
        assert_eq!(judge(&rule, true, "https://203.0.113.10/x", &granted), Verdict::Allow);
        assert_eq!(judge(&rule, true, "https://203.0.113.9/y", &granted), Verdict::Allow);
        match judge(&rule, true, "http://127.0.0.1:3000/", &granted) {
            Verdict::Refuse(text) => assert!(text.contains("open it with open"), "{text}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(judge(&rule, false, "https://203.0.113.10/f", &granted), Verdict::Allow);
        assert_eq!(judge(&rule, false, "https://example.com/f", &granted), Verdict::NotLoaded);
    }

    /// Local is never reached from a public page, granted or not; the answer says to use open.
    #[test]
    fn a_public_page_never_reaches_a_local_address_even_when_granted() {
        let rule = Rule::Public;
        let granted = |origin: &Origin| origin == &origin_key("127.0.0.1", 3000);
        match judge(&rule, true, "http://127.0.0.1:3000/", &granted) {
            Verdict::Refuse(text) => assert!(text.contains("open it with open"), "{text}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(
            judge(&rule, false, "http://127.0.0.1:3000/frame", &granted),
            Verdict::NotLoaded
        );
        assert!(matches!(judge(&rule, true, "http://127.0.0.1:3000/", &none), Verdict::Refuse(_)));
    }

    /// A granted local page does not go to another address, public included; the answer says to open it.
    #[test]
    fn a_local_page_does_not_link_to_a_granted_public_address() {
        let rule = Rule::Granted(origin_key("127.0.0.1", 3000));
        match judge(&rule, true, "https://203.0.113.9/", &granted_public) {
            Verdict::Refuse(text) => assert!(text.contains("open it with open"), "{text}"),
            other => panic!("expected a refusal, got {other:?}"),
        }
        assert_eq!(judge(&rule, true, "http://127.0.0.1:3000/", &granted_local), Verdict::Allow);
    }

    #[test]
    fn a_frame_of_another_address_loads_only_when_it_is_granted_and_public() {
        let public = Rule::Public;
        assert_eq!(judge(&public, false, "https://203.0.113.9/f", &granted_public), Verdict::Allow);
        assert_eq!(judge(&public, false, "https://example.com/f", &none), Verdict::NotLoaded);
        // A local page's frame of a granted public address loads too; another local one never does.
        let local = Rule::Granted(origin_key("127.0.0.1", 3000));
        assert_eq!(judge(&local, false, "https://203.0.113.9/f", &granted_public), Verdict::Allow);
        assert_eq!(
            judge(&local, false, "http://127.0.0.2:8080/f", &granted_both),
            Verdict::NotLoaded
        );
    }

    #[test]
    fn malformed_and_unknown_addresses_are_refused() {
        let rule = Rule::Public;
        assert!(matches!(
            judge(&rule, true, "file:///etc/passwd", &granted_public),
            Verdict::Refuse(_)
        ));
        assert!(matches!(
            judge(&rule, true, "chrome://settings", &granted_public),
            Verdict::Refuse(_)
        ));
        assert!(matches!(
            judge(&rule, true, "http://user@example.com/", &granted_public),
            Verdict::Refuse(_)
        ));
        assert_eq!(judge(&rule, true, "about:blank", &none), Verdict::Allow);
        assert_eq!(judge(&rule, true, "data:text/html,hi", &none), Verdict::Allow);
    }

    #[test]
    fn origins_compare_without_brackets_or_case() {
        assert_eq!(origin_key("[::1]", 80), origin_key("::1", 80));
        assert_eq!(origin_key("LocalHost.", 80), origin_key("localhost", 80));
    }

    #[test]
    fn a_frame_host_is_sanitized_and_short() {
        assert_eq!(shown_host("https://Video.Example.com:8443/x?q=1"), "video.example.com");
        assert_eq!(shown_host("https://[2001:db8::1]/"), "2001:db8::1");
        assert_eq!(shown_host("https://<>/"), "unknown");
        assert_eq!(shown_host("https://a\u{1b}b.example/"), "unknown");
        assert!(
            shown_host(&format!("https://{}.example/", "a".repeat(500))).chars().count()
                <= MAX_HOST_CHARS
        );
    }

    /// Pop-ups stop at the cap; tabs do not count against it, and a closed pop-up makes room.
    #[test]
    fn pop_ups_stop_at_the_cap_and_tabs_do_not_count() {
        let page = |popup: bool, target: &str| Attached {
            rule: Rule::Public,
            page: true,
            popup,
            target: target.to_owned(),
            warming: false,
            parent: None,
        };
        let shared = Shared::new(Arc::new(is_local), Environment::default());
        for number in 0..MAX_OPEN_POPUPS {
            assert!(shared.admit(&format!("s{number}"), page(true, "pop")));
        }
        assert!(!shared.admit("extra", page(true, "pop")), "one pop-up too many was admitted");
        assert!(shared.admit("tab", page(false, "tab")), "a tab is not counted");
        shared.attached.lock().unwrap().remove("s0");
        assert!(shared.admit("again", page(true, "pop")), "a closed pop-up made no room");
    }

    /// A frame's notes go to the tab it is in, however deep it is nested.
    #[test]
    fn frame_notes_go_to_the_tab_of_the_frame() {
        let shared = Shared::new(Arc::new(is_local), Environment::default());
        let frame = |parent: &str| Attached {
            rule: Rule::Public,
            page: false,
            popup: false,
            target: "frame".to_owned(),
            warming: false,
            parent: Some(parent.to_owned()),
        };
        let tab = Attached { page: true, parent: None, ..frame("") };
        shared.attached.lock().unwrap().insert("tab".to_owned(), tab);
        shared.attached.lock().unwrap().insert("f1".to_owned(), frame("tab"));
        shared.attached.lock().unwrap().insert("f2".to_owned(), frame("f1"));
        assert_eq!(shared.top_session("f2"), "tab");
        shared.note_frame(&shared.top_session("f2"), "https://video.example/x");
        assert_eq!(shared.frames.lock().unwrap().get("tab").map(|hosts| hosts.len()), Some(1));
        shared.clear_frames("tab");
        assert!(shared.frames.lock().unwrap().is_empty());
    }
}
