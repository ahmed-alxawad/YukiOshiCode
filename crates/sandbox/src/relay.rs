//! The network of a job or a terminal at the `service` level. Outside the sandbox, a relay lets
//! only the hosts of the agent's service through, as HTTP CONNECT on port 443. Inside the sandbox,
//! a forwarder turns the program's loopback proxy into a connection to that relay. The sandbox
//! itself has no network: no direct TCP, no DNS, no host loopback and no abstract socket.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use yukioshi_agent_protocol::HostNotes;

/// The port that the relay's loopback proxy is given for the program. It is a number only: the
/// forwarder listens on it inside the sandbox's own network namespace.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// The time for the whole CONNECT request line and headers. It is one deadline, not a limit per
/// byte, so a client that trickles bytes cannot hold a thread for hours.
const HEAD_WAIT: Duration = Duration::from_secs(10);
/// The longest silence on a tunnel, in either direction, before it ends. A model stream can pause
/// for minutes while the model thinks, so this is generous: it frees only dead or idle tunnels.
const IDLE_WAIT: Duration = Duration::from_secs(30 * 60);
/// How many connections a relay serves at once. A job's tools open a handful; more is a loop or
/// abuse.
const MAX_CONNECTIONS: usize = 64;
const HEAD_LIMIT: usize = 8192;
const SOCKET_NAME: &str = "relay.sock";

/// The time and count limits of a relay. Production uses the defaults; tests shorten them.
#[derive(Clone, Copy)]
struct Limits {
    head: Duration,
    idle: Duration,
    connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { head: HEAD_WAIT, idle: IDLE_WAIT, connections: MAX_CONNECTIONS }
    }
}

/// The open tunnels of a relay, by number: the server and client sockets, kept so that dropping the
/// relay can shut them down. A tunnel removes itself when it ends.
type Tunnels = Mutex<HashMap<usize, (TcpStream, UnixStream)>>;
static NEXT_TUNNEL: AtomicUsize = AtomicUsize::new(0);

/// The user's own extra hosts, which can be narrowed while the relay runs.
#[derive(Clone)]
pub struct UserHosts {
    /// The hosts of the agent's service. They never depend on the user's list.
    pub service: Vec<String>,
    /// The extra hosts the user allows now, as the sandbox holds them.
    pub now: Arc<RwLock<Vec<String>>>,
}

/// What the relay is told at the start.
#[derive(Clone, Default)]
pub struct RelayConfig {
    /// The hosts that may be reached at the start: an exact name, or `.suffix` for every name under the suffix.
    pub hosts: Vec<String>,
    /// The user's extra hosts, when they can change. A host from them must also be in the user's list
    /// now, so a host the user drops stops at once, and a host the user adds waits for a new relay.
    pub user_hosts: Option<UserHosts>,
    /// For tests only: a name that connects straight to this address, without the system resolver
    /// and without the address check. Production never fills it.
    pub names: HashMap<String, SocketAddr>,
    /// Gets one line per request. It holds host names only, never the contents of a connection.
    pub log: Option<Arc<dyn Fn(String) + Send + Sync>>,
    /// Tells the job about a refused host that is not a telemetry or extra host of the table.
    pub notes: Option<HostNotes>,
}

/// One relay for one job or terminal. Dropping it stops it and removes its folder.
pub struct Relay {
    folder: PathBuf,
    socket: PathBuf,
    port: u16,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
    tunnels: Arc<Tunnels>,
}

impl fmt::Debug for Relay {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Relay")
            .field("socket", &self.socket)
            .field("port", &self.port)
            .finish()
    }
}

impl Relay {
    /// Starts a relay in a new folder, which must not exist yet. The folder is private to the user.
    pub fn start(folder: &Path, config: RelayConfig) -> io::Result<Relay> {
        Self::start_with(folder, config, Limits::default())
    }

    fn start_with(folder: &Path, config: RelayConfig, limits: Limits) -> io::Result<Relay> {
        std::fs::DirBuilder::new().mode(0o700).create(folder)?;
        let socket = folder.join(SOCKET_NAME);
        // The address of a unix socket is short (104 bytes on macOS): say what to do about it.
        std::os::unix::net::SocketAddr::from_pathname(&socket).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("socket path {} is too long; use a shorter data folder", socket.display()),
            )
        })?;
        let listener = UnixListener::bind(&socket)?;
        listener.set_nonblocking(true)?;
        let port = free_port()?;
        let stop = Arc::new(AtomicBool::new(false));
        let config = Arc::new(config);
        let flag = stop.clone();
        let tunnels: Arc<Tunnels> = Arc::default();
        let shared = tunnels.clone();
        let open = Arc::new(AtomicUsize::new(0));
        let accept = thread::spawn(move || {
            while !flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if open.fetch_add(1, Ordering::SeqCst) >= limits.connections {
                            open.fetch_sub(1, Ordering::SeqCst);
                            let _ = refuse(
                                &mut stream,
                                "503 Service Unavailable",
                                "too many connections at once",
                            );
                            continue;
                        }
                        let config = config.clone();
                        let (open, tunnels) = (open.clone(), shared.clone());
                        thread::spawn(move || {
                            // Accepted sockets may inherit the listener's mode on some systems.
                            let _ = stream.set_nonblocking(false);
                            serve(stream, &config, limits, &tunnels);
                            open.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                    Err(_) => thread::sleep(Duration::from_millis(20)),
                }
            }
        });
        Ok(Relay {
            folder: folder.to_path_buf(),
            socket,
            port,
            stop,
            accept: Some(accept),
            tunnels,
        })
    }

    /// The Unix socket that the forwarder connects to, inside the job's endpoint folder.
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The loopback port that the forwarder listens on, inside the sandbox.
    pub fn port(&self) -> u16 {
        self.port
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.accept.take() {
            let _ = handle.join();
        }
        // A tunnel that is running would otherwise stay open until its far side closes. A poisoned
        // table still holds the sockets, and a panic here during an unwind would abort the process.
        let tunnels = self.tunnels.lock().unwrap_or_else(PoisonError::into_inner);
        for (server, client) in tunnels.values() {
            let _ = server.shutdown(Shutdown::Both);
            let _ = client.shutdown(Shutdown::Both);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn free_port() -> io::Result<u16> {
    Ok(TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port())
}

/// Serves one CONNECT request, then copies bytes both ways until one side ends.
fn serve(mut client: UnixStream, config: &RelayConfig, limits: Limits, tunnels: &Tunnels) {
    let Some(head) = read_head(&mut client, limits.head) else {
        return;
    };
    let Some((host, port)) = parse_connect(&head) else {
        let _ = refuse(&mut client, "405 Method Not Allowed", "only CONNECT is served");
        return;
    };
    let log = |line: String| {
        if let Some(log) = &config.log {
            log(line);
        }
    };
    if port != 443 {
        log(format!("denied port {port} for {host}"));
        let _ = refuse(&mut client, "403 Forbidden", "only port 443 is served");
        return;
    }
    if !admits(config, &host) {
        log(format!("denied {host}"));
        if let Some(notes) =
            config.notes.as_ref().filter(|_| !crate::agent::is_telemetry_or_extra(&host))
        {
            notes.refused_host(&host);
        }
        let _ = refuse(
            &mut client,
            "403 Forbidden",
            "this host is not in the service list of the agent. A user can allow it with the allow_hosts setting",
        );
        return;
    }
    let addresses: Vec<SocketAddr> = match config.names.get(&host) {
        Some(address) => vec![*address],
        None => match (host.as_str(), 443).to_socket_addrs() {
            Ok(found) => found.collect(),
            Err(_) => {
                log(format!("unresolved {host}"));
                let _ = refuse(&mut client, "502 Bad Gateway", "the host cannot be resolved");
                return;
            }
        },
    };
    if !config.names.contains_key(&host) && addresses.iter().any(|address| special(address.ip())) {
        log(format!("refused private address for {host}"));
        let _ = refuse(
            &mut client,
            "403 Forbidden",
            "the host resolves to a private or special address",
        );
        return;
    }
    let Some(server) = connect_first(&addresses) else {
        log(format!("unreachable {host}"));
        let _ = refuse(&mut client, "502 Bad Gateway", "the host cannot be reached");
        return;
    };
    log(format!("allowed {host}"));
    if client.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").is_err() {
        return;
    }
    // The limit is per read in either direction, so any byte resets it. The socket options are
    // shared by the copies that pipe makes of these streams.
    let _ = client.set_read_timeout(Some(limits.idle));
    let _ = server.set_read_timeout(Some(limits.idle));
    let id = NEXT_TUNNEL.fetch_add(1, Ordering::Relaxed);
    if let (Ok(server_copy), Ok(client_copy)) = (server.try_clone(), client.try_clone()) {
        tunnels.lock().unwrap().insert(id, (server_copy, client_copy));
    }
    pipe(client, server);
    tunnels.lock().unwrap().remove(&id);
}

/// Reads the request head within one deadline for all of it. A read past the deadline fails.
fn read_head(client: &mut UnixStream, wait: Duration) -> Option<String> {
    let until = Instant::now() + wait;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let left = until.checked_duration_since(Instant::now())?;
        client.set_read_timeout(Some(left)).ok()?;
        if client.read(&mut byte).ok()? == 0 {
            return None;
        }
        head.push(byte[0]);
        if head.ends_with(b"\r\n\r\n") {
            return String::from_utf8(head).ok();
        }
        if head.len() > HEAD_LIMIT {
            return None;
        }
    }
}

/// The host and the port of `CONNECT host:port HTTP/1.x`. The host is lower case, without a dot at
/// its end.
pub fn parse_connect(head: &str) -> Option<(String, u16)> {
    let line = head.lines().next()?;
    let mut parts = line.split(' ');
    if parts.next()? != "CONNECT" {
        return None;
    }
    let target = parts.next()?;
    if !parts.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let (host, port) = target.rsplit_once(':')?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    // Only name and address characters may reach the log: a control byte would reach the agent's
    // log and the terminal, where it can be an escape sequence.
    let plain =
        host.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.');
    if host.is_empty() || host.len() > 253 || !plain {
        return None;
    }
    Some((host, port.parse().ok()?))
}

/// Whether a host is in the list: an exact name, or a suffix written as `.name`, which matches every
/// name under it on a label boundary but not the name itself. A suffix is broad: any name under it,
/// including public cloud buckets anyone can create, is reachable, so the defaults use exact names.
/// Whether the relay lets a host through: it must be in the list the relay started with, and when
/// it came from the user's list, it must still be in that list.
pub fn admits(config: &RelayConfig, host: &str) -> bool {
    if !allowed(&config.hosts, host) {
        return false;
    }
    let Some(user) = &config.user_hosts else {
        return true;
    };
    let now = user.now.read().unwrap_or_else(PoisonError::into_inner);
    allowed(&user.service, host) || allowed(&now, host)
}

pub fn allowed(hosts: &[String], host: &str) -> bool {
    hosts.iter().any(|rule| match rule.strip_prefix('.') {
        Some(suffix) => host.len() > suffix.len() + 1 && host.ends_with(&format!(".{suffix}")),
        None => rule.as_str() == host,
    })
}

fn refuse(client: &mut UnixStream, status: &str, reason: &str) -> io::Result<()> {
    let body = format!("yukioshi: {reason}\n");
    let text = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    client.write_all(text.as_bytes())
}

fn connect_first(addresses: &[SocketAddr]) -> Option<TcpStream> {
    addresses.iter().find_map(|address| TcpStream::connect_timeout(address, CONNECT_WAIT).ok())
}

/// Whether an address is one that a job may never reach through the relay: this computer, the
/// local network, link-local, shared, multicast, reserved and documentation addresses. A mapped or
/// translated IPv6 address is judged by the IPv4 address that it carries.
pub fn special(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(address) => special_v4(address),
        IpAddr::V6(address) => {
            if let Some(v4) = address.to_ipv4_mapped() {
                return special_v4(v4);
            }
            let s = address.segments();
            // The deprecated IPv4-compatible ::/96 is refused whole, so ::8.8.8.8 is refused too.
            if s[0..6] == [0; 6] {
                return true;
            }
            // The local-use NAT64 prefix (RFC 8215) is never routed on the internet.
            if s[0..3] == [0x64, 0xff9b, 0x1] {
                return true;
            }
            // 6to4 carries its IPv4 address in the next two words; judge that address.
            if s[0] == 0x2002 {
                return special_v4(embedded_v4(s[1], s[2]));
            }
            if s[0..6] == [0x64, 0xff9b, 0, 0, 0, 0] {
                return special_v4(embedded_v4(s[6], s[7]));
            }
            address.is_loopback()
                || address.is_unspecified()
                || address.is_multicast()
                || (s[0] & 0xfe00) == 0xfc00
                || (s[0] & 0xffc0) == 0xfe80
                || (s[0] & 0xffc0) == 0xfec0
        }
    }
}

fn embedded_v4(high: u16, low: u16) -> Ipv4Addr {
    let [a, b] = high.to_be_bytes();
    let [c, d] = low.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

fn special_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_unspecified()
        || address.is_broadcast()
        || address.is_multicast()
        || address.is_documentation()
        || a == 0
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b & 0xfe) == 18)
        || (a == 192 && b == 88 && c == 99)
        || a >= 240
}

/// Copies both ways until one side ends, then closes the other side's writing too.
fn pipe<A, B>(a: A, b: B)
where
    A: Read + Write + Duplex + Send + 'static,
    B: Read + Write + Duplex + Send + 'static,
{
    let (Ok(mut a_read), Ok(mut b_write)) = (a.duplicate(), b.duplicate()) else {
        return;
    };
    let forward = thread::spawn(move || {
        let _ = io::copy(&mut a_read, &mut b_write);
        b_write.close_write();
    });
    let (mut a, mut b) = (a, b);
    let _ = io::copy(&mut b, &mut a);
    a.close_write();
    let _ = forward.join();
}

/// A stream that can be copied and closed for writing, so that the relay and the forwarder can share
/// one code path for TCP and Unix sockets.
pub trait Duplex: Sized {
    fn duplicate(&self) -> io::Result<Self>;
    fn close_write(&self);
}

impl Duplex for TcpStream {
    fn duplicate(&self) -> io::Result<Self> {
        self.try_clone()
    }
    fn close_write(&self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

impl Duplex for UnixStream {
    fn duplicate(&self) -> io::Result<Self> {
        self.try_clone()
    }
    fn close_write(&self) {
        let _ = UnixStream::shutdown(self, std::net::Shutdown::Write);
    }
}

/// The forwarder, run inside the sandbox: `forward(["<port>", "<socket>", "--", program, args...])`.
/// It listens on the loopback port, connects each connection to the relay socket, and starts the
/// program as its child. It ends with the program, with the same exit code.
pub fn forward(args: &[OsString]) -> i32 {
    let [port, socket, dashes, program, rest @ ..] = args else {
        eprintln!("the relay forwarder needs a port, a socket, -- and a program");
        return 2;
    };
    let Some(port) = port.to_str().and_then(|text| text.parse::<u16>().ok()) else {
        eprintln!("the relay forwarder port is not a number");
        return 2;
    };
    if dashes != "--" {
        eprintln!("the relay forwarder needs -- before the program");
        return 2;
    }
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("the relay forwarder cannot listen on 127.0.0.1:{port}: {error}");
            return 2;
        }
    };
    accept_forwarded(listener, PathBuf::from(socket), MAX_CONNECTIONS);
    hold_stop_signals();
    match std::process::Command::new(program).args(rest).status() {
        Ok(status) => exit_code(status),
        Err(error) => {
            eprintln!("cannot start {}: {error}", program.to_string_lossy());
            127
        }
    }
}

/// Accepts the program's loopback connections and pipes each one to the relay socket. At most
/// `cap` run at once: a connection beyond that is closed at once, before any thread or relay
/// connection is made for it, so a loop in the program cannot exhaust threads or descriptors.
fn accept_forwarded(listener: TcpListener, socket: PathBuf, cap: usize) {
    let open = Arc::new(AtomicUsize::new(0));
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if open.fetch_add(1, Ordering::SeqCst) >= cap {
                open.fetch_sub(1, Ordering::SeqCst);
                // Dropping the stream closes it; the program sees the end of its connection.
                continue;
            }
            let (socket, open) = (socket.clone(), open.clone());
            thread::spawn(move || {
                if let Ok(unix) = UnixStream::connect(&socket) {
                    pipe(stream, unix);
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
}

fn exit_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Ctrl-C reaches the program, which is in the same process group, and so does the SIGTERM that a
/// supervisor sends when it stops a job. The forwarder itself must not die of either first, or the
/// program would be left without its relay while it shuts down. A handler, not an ignore, so that
/// the program starts with the default action again.
fn hold_stop_signals() {
    extern "C" fn on_signal(_: libc::c_int) {}
    // SAFETY: installs a handler that does nothing; the function is async-signal-safe.
    unsafe {
        for signal in [libc::SIGINT, libc::SIGTERM] {
            libc::signal(signal, on_signal as *const () as libc::sighandler_t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_a_relay_with_a_poisoned_tunnel_table_still_cleans_up() {
        let tunnels: Arc<Tunnels> = Arc::default();
        let poisoner = tunnels.clone();
        let _ = std::thread::spawn(move || {
            let _held = poisoner.lock().unwrap();
            panic!("poisons the tunnel table");
        })
        .join();
        let folder = std::env::temp_dir().join(format!("relay-drop-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let relay = Relay {
            folder: folder.clone(),
            socket: folder.join("relay.sock"),
            port: 0,
            stop: Arc::default(),
            accept: None,
            tunnels,
        };
        drop(relay);
        assert!(!folder.exists());
    }

    #[test]
    fn a_term_signal_does_not_end_the_forwarder_while_its_program_runs() {
        // Without the handler this test process itself is ended by the signal, which also fails it.
        hold_stop_signals();
        // SAFETY: sends SIGTERM to this process only; the handler installed above catches it.
        unsafe {
            libc::raise(libc::SIGTERM);
        }
    }

    /// The loopback port of a job is chosen before its forwarder binds it. Another process may take
    /// it in between, and then the forwarder must refuse to start, so that the program never runs
    /// without its relay and nothing else answers for the job.
    #[test]
    fn a_forwarder_whose_port_is_taken_does_not_start_its_program() {
        let taken = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        let folder = tempfile::tempdir().unwrap();
        let marker = folder.path().join("started");
        let script = format!("touch {}", marker.display());
        let args: Vec<OsString> = [
            port.to_string().as_str(),
            folder.path().join("relay.sock").to_str().unwrap(),
            "--",
            "/bin/sh",
            "-c",
            script.as_str(),
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        assert_eq!(forward(&args), 2);
        assert!(!marker.exists(), "the program ran without its forwarder");
        drop(taken);
    }

    #[test]
    fn a_connect_line_gives_the_host_and_the_port() {
        assert_eq!(
            parse_connect("CONNECT API.Example.com.:443 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(("api.example.com".into(), 443))
        );
        assert_eq!(parse_connect("GET / HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT [::1]:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT a.b:443 SPDY/3\r\n\r\n"), None);
    }

    #[test]
    fn a_running_relay_drops_a_user_host_at_once_and_never_gains_one() {
        let user = Arc::new(RwLock::new(vec!["kept.example.com".to_owned()]));
        let config = RelayConfig {
            hosts: vec!["service.example.com".into(), "kept.example.com".into()],
            user_hosts: Some(UserHosts {
                service: vec!["service.example.com".into()],
                now: user.clone(),
            }),
            ..RelayConfig::default()
        };
        assert!(admits(&config, "kept.example.com"));
        assert!(admits(&config, "service.example.com"));
        // Dropped by the user: refused at once, while the service host stays.
        user.write().unwrap().clear();
        assert!(!admits(&config, "kept.example.com"), "a dropped host stops at once");
        assert!(
            admits(&config, "service.example.com"),
            "the service list never depends on the user"
        );
        // Added by the user: not in this relay's list, so it waits for the next relay.
        user.write().unwrap().push("new.example.net".into());
        assert!(!admits(&config, "new.example.net"), "a host added later is not admitted here");
        // A relay without user hosts is judged by its own list only.
        let plain = RelayConfig { hosts: vec!["x.example.com".into()], ..RelayConfig::default() };
        assert!(admits(&plain, "x.example.com") && !admits(&plain, "y.example.com"));
    }

    #[test]
    fn exact_names_and_suffixes_are_matched_on_label_boundaries() {
        let hosts = vec!["api.anthropic.com".to_owned(), ".googleapis.com".to_owned()];
        assert!(allowed(&hosts, "api.anthropic.com"));
        assert!(!allowed(&hosts, "x.api.anthropic.com"));
        assert!(allowed(&hosts, "generativelanguage.googleapis.com"));
        assert!(!allowed(&hosts, "googleapis.com"));
        assert!(!allowed(&hosts, "evilgoogleapis.com"));
        assert!(!allowed(&[], "api.anthropic.com"));
    }

    #[test]
    fn private_loopback_and_special_addresses_are_refused() {
        for address in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.9",
            "192.168.1.1",
            "169.254.1.1",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "240.0.0.1",
            "::1",
            "fe80::1",
            "fd00::1",
            "::ffff:10.0.0.1",
            "64:ff9b::a00:1",
            "::8.8.8.8",
            "2002:c0a8:101::1",
            "64:ff9b:1::1",
            "192.88.99.1",
        ] {
            assert!(special(address.parse().unwrap()), "{address} must be refused");
        }
        for address in ["93.184.216.34", "2606:4700::1111", "8.8.8.8"] {
            assert!(!special(address.parse().unwrap()), "{address} must be allowed");
        }
    }

    #[test]
    fn a_host_with_control_or_other_characters_is_refused_before_the_log() {
        assert_eq!(parse_connect("CONNECT a\u{1b}[31m.example.com:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT a\rb.example.com:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT a_b.example.com:443 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect("CONNECT \u{e9}.example.com:443 HTTP/1.1\r\n\r\n"), None);
        let long = "a".repeat(254);
        assert_eq!(parse_connect(&format!("CONNECT {long}:443 HTTP/1.1\r\n\r\n")), None);
        assert_eq!(
            parse_connect("CONNECT 192.0.2.7:443 HTTP/1.1\r\n\r\n"),
            Some(("192.0.2.7".into(), 443))
        );
    }

    #[test]
    fn a_head_that_trickles_in_is_cut_at_the_deadline() {
        let (mut ours, mut theirs) = UnixStream::pair().unwrap();
        // One byte every 100 ms for 3 s, then silence with the connection still open: a per-byte
        // limit would wait for the next byte for its full length, the deadline must not.
        let (release, held) = std::sync::mpsc::channel::<()>();
        let writer = thread::spawn(move || {
            for _ in 0..30 {
                if theirs.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
            let _ = held.recv();
        });
        let started = Instant::now();
        assert_eq!(read_head(&mut ours, Duration::from_secs(1)), None);
        assert!(started.elapsed() < Duration::from_secs(4), "the deadline must hold");
        drop(release);
        drop(ours);
        writer.join().unwrap();
    }

    /// A host that accepts one connection, and reports when that connection ends.
    fn silent_host() -> (SocketAddr, std::sync::mpsc::Receiver<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buffer = [0u8; 64];
            while matches!(stream.read(&mut buffer), Ok(n) if n > 0) {}
            let _ = done.send(());
        });
        (address, ended)
    }

    fn config_for(name: &str, address: SocketAddr) -> RelayConfig {
        RelayConfig {
            hosts: vec![name.to_owned()],
            names: HashMap::from([(name.to_owned(), address)]),
            ..RelayConfig::default()
        }
    }

    fn open_tunnel(relay: &Relay, name: &str) -> UnixStream {
        let mut client = UnixStream::connect(relay.socket()).unwrap();
        client.write_all(format!("CONNECT {name}:443 HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
        let mut answer = [0u8; 39];
        client.read_exact(&mut answer).unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 200"));
        client
    }

    #[test]
    fn dropping_the_relay_ends_a_running_tunnel() {
        let dir = tempfile::tempdir().unwrap();
        let (address, ended) = silent_host();
        let relay =
            Relay::start(&dir.path().join("relay"), config_for("example.test", address)).unwrap();
        let _client = open_tunnel(&relay, "example.test");
        drop(relay);
        ended
            .recv_timeout(Duration::from_secs(5))
            .expect("the far side must see the tunnel end when the relay is dropped");
    }

    #[test]
    fn a_silent_tunnel_ends_after_the_idle_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (address, ended) = silent_host();
        let limits = Limits { idle: Duration::from_secs(1), ..Limits::default() };
        let relay = Relay::start_with(
            &dir.path().join("relay"),
            config_for("example.test", address),
            limits,
        )
        .unwrap();
        let mut client = open_tunnel(&relay, "example.test");
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut byte = [0u8; 1];
        assert_eq!(client.read(&mut byte).unwrap(), 0, "the tunnel must end by itself");
        ended.recv_timeout(Duration::from_secs(5)).unwrap();
    }

    #[test]
    fn a_busy_tunnel_is_kept_open_past_the_idle_limit() {
        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            // A byte every 300 ms for 3 s, with the idle limit at 1 s: a pause-free stream.
            for _ in 0..10 {
                let _ = stream.write_all(b"x");
                thread::sleep(Duration::from_millis(300));
            }
        });
        let limits = Limits { idle: Duration::from_secs(1), ..Limits::default() };
        let relay = Relay::start_with(
            &dir.path().join("relay"),
            config_for("example.test", address),
            limits,
        )
        .unwrap();
        let mut client = open_tunnel(&relay, "example.test");
        client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut received = Vec::new();
        client.read_to_end(&mut received).unwrap();
        assert_eq!(received.len(), 10);
    }

    #[test]
    fn a_connection_beyond_the_cap_is_refused_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits { connections: 2, ..Limits::default() };
        let relay =
            Relay::start_with(&dir.path().join("relay"), RelayConfig::default(), limits).unwrap();
        // Two connections that never send a head hold the cap.
        let _held: Vec<UnixStream> =
            (0..2).map(|_| UnixStream::connect(relay.socket()).unwrap()).collect();
        let mut extra = UnixStream::connect(relay.socket()).unwrap();
        extra.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut answer = String::new();
        extra.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 503"), "got {answer:?}");
    }

    #[test]
    fn a_forwarded_connection_beyond_the_cap_is_closed_at_once() {
        use std::os::unix::net::UnixListener;
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("relay.sock");
        let unix = UnixListener::bind(&socket).unwrap();
        // A fake relay that takes connections and never answers, so they stay open.
        let kept = Arc::new(Mutex::new(Vec::new()));
        let keep = kept.clone();
        thread::spawn(move || {
            for connection in unix.incoming().flatten() {
                keep.lock().unwrap().push(connection);
            }
        });
        let tcp = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = tcp.local_addr().unwrap();
        accept_forwarded(tcp, socket, 2);
        let _open: Vec<TcpStream> = (0..2).map(|_| TcpStream::connect(address).unwrap()).collect();
        let mut extra = TcpStream::connect(address).unwrap();
        extra.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        // Closed at once means end of file; without the cap the connection stays open and times out.
        let mut answer = Vec::new();
        extra.read_to_end(&mut answer).unwrap();
        assert!(answer.is_empty());
    }
}
