//! The `service` network level on Linux: a job reaches only the hosts that its relay lets through,
//! and nothing else on the network. Real bubblewrap runs, with a fake service on the host.
#![cfg(target_os = "linux")]

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Output};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;
use yukioshi_agent_protocol::{
    Access, AdapterEvent, AgentKind, EventBody, HostNotes, Network, ProcessSpec, SandboxPlan,
};
use yukioshi_agent_sandbox::{
    Agent, Homes, Jail, Layout, RelayOptions, Sandbox, SandboxError, Setting, Wrapped,
};

const FORWARDER: &str = env!("CARGO_BIN_EXE_yukioshi-relay-forward");

struct Fixture {
    _dir: TempDir,
    home: PathBuf,
    jobs: PathBuf,
    project: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let home = root.join("home");
    let jobs = root.join("jobs");
    let project = root.join("project");
    for folder in [&home, &jobs, &project, &home.join("backend")] {
        fs::create_dir_all(folder).unwrap();
    }
    fs::write(project.join("main.txt"), "project").unwrap();
    Fixture { _dir: dir, home, jobs, project }
}

type Log = Arc<Mutex<Vec<String>>>;

fn sandbox(f: &Fixture, hosts: &[&str], names: HashMap<String, SocketAddr>) -> (Sandbox, Log) {
    let log: Log = Arc::default();
    let sink = log.clone();
    let layout =
        Layout { home: f.home.clone(), backend: f.home.join("backend"), job_tools: f.jobs.clone() };
    let options = RelayOptions {
        forwarder: Some(PathBuf::from(FORWARDER)),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        log: Some(Arc::new(move |line: String| sink.lock().unwrap().push(line))),
        names,
    };
    (
        Sandbox::new(Setting::On, layout).with_homes(Homes::default()).with_relay_options(options),
        log,
    )
}

fn jail(f: &Fixture, network: Network) -> Jail {
    Jail {
        agent: Agent::Other,
        project: f.project.clone(),
        access: Access::Project,
        network,
        endpoint: None,
        relay: None,
    }
}

fn spec(f: &Fixture, script: &str) -> ProcessSpec {
    ProcessSpec {
        program: PathBuf::from("/bin/bash"),
        args: vec!["-c".into(), script.into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::from([("HOME".to_owned(), f.home.display().to_string())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

fn pollster<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

fn command(wrapped: &yukioshi_agent_sandbox::Wrapped) -> Command {
    let mut command = Command::new(&wrapped.program);
    command
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .envs(&wrapped.env_set)
        .env("PATH", "/usr/bin:/bin");
    command
}

fn run(sandbox: &Sandbox, jail: &Jail, spec: ProcessSpec) -> Output {
    let wrapped = pollster(sandbox.wrap_for(spec, jail)).expect("the sandbox starts");
    command(&wrapped).output().expect("the sandbox runs")
}

/// A fake service on the host: it answers one connection with `pong` after `ping`.
fn fake_service() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut ping = [0u8; 4];
            if stream.read_exact(&mut ping).is_ok() {
                let _ = stream.write_all(b"pong");
            }
        }
    });
    address
}

/// The processes whose process group is `group`, read from /proc.
fn group_members(group: libc::pid_t) -> Vec<libc::pid_t> {
    let mut members = Vec::new();
    for entry in fs::read_dir("/proc").unwrap().flatten() {
        let Some(pid) =
            entry.file_name().to_str().and_then(|name| name.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        // The fields after the name in brackets: state, parent, process group.
        let after = stat.rsplit_once(')').map(|(_, after)| after).unwrap_or_default();
        if after.split_whitespace().nth(2).and_then(|field| field.parse::<libc::pid_t>().ok())
            == Some(group)
        {
            members.push(pid);
        }
    }
    members
}

/// Bash lines that ask the relay (from HTTPS_PROXY) for a CONNECT and print the answer's first line.
fn is_bwrap(pid: libc::pid_t) -> bool {
    fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|name| name.trim() == "bwrap")
}

fn connect_to(host: &str) -> String {
    format!(
        "p=${{HTTPS_PROXY##*:}}; exec 3<>/dev/tcp/127.0.0.1/$p || exit 3; \
         printf 'CONNECT {host}:443 HTTP/1.1\\r\\nHost: {host}:443\\r\\n\\r\\n' >&3; \
         read -r line <&3; echo \"$line\"; while IFS= read -r h <&3 && [ -n \"${{h%$'\\r'}}\" ]; do :; done; "
    )
}

#[test]
fn an_allowed_host_is_reached_through_the_relay() {
    let f = fixture();
    let service = fake_service();
    let (sandbox, log) =
        sandbox(&f, &["fake.test"], HashMap::from([("fake.test".to_owned(), service)]));
    let script = format!(
        "{}printf ping >&3; read -r -N4 reply <&3; echo \"$reply\"",
        connect_to("fake.test")
    );
    let out = run(&sandbox, &jail(&f, Network::Service), spec(&f, &script));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        text.contains("200 Connection Established"),
        "{text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("pong"), "{text}");
    assert!(log.lock().unwrap().contains(&"allowed fake.test".to_owned()));
}

#[test]
fn another_host_is_refused_by_the_relay_with_a_message_about_the_setting() {
    let f = fixture();
    let (sandbox, log) = sandbox(&f, &["fake.test"], HashMap::new());
    let script = format!("{}cat <&3", connect_to("example.com"));
    let out = run(&sandbox, &jail(&f, Network::Service), spec(&f, &script));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("403"), "{text}");
    assert!(text.contains("allow_hosts"), "{text}");
    assert_eq!(log.lock().unwrap().as_slice(), ["denied example.com"]);
}

#[test]
fn direct_tcp_and_dns_are_impossible_from_the_job() {
    let f = fixture();
    let service = fake_service();
    let (sandbox, _log) =
        sandbox(&f, &["fake.test"], HashMap::from([("fake.test".to_owned(), service)]));
    let script = format!(
        "if exec 4<>/dev/tcp/127.0.0.1/{port} 2>/dev/null; then echo host-loopback-reached; fi; \
         if exec 5<>/dev/tcp/1.1.1.1/443 2>/dev/null; then echo direct-tcp-reached; fi; \
         if getent hosts example.com >/dev/null 2>&1; then echo dns-reached; fi; \
         echo checked",
        port = service.port()
    );
    let out = run(&sandbox, &jail(&f, Network::Service), spec(&f, &script));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(text, "checked\n", "{text}");
}

#[test]
fn a_name_that_resolves_to_a_private_address_is_refused_after_resolving() {
    let f = fixture();
    let (sandbox, log) = sandbox(&f, &["localhost"], HashMap::new());
    let script = format!("{}cat <&3", connect_to("localhost"));
    let out = run(&sandbox, &jail(&f, Network::Service), spec(&f, &script));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("403"), "{text}");
    assert!(log.lock().unwrap().contains(&"refused private address for localhost".to_owned()));
}

#[test]
fn abstract_sockets_and_host_loopback_are_unreachable_from_the_job() {
    let f = fixture();
    let name = format!("yukioshi-relay-test-{}", std::process::id());
    let address = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
    let _abstract_listener = UnixListener::bind_addr(&address).unwrap();
    let host_tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let script = format!(
        "python3 -I -c \"import socket\n\
         s=socket.socket(socket.AF_UNIX)\n\
         try:\n s.connect(b'\\0{name}'); print('abstract-reached')\n\
         except OSError: print('abstract-blocked')\n\
         try:\n socket.create_connection(('127.0.0.1', {port}), 2); print('tcp-reached')\n\
         except OSError: print('tcp-blocked')\"",
        port = host_tcp.local_addr().unwrap().port()
    );
    let (sandbox, _log) = sandbox(&f, &[], HashMap::new());
    let out = run(&sandbox, &jail(&f, Network::Service), spec(&f, &script));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert_eq!(
        text,
        "abstract-blocked\ntcp-blocked\n",
        "{text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_relay_and_its_forwarder_end_with_the_job() {
    let f = fixture();
    let (sandbox, _log) = sandbox(&f, &[], HashMap::new());
    let wrapped =
        pollster(sandbox.wrap_for(spec(&f, "echo done"), &jail(&f, Network::Service))).unwrap();
    let socket = wrapped
        .args
        .iter()
        .map(PathBuf::from)
        .find(|path| path.ends_with("relay.sock"))
        .expect("the relay socket is bound into the job");
    assert!(socket.exists(), "the relay socket exists while the job is wrapped");
    let out = command(&wrapped).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "done\n");
    drop(wrapped);
    assert!(!socket.exists(), "the relay socket is gone with the job");
    assert!(!socket.parent().unwrap().exists(), "the relay folder is gone with the job");
}

#[test]
fn ctrl_c_reaches_the_job_and_the_relay_still_works_after_it() {
    let f = fixture();
    let service = fake_service();
    let (sandbox, _log) =
        sandbox(&f, &["fake.test"], HashMap::from([("fake.test".to_owned(), service)]));
    // The program says when its trap is set, so that the signal cannot arrive before it.
    let script = format!(
        "trap 'echo trapped' INT; echo ready; end=$((SECONDS+1)); while ((SECONDS < end)); do :; done; {}echo after",
        connect_to("fake.test")
    );
    let wrapped =
        pollster(sandbox.wrap_for_own_terminal(spec(&f, &script), &jail(&f, Network::Service)))
            .unwrap();
    let mut child =
        command(&wrapped).process_group(0).stdout(std::process::Stdio::piped()).spawn().unwrap();
    let mut stdout = std::io::BufReader::new(child.stdout.take().unwrap());
    let mut ready = String::new();
    std::io::BufRead::read_line(&mut stdout, &mut ready).unwrap();
    assert_eq!(ready, "ready\n");
    // The monitor of the sandbox is the group's leader and dies of the signal with the whole sandbox,
    // so Ctrl-C is sent to the other members of the group: the program and the forwarder.
    let monitor = child.id() as libc::pid_t;
    // The bubblewrap processes of the sandbox are left out: each one dies of the signal, and with it
    // the whole sandbox (that is its design), before the program can answer it. Only the program and
    // the forwarder are meant to be checked here.
    for pid in group_members(monitor).into_iter().filter(|pid| *pid != monitor && !is_bwrap(*pid)) {
        // SAFETY: a member of the process group that this test created.
        unsafe {
            libc::kill(pid, libc::SIGINT);
        }
    }
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "status {status:?}: {rest}");
    assert!(rest.contains("trapped"), "the program must receive Ctrl-C: {rest}");
    assert!(rest.contains("200 Connection Established"), "the relay must survive Ctrl-C: {rest}");
    assert!(rest.contains("after"), "{rest}");
}

#[test]
fn the_service_level_without_a_forwarder_is_refused_and_full_is_not_changed() {
    let f = fixture();
    let layout =
        Layout { home: f.home.clone(), backend: f.home.join("backend"), job_tools: f.jobs.clone() };
    let sandbox = Sandbox::new(Setting::On, layout).with_homes(Homes::default());
    let error = pollster(sandbox.wrap_for(spec(&f, "true"), &jail(&f, Network::Service)))
        .expect_err("a service job without a forwarder must not start");
    assert!(matches!(error, SandboxError::Unavailable { .. }), "{error}");
    let full = pollster(sandbox.wrap_for(spec(&f, "true"), &jail(&f, Network::Full)));
    assert!(full.is_ok(), "the full level does not need the relay");
}

/// The plan of a job's sandbox at the `service` level, with the job's host notes.
fn plan_for(notes: HostNotes) -> SandboxPlan {
    SandboxPlan {
        outer_required: false,
        agent: AgentKind::Claude,
        access: Access::Project,
        network: Network::Service,
        isolation: Default::default(),
        endpoint: None,
        notes: Some(notes),
    }
}

/// Starts a script in a job's sandbox without waiting for it. The wrapped job is returned with the
/// child: dropping it would remove what the sandbox still needs while the program starts.
fn start_for_job(
    sandbox: &Sandbox,
    f: &Fixture,
    notes: HostNotes,
    script: &str,
) -> (Child, Wrapped) {
    let plan = plan_for(notes);
    let wrapped = pollster(sandbox.wrap_plan(spec(f, script), &plan)).expect("the sandbox starts");
    let child = command(&wrapped)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the sandbox runs");
    (child, wrapped)
}

/// Runs a script in a job's sandbox, through a plan that carries the job's host notes.
fn run_for_job(sandbox: &Sandbox, f: &Fixture, notes: HostNotes, script: &str) -> Output {
    let (child, _wrapped) = start_for_job(sandbox, f, notes, script);
    child.wait_with_output().expect("the sandbox runs")
}

/// The notices that arrive within `wait`, read until it is over.
fn notices_within(
    events: &mut tokio::sync::mpsc::Receiver<AdapterEvent>,
    wait: Duration,
) -> Vec<String> {
    let until = std::time::Instant::now() + wait;
    let mut texts = Vec::new();
    loop {
        while let Ok(event) = events.try_recv() {
            if let EventBody::Notice { text, .. } = event.body {
                texts.push(text);
            }
        }
        if std::time::Instant::now() >= until {
            return texts;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn refused_hosts_are_told_to_the_job_in_at_most_three_notices_and_telemetry_is_only_logged() {
    let f = fixture();
    let (sandbox, log) = sandbox(&f, &["fake.test"], HashMap::new());
    let (sender, mut events) = tokio::sync::mpsc::channel(64);
    // A five second window instead of the three of production: the four programs start at once,
    // and a loaded machine can take longer than three seconds to start them all.
    let notes = HostNotes::with_pause(sender, Duration::from_secs(5));
    // The same host twice, a telemetry host and another host, all at once: one window, one notice.
    let hosts = ["example.com", "example.com", "mcp-proxy.anthropic.com", "second.example"];
    let started: Vec<(&str, (Child, Wrapped))> = hosts
        .into_iter()
        .map(|host| {
            let script = format!("{}cat <&3", connect_to(host));
            (host, start_for_job(&sandbox, &f, notes.clone(), &script))
        })
        .collect();
    for (host, (child, _wrapped)) in started {
        let out = child.wait_with_output().expect("the sandbox runs");
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(text.contains("403"), "{host}: {text}");
    }
    // The notice comes after the window, and then only once.
    let told = notices_within(&mut events, Duration::from_secs(6));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("example.com") && told[0].contains("second.example"), "{}", told[0]);
    assert!(told[0].contains("allow_hosts"), "{}", told[0]);
    assert!(!told[0].contains("mcp-proxy"), "{}", told[0]);
    // A host that no notice named yet gets a later notice of its own, two at most. A host that was
    // named, and every host after the third notice, is only logged.
    for (host, noted) in [
        ("third.example", true),
        ("third.example", false),
        ("fourth.example", true),
        ("fifth.example", false),
    ] {
        let script = format!("{}cat <&3", connect_to(host));
        let late = run_for_job(&sandbox, &f, notes.clone(), &script);
        assert!(String::from_utf8_lossy(&late.stdout).contains("403"), "{host}");
        let told = notices_within(&mut events, Duration::from_secs(6));
        assert_eq!(told.len(), usize::from(noted), "{host}: {told:?}");
        assert!(told.iter().all(|text| text.contains(host)), "{host}: {told:?}");
    }
    assert!(log.lock().unwrap().contains(&"denied third.example".to_owned()));
    assert!(log.lock().unwrap().contains(&"denied fifth.example".to_owned()));
    assert!(log.lock().unwrap().contains(&"denied mcp-proxy.anthropic.com".to_owned()));
}
