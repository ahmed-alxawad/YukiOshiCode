//! Decides which addresses the browser may reach, and pins each host to one address class.
//!
//! Port of packages/plugin-browser/src/egress-policy.ts from the YukiOshi Code TypeScript tree,
//! commit 00e7cc774e (checkout wt-port267). Licence: the project LICENSE, which says all rights
//! reserved; packages/plugin-browser/package.json says MIT. The two were not reconciled.
//! Changed: DNS and the hosts file go through the `Resolver` trait and tokio instead of Node; the
//! hosts file is read when a name needs it, with no cache; the pin store is one mutex-guarded
//! value that policies share; odd IPv4 spellings are parsed by hand, without a URL crate; the
//! environment variable is read by the caller.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::io::AsyncReadExt;

pub const DEFAULT_MAX_PUBLIC_PINS: usize = 65_536;
pub const DEFAULT_MAX_LOCAL_PINS: usize = 4_096;

/// Larger hosts files are ignored, so a huge file cannot authorize names or use memory.
const MAX_HOSTS_FILE_BYTES: u64 = 1024 * 1024;

/// Non-HTTP infrastructure and management ports. A loaded page must not reach local SSH, mail,
/// SMB, Docker or Kubernetes control planes, even on loopback or the private network.
const BLOCKED_MANAGEMENT_PORTS: [u16; 13] =
    [22, 23, 25, 111, 135, 137, 138, 139, 445, 2375, 2376, 6443, 10250];

const METADATA_HOSTS: [&str; 8] = [
    "metadata",
    "metadata.google.internal",
    "metadata.goog",
    "instance-data",
    "instance-data.ec2.internal",
    "metadata.azure.internal",
    "metadata.packet.net",
    "metadata.platformequinix.com",
];
const METADATA_SUFFIX: &str = ".metadata.google.internal";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressClass {
    Public,
    Loopback,
    Private,
    Metadata,
    Reserved,
}

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("Target blocked by egress policy: {0}")]
    Denied(&'static str),
    #[error("{0}")]
    Grant(String),
    #[error("Could not resolve target host: {host} ({source})")]
    Lookup { host: String, source: io::Error },
    #[error("Could not resolve target host: {0}")]
    NoAddress(String),
}

/// Resolves a host name to addresses. The proxy uses the system resolver; tests use a fake.
pub trait Resolver: Send + Sync + 'static {
    fn lookup(&self, host: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send;
}

pub struct SystemResolver;

impl Resolver for SystemResolver {
    fn lookup(&self, host: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send {
        let host = host.to_owned();
        async move {
            let addresses = tokio::net::lookup_host((host.as_str(), 0)).await?;
            Ok(addresses.map(|address| address.ip()).collect())
        }
    }
}

/// The class each host was first seen with. A later answer in another class is refused, so a
/// name cannot be moved from a public address to a local one (DNS rebinding).
#[derive(Debug)]
pub struct PinStore {
    public: HashSet<String>,
    local: HashMap<String, AddressClass>,
    max_public: usize,
    max_local: usize,
}

impl PinStore {
    pub fn new(max_public: usize, max_local: usize) -> Self {
        Self { public: HashSet::new(), local: HashMap::new(), max_public, max_local }
    }

    /// Records the class of a host on first use. Full tables refuse new hosts and keep the old ones,
    /// so a flood of new names cannot push out a pin that is in use.
    pub fn record(&mut self, host: &str, class: AddressClass) -> Result<(), PolicyError> {
        match self.pinned(host) {
            Some(pinned) if pinned == class => Ok(()),
            Some(_) => Err(PolicyError::Denied("DNS address class changed.")),
            None => self.insert(host, class),
        }
    }

    fn pinned(&self, host: &str) -> Option<AddressClass> {
        if self.public.contains(host) {
            return Some(AddressClass::Public);
        }
        self.local.get(host).copied()
    }

    fn insert(&mut self, host: &str, class: AddressClass) -> Result<(), PolicyError> {
        if class == AddressClass::Public {
            if self.public.len() >= self.max_public {
                return Err(PolicyError::Denied("DNS pin capacity exceeded."));
            }
            self.public.insert(host.to_owned());
            return Ok(());
        }
        if self.local.len() >= self.max_local {
            return Err(PolicyError::Denied("local DNS pin capacity exceeded."));
        }
        self.local.insert(host.to_owned(), class);
        Ok(())
    }
}

impl Default for PinStore {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_PUBLIC_PINS, DEFAULT_MAX_LOCAL_PINS)
    }
}

pub struct PolicyConfig {
    /// An explicit server choice that lets the browser reach private LAN addresses.
    pub allow_private_lan: bool,
    /// The OS hosts file, whose loopback names the browser may use. Missing means none.
    pub hosts_file: PathBuf,
    pub pins: Arc<Mutex<PinStore>>,
}

/// Grants and reserved ports change at run time, so they sit behind one lock.
#[derive(Default)]
struct State {
    grants: HashMap<String, HashSet<u16>>,
    reserved_ports: HashSet<u16>,
}

impl State {
    fn is_reserved_port(&self, port: u16) -> bool {
        BLOCKED_MANAGEMENT_PORTS.contains(&port) || self.reserved_ports.contains(&port)
    }

    fn is_granted(&self, host: &str, port: u16) -> bool {
        self.grants.get(host).is_some_and(|ports| ports.contains(&port))
    }
}

pub struct Policy {
    allow_private_lan: bool,
    hosts_file: PathBuf,
    pins: Arc<Mutex<PinStore>>,
    state: Mutex<State>,
}

impl Policy {
    pub fn new(config: PolicyConfig) -> Self {
        Self {
            allow_private_lan: config.allow_private_lan,
            hosts_file: config.hosts_file,
            pins: config.pins,
            state: Mutex::new(State::default()),
        }
    }

    /// Refuses to let the browser reach a port that belongs to this machine's own services.
    pub fn reserve_port(&self, port: u16) {
        lock(&self.state).reserved_ports.insert(port);
    }

    /// Lets the browser reach one named host on the given ports. A grant does not allow a
    /// reserved address, a metadata name or a management port.
    pub fn grant(&self, host: &str, ports: &[u16]) -> Result<(), PolicyError> {
        let normalized = normalize_host(host);
        if normalized.is_empty() || is_metadata_host(&normalized) {
            return Err(PolicyError::Grant(format!("Cannot grant reserved metadata host: {host}")));
        }
        if let Some(address) = parse_ip_literal(&normalized)
            && matches!(classify_ip(address), AddressClass::Metadata | AddressClass::Reserved)
        {
            return Err(PolicyError::Grant(format!("Cannot grant reserved address: {host}")));
        }
        let mut state = lock(&self.state);
        for &port in ports {
            if port == 0 {
                return Err(PolicyError::Grant(format!("Invalid port in grant: {port}")));
            }
            if state.is_reserved_port(port) {
                return Err(PolicyError::Grant(format!(
                    "Cannot grant protected management port {port}."
                )));
            }
        }
        state.grants.entry(normalized).or_default().extend(ports.iter().copied());
        Ok(())
    }

    /// Resolves the host once and checks every address it gives. Returns the checked addresses;
    /// the caller must connect to one of these and to no other.
    ///
    /// Dropping the returned future cancels the lookup. No pin is recorded before the last await,
    /// so a cancelled lookup leaves nothing behind.
    pub async fn resolve_target<R: Resolver>(
        &self,
        resolver: &R,
        host: &str,
        port: u16,
    ) -> Result<Vec<IpAddr>, PolicyError> {
        let normalized = normalize_host(host);
        if normalized.is_empty() {
            return Err(PolicyError::Denied("empty target host."));
        }
        if is_metadata_host(&normalized) {
            return Err(PolicyError::Denied("metadata target."));
        }
        let literal = parse_ip_literal(&normalized);
        let resolved = match literal {
            Some(address) => vec![address],
            None => lookup(resolver, &normalized).await?,
        };

        let is_name = literal.is_none() && !is_loopback_host_name(&normalized);
        let needs_hosts_file =
            is_name && resolved.iter().any(|address| is_direct_loopback(*address));
        let hosts_loopback = if needs_hosts_file {
            read_hosts_loopback(&self.hosts_file).await
        } else {
            HashSet::new()
        };

        let class = self.uniform_class(&normalized, port, &resolved, &hosts_loopback)?;
        if is_name {
            lock(&self.pins).record(&normalized, class)?;
        }
        Ok(resolved)
    }

    /// Every address must be allowed and must share one class. A host that answers with a public
    /// and a local address at once is refused.
    fn uniform_class(
        &self,
        host: &str,
        port: u16,
        resolved: &[IpAddr],
        hosts_loopback: &HashSet<String>,
    ) -> Result<AddressClass, PolicyError> {
        let mut uniform = None;
        for &address in resolved {
            let class = self.evaluate(host, port, address, hosts_loopback)?;
            match uniform {
                Some(previous) if previous != class => {
                    return Err(PolicyError::Denied("mixed address classes."));
                }
                _ => uniform = Some(class),
            }
        }
        uniform.ok_or(PolicyError::Denied("unclassified target."))
    }

    /// `host` must already be normalized.
    fn evaluate(
        &self,
        host: &str,
        port: u16,
        address: IpAddr,
        hosts_loopback: &HashSet<String>,
    ) -> Result<AddressClass, PolicyError> {
        let class = classify_ip(address);
        let state = lock(&self.state);
        match self.refusal(&state, host, port, address, class, hosts_loopback) {
            Some(reason) => Err(PolicyError::Denied(reason)),
            None => Ok(class),
        }
    }

    fn refusal(
        &self,
        state: &State,
        host: &str,
        port: u16,
        address: IpAddr,
        class: AddressClass,
        hosts_loopback: &HashSet<String>,
    ) -> Option<&'static str> {
        if matches!(class, AddressClass::Metadata | AddressClass::Reserved) {
            return Some("reserved target address.");
        }
        // `.localhost` is only ever loopback, even when a grant or private LAN access is allowed.
        if is_reserved_localhost(host) && !is_direct_loopback(address) {
            return Some(".localhost must resolve to loopback.");
        }
        match class {
            AddressClass::Loopback => {
                if state.is_reserved_port(port) {
                    return Some("protected local port.");
                }
                let hosts_authorized = is_direct_loopback(address) && hosts_loopback.contains(host);
                if is_loopback_host_name(host) || state.is_granted(host, port) || hosts_authorized {
                    None
                } else {
                    Some("loopback target is not authorized.")
                }
            }
            AddressClass::Private => {
                if state.is_reserved_port(port) {
                    return Some("protected private port.");
                }
                if self.allow_private_lan || state.is_granted(host, port) {
                    None
                } else {
                    Some("private network target is not authorized.")
                }
            }
            // Public needs no grant. Metadata and reserved were refused above.
            AddressClass::Public | AddressClass::Metadata | AddressClass::Reserved => None,
        }
    }
}

/// Reads the value of `YUKIOSHI_BROWSER_ALLOW_PRIVATE_LAN`, which the caller passes in: "1", "true"
/// or "yes" (case and spaces ignored) turn private LAN access on.
pub fn allow_private_lan(value: Option<&str>) -> bool {
    matches!(
        value.map(|text| text.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes")
    )
}

async fn lookup<R: Resolver>(resolver: &R, host: &str) -> Result<Vec<IpAddr>, PolicyError> {
    let addresses = resolver
        .lookup(host)
        .await
        .map_err(|source| PolicyError::Lookup { host: host.to_owned(), source })?;
    if addresses.is_empty() {
        return Err(PolicyError::NoAddress(host.to_owned()));
    }
    Ok(addresses)
}

/// A missing, oversized or non-file hosts file authorizes nothing, so the target is refused. The
/// check uses the path, not an open handle, because opening a FIFO would block; the hosts file is
/// owned by the system.
async fn read_hosts_loopback(path: &Path) -> HashSet<String> {
    let Ok(metadata) = tokio::fs::metadata(path).await else {
        return HashSet::new();
    };
    if !metadata.is_file() || metadata.len() > MAX_HOSTS_FILE_BYTES {
        return HashSet::new();
    }
    let Ok(file) = tokio::fs::File::open(path).await else {
        return HashSet::new();
    };
    let mut bytes = Vec::new();
    let mut limited = file.take(MAX_HOSTS_FILE_BYTES + 1);
    if limited.read_to_end(&mut bytes).await.is_err() || bytes.len() as u64 > MAX_HOSTS_FILE_BYTES {
        return HashSet::new();
    }
    parse_hosts_loopback_entries(&String::from_utf8_lossy(&bytes))
}

/// Names that the hosts file maps to a direct loopback address and to nothing else. A name that
/// also appears with another address is dropped.
fn parse_hosts_loopback_entries(content: &str) -> HashSet<String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    let mut loopback = HashSet::new();
    let mut other = HashSet::new();
    for raw_line in content.lines() {
        let line = raw_line.split('#').next().unwrap_or("");
        let mut tokens = line.split_whitespace();
        let Some(address) = tokens.next() else {
            continue;
        };
        let is_loopback = address.parse::<IpAddr>().is_ok_and(is_direct_loopback);
        for alias in tokens {
            let alias = normalize_host(alias);
            if alias.is_empty() || is_metadata_host(&alias) || parse_ip_literal(&alias).is_some() {
                continue;
            }
            if is_loopback {
                loopback.insert(alias);
            } else {
                other.insert(alias);
            }
        }
    }
    loopback.retain(|alias| !other.contains(alias));
    loopback
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Every table here is only inserted into, so a panic in another holder cannot leave it
    // half-written in a way that matters. Recover the value instead of failing every later request.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lower case, no brackets, no trailing dots. Input to every other check here.
fn normalize_host(host: &str) -> String {
    let trimmed = host.trim();
    let unbracketed = trimmed.strip_prefix('[').unwrap_or(trimmed);
    let unbracketed = unbracketed.strip_suffix(']').unwrap_or(unbracketed);
    unbracketed.trim_end_matches('.').to_lowercase()
}

fn is_metadata_host(normalized: &str) -> bool {
    METADATA_HOSTS.contains(&normalized) || normalized.ends_with(METADATA_SUFFIX)
}

fn is_reserved_localhost(normalized: &str) -> bool {
    normalized == "localhost" || normalized.ends_with(".localhost")
}

/// `normalized` must come from `normalize_host`.
fn is_loopback_host_name(normalized: &str) -> bool {
    if is_reserved_localhost(normalized) {
        return true;
    }
    parse_ip_literal(normalized).is_some_and(is_direct_loopback)
}

/// Accepts only 127.0.0.0/8, ::1 and ::ffff:127.0.0.0/8. NAT64 and 6to4 spellings of loopback
/// are not direct loopback, so they never count as an authorization.
fn is_direct_loopback(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.octets()[0] == 127,
        IpAddr::V6(v6) => {
            let groups = v6.segments();
            groups == [0, 0, 0, 0, 0, 0, 0, 1]
                || (groups[..5] == [0; 5] && groups[5] == 0xffff && groups[6] >> 8 == 127)
        }
    }
}

/// Reads an IP literal, or a legacy IPv4 spelling such as `2130706433`, `0x7f000001`, `0177.0.0.1`
/// or `127.1`. Anything else is a host name. Zone identifiers are dropped.
fn parse_ip_literal(normalized: &str) -> Option<IpAddr> {
    let bare = normalized.split_once('%').map_or(normalized, |(bare, _zone)| bare);
    if let Ok(address) = bare.parse::<IpAddr>() {
        return Some(address);
    }
    parse_legacy_ipv4(bare).map(IpAddr::V4)
}

/// The WHATWG URL rules: 1 to 4 parts, each in decimal, octal (leading 0) or hex (0x). The last
/// part fills the remaining bytes.
fn parse_legacy_ipv4(text: &str) -> Option<Ipv4Addr> {
    let mut parts: Vec<&str> = text.split('.').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let numbers =
        parts.iter().map(|&part| parse_legacy_number(part)).collect::<Option<Vec<u64>>>()?;
    let (last, leading) = numbers.split_last()?;
    if leading.iter().any(|&number| number > 255) {
        return None;
    }
    let last_limit = 1u64 << (8 * (4 - leading.len()));
    if *last >= last_limit {
        return None;
    }
    let mut value = *last;
    for (index, &number) in leading.iter().enumerate() {
        value += number << (8 * (3 - index));
    }
    u32::try_from(value).ok().map(Ipv4Addr::from)
}

fn parse_legacy_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) =
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            (hex, 16)
        } else if part.len() > 1 && part.starts_with('0') {
            (&part[1..], 8)
        } else {
            (part, 10)
        };
    if digits.is_empty() {
        return Some(0);
    }
    if !digits.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

fn classify_ip(address: IpAddr) -> AddressClass {
    match address {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(address: Ipv4Addr) -> AddressClass {
    let [a, b, c, d] = address.octets();
    if a == 0 || a >= 224 {
        AddressClass::Reserved
    } else if a == 127 {
        AddressClass::Loopback
    } else if (a, b) == (169, 254) || (a, b, c, d) == (100, 100, 100, 200) {
        AddressClass::Metadata
    } else if a == 10
        || (a, b) == (192, 168)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 100 && (64..=127).contains(&b))
    {
        AddressClass::Private
    } else {
        AddressClass::Public
    }
}

fn classify_v6(address: Ipv6Addr) -> AddressClass {
    let g = address.segments();
    if g == [0; 8] {
        return AddressClass::Reserved;
    }
    if g == [0, 0, 0, 0, 0, 0, 0, 1] {
        return AddressClass::Loopback;
    }
    if g[0] & 0xff00 == 0xff00 {
        return AddressClass::Reserved;
    }
    if g[0] == 0x0100 && g[1..4] == [0; 3] {
        return AddressClass::Reserved;
    }
    if g[0] == 0x0064 && g[1] == 0xff9b && g[2] == 1 {
        return AddressClass::Reserved;
    }
    if g[0] & 0xffc0 == 0xfe80 || g[0] & 0xffc0 == 0xfec0 {
        return AddressClass::Metadata;
    }
    if g[0] == 0xfd00 && g[1] == 0x0ec2 && g[2..7] == [0; 5] && g[7] == 0x0254 {
        return AddressClass::Metadata;
    }
    let mapped =
        g[..4] == [0; 4] && ((g[4] == 0 && g[5] == 0xffff) || (g[4] == 0xffff && g[5] == 0));
    let nat64 = g[0] == 0x0064 && g[1] == 0xff9b && g[2..6] == [0; 4];
    if mapped || nat64 {
        return classify_v4(embedded_v4(g[6], g[7]));
    }
    if g[0] == 0x2002 {
        return classify_v4(embedded_v4(g[1], g[2]));
    }
    if g[0] & 0xfe00 == 0xfc00 {
        return AddressClass::Private;
    }
    AddressClass::Public
}

fn embedded_v4(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::from((u32::from(high) << 16) | u32::from(low))
}

#[cfg(test)]
pub(crate) mod fakes {
    use std::collections::HashMap;
    use std::future::Future;
    use std::io;
    use std::net::IpAddr;
    use std::sync::Mutex;

    use super::{Resolver, lock};

    /// Answers from a table. A name without an answer fails, as a missing DNS record does.
    #[derive(Default)]
    pub(crate) struct FakeResolver {
        answers: Mutex<HashMap<String, Vec<IpAddr>>>,
        lookups: Mutex<Vec<String>>,
    }

    impl FakeResolver {
        pub(crate) fn answer(&self, host: &str, addresses: &[&str]) {
            let parsed: Vec<IpAddr> =
                addresses.iter().map(|text| text.parse().expect("test address")).collect();
            lock(&self.answers).insert(host.to_owned(), parsed);
        }

        pub(crate) fn lookups(&self) -> Vec<String> {
            lock(&self.lookups).clone()
        }
    }

    impl Resolver for FakeResolver {
        fn lookup(&self, host: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send {
            lock(&self.lookups).push(host.to_owned());
            let answer = lock(&self.answers).get(host).cloned();
            async move {
                answer.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "no answer in the fake resolver")
                })
            }
        }
    }

    /// Never answers, to test a lookup that is cancelled.
    pub(crate) struct PendingResolver;

    impl Resolver for PendingResolver {
        fn lookup(&self, _host: &str) -> impl Future<Output = io::Result<Vec<IpAddr>>> + Send {
            std::future::pending()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::net::{IpAddr, Ipv4Addr};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};

    use super::fakes::{FakeResolver, PendingResolver};
    use super::*;

    fn config(hosts_file: &Path, pins: Arc<Mutex<PinStore>>) -> PolicyConfig {
        PolicyConfig { allow_private_lan: false, hosts_file: hosts_file.to_path_buf(), pins }
    }

    fn policy_in(dir: &tempfile::TempDir, hosts: &str) -> (Policy, PathBuf) {
        let hosts_file = dir.path().join("hosts");
        std::fs::write(&hosts_file, hosts).expect("write hosts file");
        let policy = Policy::new(config(&hosts_file, Arc::new(Mutex::new(PinStore::default()))));
        (policy, hosts_file)
    }

    fn evaluate(policy: &Policy, host: &str, port: u16, address: &str) -> bool {
        let ip: IpAddr = address.parse().expect("test address");
        policy.evaluate(host, port, ip, &HashSet::new()).is_ok()
    }

    async fn resolve(
        policy: &Policy,
        resolver: &FakeResolver,
        host: &str,
        port: u16,
    ) -> Result<Vec<IpAddr>, String> {
        policy.resolve_target(resolver, host, port).await.map_err(|error| error.to_string())
    }

    #[test]
    fn blocks_metadata_link_local_unspecified_multicast_and_transition_bypasses() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut policy, _) = policy_in(&dir, "");
        policy.allow_private_lan = true;
        let blocked = [
            "169.254.169.254",
            "169.254.170.2",
            "100.100.100.200",
            "fd00:ec2::254",
            "fe80::1",
            "::ffff:169.254.169.254",
            "64:ff9b::169.254.169.254",
            "64:ff9b:1:cafe::1",
            "64:ff9b:1::169.254.169.254",
            "100::1",
            "2002:a9fe:a9fe::1",
            "0.0.0.0",
            "::",
            "224.0.0.1",
            "255.255.255.255",
        ];
        for address in blocked {
            assert!(!evaluate(&policy, "example.test", 80, address), "{address} must be refused");
        }
        assert_eq!(
            parse_ip_literal("2852039166"),
            Some(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)))
        );
        assert_eq!(
            parse_ip_literal("0xa9fea9fe"),
            Some(IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)))
        );
        assert_eq!(parse_ip_literal("0177.0.0.1"), Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert_eq!(parse_ip_literal("127.1"), Some(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert_eq!(parse_ip_literal("256.1.1.1"), None);
        assert_eq!(parse_ip_literal("example.com"), None);
    }

    #[tokio::test]
    async fn metadata_names_are_refused_before_any_lookup() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (policy, _) = policy_in(&dir, "");
        let resolver = FakeResolver::default();
        resolver.answer("metadata.goog", &["1.1.1.1"]);
        let error =
            resolve(&policy, &resolver, "metadata.goog", 80).await.expect_err("metadata name");
        assert!(error.contains("metadata target"));
        assert!(resolver.lookups().is_empty());
    }

    #[test]
    fn distinguishes_public_loopback_localhost_and_granted_private_destinations() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (policy, _) = policy_in(&dir, "");
        lock(&policy.state).reserved_ports.insert(4096);
        assert!(evaluate(&policy, "example.com", 443, "93.184.216.34"));
        assert!(evaluate(&policy, "localhost", 5173, "::1"));
        assert!(evaluate(&policy, "app.localhost", 24678, "127.0.0.1"));
        assert!(evaluate(&policy, "app.localhost", 24678, "::ffff:127.0.0.1"));
        assert!(!evaluate(&policy, "localhost", 4096, "::1"));
        assert!(!evaluate(&policy, "localhost", 22, "127.0.0.1"));
        assert!(!evaluate(&policy, "127.0.0.1.evil.example", 3001, "127.0.0.1"));
        assert!(!evaluate(&policy, "preview.example", 5173, "127.0.0.1"));
        assert!(!evaluate(&policy, "dev.internal", 5173, "192.168.1.50"));
        policy.grant("dev.internal", &[5173, 24678]).expect("grant");
        assert!(evaluate(&policy, "dev.internal", 5173, "192.168.1.50"));
        assert!(evaluate(&policy, "dev.internal", 24678, "192.168.1.50"));
        assert!(!evaluate(&policy, "dev.internal", 9999, "192.168.1.50"));
        assert!(policy.grant("169.254.169.254", &[80]).is_err());
        assert!(policy.grant("localhost", &[4096]).is_err());
        assert!(policy.grant("dev.internal", &[22]).is_err());
        assert!(policy.grant("dev.internal", &[0]).is_err());
    }

    #[test]
    fn enforces_direct_loopback_for_localhost_names_even_with_grants_or_private_lan() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (mut policy, _) = policy_in(&dir, "");
        policy.allow_private_lan = true;
        policy.grant("evil.localhost", &[3001]).expect("grant");
        for address in
            ["93.184.216.34", "192.168.1.50", "10.0.0.5", "64:ff9b::127.0.0.1", "2002:7f00:1::1"]
        {
            assert!(
                !evaluate(&policy, "evil.localhost", 3001, address),
                "{address} must be refused"
            );
        }
        assert!(evaluate(&policy, "evil.localhost", 3001, "127.0.0.1"));
        assert!(evaluate(&policy, "evil.localhost", 3001, "::1"));
    }

    #[test]
    fn parses_hosts_file_loopback_entries_strictly() {
        let parsed = parse_hosts_loopback_entries(
            "\u{feff}# local dev hosts\r\n\
             127.0.0.1\tapp.dev.example  ASSETS.DEV.EXAMPLE. # inline comment\r\n\
             ::1 v6.dev.example\r\n\
             ::ffff:127.0.0.1 mapped.dev.example\r\n\
             127.0.0.1 conflicted.example\r\n\
             93.184.216.34 conflicted.example\r\n\
             127.0.0.1 metadata.google.internal\r\n\
             192.168.1.50 lan.dev.example\r\n\
             64:ff9b::127.0.0.1 nat64.example\r\n\
             2002:7f00:1::1 sixtofour.example\r\n\
             2130706433 decimal.example\r\n\
             0x7f000001 hex.example\r\n\
             127.1 shorthand.example\r\n\
             ::1%lo zoned.example\r\n",
        );
        for name in
            ["app.dev.example", "assets.dev.example", "v6.dev.example", "mapped.dev.example"]
        {
            assert!(parsed.contains(name), "{name} must be authorized");
        }
        for name in [
            "conflicted.example",
            "metadata.google.internal",
            "lan.dev.example",
            "nat64.example",
            "sixtofour.example",
            "decimal.example",
            "hex.example",
            "shorthand.example",
            "zoned.example",
        ] {
            assert!(!parsed.contains(name), "{name} must not be authorized");
        }
    }

    #[tokio::test]
    async fn allows_unambiguous_hosts_file_aliases_and_blocks_unapproved_names_and_ports() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (policy, _) = policy_in(
            &dir,
            "127.0.0.1 app.dev.example assets.dev.example\n::1 v6.dev.example\n\
             127.0.0.1 conflicted.example\n93.184.216.34 conflicted.example\n",
        );
        lock(&policy.state).reserved_ports.insert(4096);
        let resolver = FakeResolver::default();
        resolver.answer("assets.dev.example", &["127.0.0.1"]);
        resolver.answer("v6.dev.example", &["::1"]);
        resolver.answer("conflicted.example", &["127.0.0.1"]);
        resolver.answer("127.0.0.1.evil.example", &["127.0.0.1"]);

        assert_eq!(
            resolve(&policy, &resolver, "assets.dev.example", 3001).await.expect("hosts alias"),
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        );
        assert!(resolve(&policy, &resolver, "assets.dev.example", 24678).await.is_ok());
        assert_eq!(
            resolve(&policy, &resolver, "v6.dev.example", 3001).await.expect("hosts alias v6"),
            vec!["::1".parse::<IpAddr>().expect("address")]
        );
        assert!(resolve(&policy, &resolver, "assets.dev.example", 22).await.is_err());
        assert!(resolve(&policy, &resolver, "assets.dev.example", 4096).await.is_err());
        assert!(resolve(&policy, &resolver, "conflicted.example", 3001).await.is_err());
        assert!(resolve(&policy, &resolver, "127.0.0.1.evil.example", 3001).await.is_err());
    }

    #[tokio::test]
    async fn rejects_mixed_answers_and_sticky_class_changes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (policy, hosts) = policy_in(&dir, "");
        let mixed = FakeResolver::default();
        mixed.answer("preview.example", &["93.184.216.34", "::1"]);
        policy.grant("preview.example", &[5173]).expect("grant");
        let error = resolve(&policy, &mixed, "preview.example", 5173).await.expect_err("mixed");
        assert!(error.contains("mixed address classes"));

        let pins = Arc::new(Mutex::new(PinStore::default()));
        let public_then_loopback = FakeResolver::default();
        public_then_loopback.answer("edited-live.example", &["93.184.216.34"]);
        let mut config_a = config(&hosts, Arc::clone(&pins));
        config_a.allow_private_lan = false;
        let policy_a = Policy::new(config_a);
        resolve(&policy_a, &public_then_loopback, "edited-live.example", 3001)
            .await
            .expect("public first");

        std::fs::write(&hosts, "127.0.0.1 edited-live.example\n").expect("edit hosts");
        public_then_loopback.answer("edited-live.example", &["127.0.0.1"]);
        let error = resolve(&policy_a, &public_then_loopback, "edited-live.example", 3001)
            .await
            .expect_err("class changed");
        assert_eq!(error, "Target blocked by egress policy: DNS address class changed.");
        assert!(!error.contains("127.0.0.1"));

        let private_later = FakeResolver::default();
        private_later.answer("rebind.evil.example", &["93.184.216.34"]);
        policy_a.grant("rebind.evil.example", &[3001]).expect("grant");
        resolve(&policy_a, &private_later, "rebind.evil.example", 3001).await.expect("public");
        private_later.answer("rebind.evil.example", &["192.168.1.50"]);
        assert!(resolve(&policy_a, &private_later, "rebind.evil.example", 3001).await.is_err());
    }

    #[tokio::test]
    async fn local_pins_stay_when_the_public_table_is_full() {
        let dir = tempfile::tempdir().expect("temp dir");
        let hosts = dir.path().join("hosts");
        std::fs::write(&hosts, "127.0.0.1 app.dev.example assets.dev.example\n").expect("hosts");
        let pins = Arc::new(Mutex::new(PinStore::new(2, 4)));
        let policy = Policy::new(config(&hosts, pins));
        let resolver = FakeResolver::default();
        resolver.answer("a.example", &["93.184.216.34"]);
        resolver.answer("b.example", &["93.184.216.34"]);
        resolver.answer("c.example", &["93.184.216.34"]);
        resolver.answer("app.dev.example", &["127.0.0.1"]);
        resolver.answer("assets.dev.example", &["127.0.0.1"]);
        resolve(&policy, &resolver, "a.example", 443).await.expect("a");
        resolve(&policy, &resolver, "b.example", 443).await.expect("b");
        let full =
            resolve(&policy, &resolver, "c.example", 443).await.expect_err("public table full");
        assert!(full.contains("pin capacity exceeded"));
        resolve(&policy, &resolver, "a.example", 443)
            .await
            .expect("pinned public host still works");

        policy.grant("app.dev.example", &[80]).expect("grant");
        resolve(&policy, &resolver, "app.dev.example", 80).await.expect("local app");
        resolve(&policy, &resolver, "assets.dev.example", 3001).await.expect("local asset");
        resolver.answer("app.dev.example", &["93.184.216.34"]);
        resolver.answer("assets.dev.example", &["93.184.216.34"]);
        assert!(resolve(&policy, &resolver, "app.dev.example", 80).await.is_err());
        assert!(resolve(&policy, &resolver, "assets.dev.example", 3001).await.is_err());
    }

    #[tokio::test]
    async fn a_cancelled_lookup_records_no_pin() {
        let dir = tempfile::tempdir().expect("temp dir");
        let pins = Arc::new(Mutex::new(PinStore::default()));
        let policy = Policy::new(config(&dir.path().join("hosts"), Arc::clone(&pins)));
        let cancelled = tokio::time::timeout(
            std::time::Duration::from_millis(20),
            policy.resolve_target(&PendingResolver, "aborted.example", 443),
        )
        .await;
        assert!(cancelled.is_err());
        let store = lock(&pins);
        assert!(store.pinned("aborted.example").is_none());
    }

    #[test]
    fn allow_private_lan_reads_only_the_three_true_values() {
        assert!(allow_private_lan(Some(" YES ")));
        assert!(allow_private_lan(Some("1")));
        assert!(!allow_private_lan(Some("on")));
        assert!(!allow_private_lan(None));
    }
}
