//! One browser for one session. It runs with a profile of its own, inside a folder of the session,
//! and reaches the web only through the proxy, which checks every address with the policy.
//!
//! The folder holds the profile, a fake home, the downloads and the screenshots. It is removed
//! when the browser is dropped. A browser whose owner crashed is ended by the supervisor's sweep at
//! the next start, and the folders of the old run are removed by the next `start`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use tokio::io::AsyncWrite;
use yukioshi_agent_protocol::{ChildControl, ProcessSpec};
use yukioshi_agent_supervisor::Supervisor;

use crate::cdp::CdpError;
use crate::cdp::Client;
use crate::contract::Environment;
use crate::downloads::{self, Refused};
use crate::error::BrowserError;
use crate::gate::{self, Gate, Origin, Rule};
use crate::interfaces::{OwnAddresses, SystemAddresses};
use crate::launch::{self, find_browser, start_arguments};
use crate::policy::{
    PUBLIC_OFF, PinStore, Policy, PolicyConfig, PolicyError, SystemResolver, allow_private_lan,
    system_hosts_path,
};
use crate::proxy::{Proxy, Report};
use crate::tabs::{self, Tabs};

/// Time a browser gets to end after it is asked to, before it is ended by force.
const STOP_GRACE: Duration = Duration::from_secs(5);
const PRIVATE_LAN_VARIABLE: &str = "YUKIOSHI_BROWSER_ALLOW_PRIVATE_LAN";
/// Folders that the browser and the tools use inside the session folder.
const FOLDERS: [&str; 6] = ["profile", "home", "downloads", "shots", "config", "cache"];

/// Largest download the browser keeps: 100 MB.
pub const DEFAULT_MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;

/// The ports one grant opens. A grant of the http port (80) also opens the https port (443) of the
/// same host: a site opened over http that moves to https (the usual case) is the host the user
/// approved, and it was refused before. Other ports get no companion, and an ungranted host is still
/// never reached.
pub fn granted_ports(port: u16) -> Vec<u16> {
    if port == 80 { vec![80, 443] } else { vec![port] }
}

/// Whether the proxy of a lane may reach private network addresses without a grant. A local page's
/// lane never does, even when the variable allows the user's own network: its scripts would
/// otherwise reach the devices of that network, which only a grant of a named address opens.
fn lane_private_lan(private_lan: bool, local: bool) -> bool {
    private_lan && !local
}

#[cfg(test)]
mod lane_tests {
    use super::lane_private_lan;

    #[test]
    fn a_local_page_lane_never_gets_the_private_network_from_the_variable() {
        assert!(!lane_private_lan(true, true));
        assert!(lane_private_lan(true, false));
        assert!(!lane_private_lan(false, false));
    }
}

#[cfg(test)]
mod grant_tests {
    use super::granted_ports;

    #[test]
    fn a_grant_of_the_http_port_also_opens_the_https_port_of_the_same_host() {
        assert_eq!(granted_ports(80), vec![80, 443]);
        assert_eq!(granted_ports(443), vec![443]);
        assert_eq!(granted_ports(8080), vec![8080]);
    }

    #[test]
    fn a_grant_of_another_port_opens_no_companion_port() {
        assert_eq!(granted_ports(8443), vec![8443]);
        assert_eq!(granted_ports(3000), vec![3000]);
        assert!(!granted_ports(8080).contains(&443));
        assert!(!granted_ports(443).contains(&80));
    }
}

pub struct Options {
    /// The browser program to start. None finds the installed Brave, Chrome, Chromium or Edge.
    pub program: Option<PathBuf>,
    /// Starts without a window, for tests and for servers without a screen.
    pub headless: bool,
    /// Whether the browser may reach public addresses. Off, it reaches only granted local addresses.
    pub public_web: bool,
    /// Largest download in bytes. A bigger one is cancelled and its partial file deleted.
    pub max_download_bytes: u64,
    /// Time zone, language and window size of every page. The default keeps the browser's own zone
    /// and language and a fixed window size.
    pub environment: Environment,
}

/// A browser context with its own proxy. The public tabs have one; so does each granted address.
struct Lane {
    context: String,
    proxy: Proxy,
}

/// What the policies of one browser share. Each lane gets its own policy from it.
struct PolicyParts {
    allow_public: bool,
    private_lan: bool,
    hosts_file: PathBuf,
    pins: Arc<Mutex<PinStore>>,
    own_addresses: Arc<dyn OwnAddresses>,
    simulated: Vec<IpAddr>,
}

impl PolicyParts {
    fn make(&self, allow_public: bool, allow_private_lan: bool) -> Policy {
        Policy::new(PolicyConfig {
            allow_private_lan,
            allow_public,
            hosts_file: self.hosts_file.clone(),
            pins: Arc::clone(&self.pins),
            own_addresses: Arc::clone(&self.own_addresses),
        })
        .simulating_public(self.simulated.clone())
    }
}

pub struct Browser {
    pub(crate) control: Arc<dyn ChildControl>,
    pub(crate) client: Arc<Client>,
    pub(crate) tabs: Tabs,
    /// The rules of the pages and the checks of their navigations. See `gate`.
    pub(crate) gate: Gate,
    /// The public tabs. Their proxy reaches no loopback, private or link-local address.
    public: Lane,
    /// The browser contexts of the granted addresses, made when their first tab opens.
    lanes: BTreeMap<Origin, Lane>,
    /// The policy of each granted address. A lane is made from it, and only its own address passes.
    grants: Mutex<BTreeMap<Origin, Arc<Policy>>>,
    parts: PolicyParts,
    _stdin: Box<dyn AsyncWrite + Send + Unpin>,
    folder: PathBuf,
    last_used: Instant,
    refused_downloads: Refused,
    /// What the proxies refused, as lines for the model. Read with the gate's refusals.
    proxy_refusals: Refused,
    reported_downloads: usize,
    /// Whether the tool call that runs now was approved by the user. See `set_approved`.
    approved: Arc<AtomicBool>,
    /// The questions about clicks, presses, selects and checks that the client has asked. See `tools`.
    pub(crate) questions: Vec<crate::tools::Question>,
    /// Fields whose values the outline must never show: the username typed by a sign-in (see `login`).
    /// Keyed by backend node id; a page that is replaced gets new ids, so the old ones match nothing.
    pub(crate) private_fields: BTreeSet<u64>,
    /// Set once `close` has ended the browser and removed its folder.
    ended: bool,
}

impl Browser {
    /// Starts a browser of its own under `state_dir`, with one empty tab open.
    ///
    /// `supervisor` must be the one of this backend, started once for `state_dir`: starting it
    /// again ends the browsers that run from `state_dir`.
    pub async fn start(
        supervisor: &Supervisor,
        state_dir: &Path,
        options: Options,
    ) -> Result<Self, BrowserError> {
        Self::start_with(supervisor, state_dir, None, options, Vec::new()).await
    }

    /// Starts like `start`, but treats the given addresses as public. Tests have no internet, so a
    /// test server on one of these addresses plays a public site. The program never calls this.
    pub async fn start_simulating_public(
        supervisor: &Supervisor,
        state_dir: &Path,
        options: Options,
        simulated: Vec<IpAddr>,
    ) -> Result<Self, BrowserError> {
        Self::start_with(supervisor, state_dir, None, options, simulated).await
    }

    /// Starts a browser in a session folder that `stop_keeping_folder` kept, so its profile (cookies,
    /// sign-ins) is the same as before. Nothing else under the state folder is removed.
    pub async fn start_in_folder(
        supervisor: &Supervisor,
        folder: PathBuf,
        options: Options,
    ) -> Result<Self, BrowserError> {
        Self::start_with(supervisor, &folder, Some(folder.clone()), options, Vec::new()).await
    }

    async fn start_with(
        supervisor: &Supervisor,
        state_dir: &Path,
        kept_folder: Option<PathBuf>,
        options: Options,
        simulated: Vec<IpAddr>,
    ) -> Result<Self, BrowserError> {
        let program = match options.program {
            Some(program) => program,
            None => find_browser(std::env::consts::OS, &env_variable, &|path| path.is_file())?,
        };
        // A kept folder is used as it is: fresh_folder would remove the state folder's browser root,
        // and the profile in it with it.
        let folder = match kept_folder {
            Some(folder) => folder,
            None => fresh_folder(state_dir)?,
        };
        let parts = PolicyParts {
            allow_public: options.public_web,
            private_lan: allow_private_lan(env_variable(PRIVATE_LAN_VARIABLE).as_deref()),
            hosts_file: system_hosts_path(),
            pins: Arc::new(Mutex::new(PinStore::default())),
            own_addresses: Arc::new(SystemAddresses),
            simulated,
        };
        // Checked again here: a library caller sets the fields directly, and a bad value must not
        // reach the browser, where every page's set-up would fail.
        options.environment.check().map_err(|error| BrowserError::Refused(error.to_string()))?;
        // The public proxy is the default of the browser too, so no page can avoid its checks.
        let proxy_refusals = Refused::default();
        let (public_proxy, public_secret) = new_proxy(
            Arc::new(parts.make(parts.allow_public, false)),
            refusal_report(&proxy_refusals),
        )
        .await?;
        let proxy_server = format!("http://127.0.0.1:{}", public_proxy.port());
        let args = start_arguments(&folder.join("profile"), &proxy_server, options.headless);
        let spec = ProcessSpec {
            program,
            args: launch::os_args(args),
            cwd: folder.clone(),
            env_set: browser_env(&folder),
            env_remove: Vec::new(),
            env_keep: Vec::new(),
        };
        let (io, pipe) = supervisor.spawn_with_pipe(spec).await?;
        let mut stdout = io.stdout;
        // The browser's standard output is not used. It is read and dropped, so that a full pipe
        // never stops the browser.
        tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        });
        let client = Arc::new(Client::new(pipe.from_child, pipe.to_child));
        let mut tabs = Tabs::default();
        // The gate judges host names with a policy of its own; it reads no grants and makes no lookups.
        let judge = Arc::new(parts.make(parts.allow_public, false));
        let local: Arc<dyn Fn(&str) -> bool + Send + Sync> =
            Arc::new(move |host: &str| judge.named_as_local(host));
        let mut gate =
            Gate::start(Arc::clone(&client), tabs.dialogs(), local, options.environment.clone())
                .await?;
        let public = make_lane(
            &client,
            &mut gate,
            &mut tabs,
            public_proxy,
            &public_secret,
            Rule::Public,
            &folder.join("downloads"),
        )
        .await?;
        let mut browser = Self {
            control: io.control,
            client,
            tabs,
            gate,
            public,
            lanes: BTreeMap::new(),
            grants: Mutex::new(BTreeMap::new()),
            private_fields: BTreeSet::new(),
            parts,
            _stdin: io.stdin,
            folder,
            last_used: Instant::now(),
            refused_downloads: Refused::default(),
            proxy_refusals,
            reported_downloads: 0,
            approved: Arc::new(AtomicBool::new(false)),
            questions: Vec::new(),
            ended: false,
        };
        downloads::watch(
            Arc::clone(&browser.client),
            browser.folder.join("downloads"),
            options.max_download_bytes,
            Arc::clone(&browser.refused_downloads),
            Arc::clone(&browser.approved),
        )
        .await?;
        browser
            .client
            .call(
                "Browser.setDownloadBehavior",
                json!({
                    "behavior": "allow",
                    "downloadPath": browser.folder.join("downloads").display().to_string(),
                    "eventsEnabled": true,
                }),
            )
            .await?;
        browser.open_tab("about:blank").await?;
        Ok(browser)
    }

    /// Marks whether the tool call that runs now was approved by the user (`_meta["yukioshi/approved"]`).
    /// A download that starts outside an approved call is cancelled and reported; the owner sets the
    /// mark before each call and clears it after.
    pub fn set_approved(&self, approved: bool) {
        self.approved.store(approved, Ordering::SeqCst);
    }

    /// Whether the tool call that runs now was approved by the user. See `set_approved`.
    pub fn approved(&self) -> bool {
        self.approved.load(Ordering::SeqCst)
    }

    /// Names of the downloads that were cancelled for their size. The tools report them to the model.
    pub fn refused_downloads(&self) -> Vec<String> {
        self.refused_downloads.lock().map(|list| list.clone()).unwrap_or_default()
    }

    /// Returns the refused downloads that no tool answer has reported yet, and marks them reported.
    pub fn take_refused_downloads(&mut self) -> Vec<String> {
        let list = self.refused_downloads.lock().map(|list| list.clone()).unwrap_or_default();
        let new = list[self.reported_downloads.min(list.len())..].to_vec();
        self.reported_downloads = list.len();
        new
    }

    /// Lets the pages of the browser go to one address, as the user approved it. The address's own
    /// tabs get a browser context of their own, whose proxy reaches that address and nothing else
    /// local. A granted address does not count for a page of another address.
    pub fn grant_local(&self, host: &str, port: u16) -> Result<(), PolicyError> {
        for port in granted_ports(port) {
            self.grant_one(host, port)?;
        }
        Ok(())
    }

    fn grant_one(&self, host: &str, port: u16) -> Result<(), PolicyError> {
        let local = self.is_local_name(host);
        // The proxy of a local address's tabs does not reach the public web: a worker or a script of
        // such a page would otherwise fetch any public host, which the gate (documents only) cannot
        // stop. It reaches a public address only when that address is granted (see below).
        let policy = self.parts.make(
            self.parts.allow_public && !local,
            lane_private_lan(self.parts.private_lan, local),
        );
        let policy = if local { policy.simulating_public(Vec::new()) } else { policy };
        policy.grant(host, &[port])?;
        let origin = gate::origin_key(host, port);
        let mut grants = self.grants.lock().unwrap_or_else(|poison| poison.into_inner());
        if local {
            // A new local policy learns the public grants made before it.
            for public in grants.keys().filter(|other| !self.is_local_name(&other.0)) {
                let _ = policy.grant(&public.0, &[public.1]);
            }
        } else {
            // A public grant reaches the local pages already made, so their frames load.
            for other in grants.iter().filter(|(other, _)| self.is_local_name(&other.0)) {
                let _ = other.1.grant(host, &[port]);
            }
        }
        grants.entry(origin.clone()).or_insert_with(|| Arc::new(policy));
        drop(grants);
        self.gate.allow(origin);
        Ok(())
    }

    /// Whether a host name is a local address (see `Policy::named_as_local`).
    fn is_local_name(&self, host: &str) -> bool {
        self.parts.make(false, false).named_as_local(host)
    }

    /// The browser context of the public tabs.
    pub(crate) fn public_context(&self) -> String {
        self.public.context.clone()
    }

    /// The browser context of a granted address. It is made with its first tab.
    pub(crate) async fn lane_of(&mut self, origin: Origin) -> Result<String, BrowserError> {
        if let Some(lane) = self.lanes.get(&origin) {
            return Ok(lane.context.clone());
        }
        let policy = self
            .grants
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .get(&origin)
            .cloned()
            .ok_or_else(|| BrowserError::Refused("the address is not granted".to_owned()))?;
        let (proxy, secret) = new_proxy(policy, refusal_report(&self.proxy_refusals)).await?;
        let rule = Rule::Granted(origin.clone());
        let downloads = self.folder.join("downloads");
        let lane = make_lane(
            &self.client,
            &mut self.gate,
            &mut self.tabs,
            proxy,
            &secret,
            rule,
            &downloads,
        )
        .await?;
        let context = lane.context.clone();
        self.lanes.insert(origin, lane);
        Ok(context)
    }

    /// Whether the address is granted, so that a tab of it gets its own browser context.
    pub fn is_granted(&self, host: &str, port: u16) -> bool {
        self.gate.is_granted(&gate::origin_key(host, port))
    }

    /// The reasons the gate gave for stopped navigations, which no answer has reported yet.
    pub fn take_refused_navigations(&self) -> Vec<String> {
        let mut all = self.gate.take_refusals();
        if let Ok(mut list) = self.proxy_refusals.lock() {
            all.append(&mut list);
        }
        // The same request is refused again each time a page asks; each line is said once.
        let mut seen = std::collections::HashSet::new();
        all.retain(|line| seen.insert(line.clone()));
        all
    }

    /// Notes that the browser was used now. The owner ends a browser that stays idle too long.
    pub fn touch(&mut self) {
        self.last_used = Instant::now();
    }

    pub fn idle_for(&self) -> Duration {
        self.last_used.elapsed()
    }

    /// Ends the browser, waits until it has ended and removes its folder.
    pub async fn close(mut self) -> Result<(), BrowserError> {
        self.control.stop(STOP_GRACE).await;
        self.ended = true;
        fs::remove_dir_all(&self.folder)?;
        Ok(())
    }

    /// Ends the browser like `close`, but keeps its folder and profile for `start_in_folder`. The
    /// handoff to the user uses it: the browser comes back with the same profile.
    pub async fn stop_keeping_folder(mut self) -> Result<PathBuf, BrowserError> {
        self.control.stop(STOP_GRACE).await;
        self.ended = true;
        Ok(self.folder.clone())
    }

    /// The addresses the pages may reach besides the public web, as granted so far (the start
    /// grants and the ones made later). A handoff passes them to the browser it starts.
    pub fn granted_addresses(&self) -> Vec<(String, u16)> {
        let grants = self.grants.lock().unwrap_or_else(|poison| poison.into_inner());
        grants.keys().cloned().collect()
    }

    /// The loopback port of the proxy that every page of this browser uses.
    pub fn proxy_port(&self) -> u16 {
        self.public.proxy.port()
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The process id of the browser itself, for checks that it has ended.
    pub fn pid(&self) -> Option<u32> {
        self.control.pid()
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        // Dropping the pipes does not end Chromium in headless mode, so the browser is asked to
        // end here, and the folder is removed once it has ended. The work runs on a thread of its
        // own: a task spawned on the runtime is lost when that runtime shuts down, and then the
        // browser and its profile would stay on disk until the next start.
        let folder = self.folder.clone();
        let control = Arc::clone(&self.control);
        let _ = std::thread::Builder::new().name("yukioshi-browser-cleanup".to_owned()).spawn(
            move || {
                if let Ok(runtime) =
                    tokio::runtime::Builder::new_current_thread().enable_all().build()
                {
                    runtime.block_on(control.stop(STOP_GRACE));
                }
                // Best effort: a folder that is still in use is removed by the next start.
                let _ = fs::remove_dir_all(&folder);
            },
        );
    }
}

/// The user name that the browser sends with the secret. Any name works; the secret is the check.
const PROXY_USER: &str = "yukioshi";
/// Longest time the warm-up waits for the proxy's answer. The warm-up is one request to the proxy.
const WARM_UP_LIMIT: Duration = Duration::from_secs(20);

/// A random secret for the proxy, new for every browser: 256 bits from the OS random source. A
/// browser that cannot get random bytes does not start, so no secret is ever guessable.
fn proxy_secret() -> Result<String, BrowserError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// A proxy for one browser context, with a secret of its own. The secret is returned with it.
async fn new_proxy(policy: Arc<Policy>, report: Report) -> Result<(Proxy, String), BrowserError> {
    // The proxy asks for a secret that only this browser knows. Chromium answers the challenge
    // once (see `warm_up_proxy`) and then sends the secret with every request, so a local process
    // that reaches the port without it gets 407. The policy still checks every target.
    let secret = proxy_secret()?;
    let authorization = format!("Basic {}", STANDARD.encode(format!("{PROXY_USER}:{secret}")));
    let proxy = Proxy::start_reporting(policy, SystemResolver, Some(authorization), report).await?;
    Ok((proxy, secret))
}

/// The most refusals kept for the next answer. A page that asks again and again for a blocked
/// address must not make the program's memory grow without a limit.
const MAX_PROXY_REFUSALS: usize = 100;

/// The report of a proxy: each refused target is kept as the line the model reads.
fn refusal_report(sink: &Refused) -> Report {
    let sink = Arc::clone(sink);
    Arc::new(move |host: String, port: u16, reason: String| {
        if let Ok(mut list) = sink.lock()
            && list.len() < MAX_PROXY_REFUSALS
        {
            list.push(blocked_text(&host, port, &reason));
        }
    })
}

/// What the model is told about a request of a page that the proxy refused. A public address is
/// allowed by an `open` that the user approves, and the grant reaches the pages already open.
/// A local address stays out of a page of another address: opening it shows it in its own tab.
fn blocked_text(host: &str, port: u16, reason: &str) -> String {
    let target = format!("{host}:{port}");
    if reason == PUBLIC_OFF {
        format!(
            "a request of a page to {target} was blocked: it is not granted. To allow it, open that address with open, which asks the user first."
        )
    } else {
        format!(
            "a request of a page to {target} was blocked ({reason}). A local address stays out of a page of another address; open it with open, which asks the user first, to see it in its own tab."
        )
    }
}

/// Makes a browser context that goes through `proxy`, and sets its rule. The proxy's challenge is
/// answered once on a tab of the context, which is then closed, so the tabs of the context load
/// without a challenge.
async fn make_lane(
    client: &Arc<Client>,
    gate: &mut Gate,
    tabs: &mut Tabs,
    proxy: Proxy,
    secret: &str,
    rule: Rule,
    downloads: &Path,
) -> Result<Lane, BrowserError> {
    let proxy_origin = format!("http://127.0.0.1:{}", proxy.port());
    let created = client
        .call(
            "Target.createBrowserContext",
            json!({ "proxyServer": proxy_origin, "proxyBypassList": "<-loopback>" }),
        )
        .await?;
    let context = text_of(&created, "browserContextId")?;
    gate.set_rule(&context, rule);
    // Downloads are set per browser context: the setting of the default context does not reach these.
    client
        .call(
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "allow",
                "browserContextId": context,
                "downloadPath": downloads.display().to_string(),
                "eventsEnabled": true,
            }),
        )
        .await?;
    let made = client
        .call("Target.createTarget", json!({ "url": "about:blank", "browserContextId": context }))
        .await?;
    let target = text_of(&made, "targetId")?;
    let session = tabs::adopt(gate, tabs, &target).await?;
    gate.warming(&session);
    let warm = warm_up_proxy(Arc::clone(client), &session, &proxy_origin, secret).await;
    let _ = client.call("Target.closeTarget", json!({ "targetId": target })).await;
    warm?;
    Ok(Lane { context, proxy })
}

fn text_of(answer: &serde_json::Value, key: &str) -> Result<String, BrowserError> {
    answer[key]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| BrowserError::Protocol(format!("no {key} in the answer")))
}

/// Answers the proxy's challenge once, on a request to the proxy itself. The proxy refuses that
/// request (its own port is reserved), so nothing leaves the machine. Fetch is on only for this
/// request: the challenge is answered only when it comes from the proxy's origin, and every other
/// challenge is cancelled. Chromium then keeps the answer for every later request of the browser.
async fn warm_up_proxy(
    client: Arc<Client>,
    session: &str,
    proxy_origin: &str,
    secret: &str,
) -> Result<(), BrowserError> {
    let mut events = client.subscribe().await?;
    client
        .call_in(
            session,
            "Fetch.enable",
            json!({ "handleAuthRequests": true, "patterns": [{ "urlPattern": "*" }] }),
        )
        .await?;
    let warm: Result<(), BrowserError> = async {
        // Not awaited here: Chromium answers this call only after the challenge is answered below.
        let navigate = Arc::clone(&client);
        let target = session.to_string();
        let url = format!("{proxy_origin}/");
        tokio::spawn(async move {
            let _ = navigate.call_in(&target, "Page.navigate", json!({ "url": url })).await;
        });
        let waited = tokio::time::timeout(WARM_UP_LIMIT, async {
            loop {
                let event = events.next().await?;
                if event.session_id.as_deref() != Some(session) {
                    continue;
                }
                match event.method.as_str() {
                    "Fetch.requestPaused" => {
                        let id = event.params["requestId"].clone();
                        client.call_in(session, "Fetch.continueRequest", json!({ "requestId": id })).await?;
                    }
                    "Fetch.authRequired" => {
                        let challenge = &event.params["authChallenge"];
                        let ours = challenge["source"] == "Proxy" && challenge["origin"] == proxy_origin;
                        let response = if ours {
                            json!({ "response": "ProvideCredentials", "username": PROXY_USER, "password": secret })
                        } else {
                            json!({ "response": "CancelAuth" })
                        };
                        let id = event.params["requestId"].clone();
                        client
                            .call_in(
                                session,
                                "Fetch.continueWithAuth",
                                json!({ "requestId": id, "authChallengeResponse": response }),
                            )
                            .await?;
                    }
                    "Page.frameStoppedLoading" => return Ok::<(), CdpError>(()),
                    _ => {}
                }
            }
        })
        .await;
        // A wait that ends by time is not an error: the proxy's answer is cached only if it came.
        match waited {
            Ok(result) => result.map_err(BrowserError::from),
            Err(_) => Ok(()),
        }
    }
    .await;
    // Fetch is switched off even when the warm-up failed, so the pages are never paused.
    client.call_in(session, "Fetch.disable", json!({})).await?;
    warm
}

fn env_variable(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// A new folder for this run. Old runs of the same state folder are removed first: the sweep
/// of the supervisor has ended their browsers already.
fn fresh_folder(state_dir: &Path) -> Result<PathBuf, BrowserError> {
    let root = state_dir.join("browser");
    match fs::remove_dir_all(&root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let folder = root.join(format!("{}-{nanos}", std::process::id()));
    // The session holds cookies and downloads: only its owner may enter these folders.
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    for name in FOLDERS {
        builder.create(folder.join(name))?;
    }
    Ok(folder)
}

/// The environment of the browser: a fake home and config folders inside the session folder, so
/// that nothing is written to the user's home.
fn browser_env(folder: &Path) -> BTreeMap<String, String> {
    let home = folder.join("home");
    let config = folder.join("config");
    let cache = folder.join("cache");
    [
        ("HOME", home.clone()),
        ("USERPROFILE", home.clone()),
        ("XDG_CONFIG_HOME", config.clone()),
        ("XDG_DATA_HOME", config.clone()),
        ("APPDATA", config.clone()),
        ("LOCALAPPDATA", config),
        ("XDG_CACHE_HOME", cache),
    ]
    .into_iter()
    .map(|(name, path)| (name.to_owned(), path.display().to_string()))
    .collect()
}

#[cfg(test)]
mod secret_tests {
    use super::*;

    #[test]
    fn the_proxy_secret_is_256_random_bits_in_hex() {
        let first = proxy_secret().unwrap();
        let second = proxy_secret().unwrap();
        assert_eq!(first.len(), 64);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first, second);
    }
}
