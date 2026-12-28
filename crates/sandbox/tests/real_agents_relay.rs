//! Which hosts the real agents ask the relay for, with every host refused, so that nothing leaves the
//! computer. Each agent starts with a temporary home, no sign-in and no key. Every host that the agent's
//! service list allows is routed to a closed port on this computer, so no connection can leave, and
//! the log shows which host names the agent asked for. Run by hand, with the
//! program paths given:
//! `REAL_CLAUDE=... REAL_CODEX=... REAL_OPENCODE=... cargo test -p yukioshi-agent-sandbox --test real_agents_relay -- --ignored --nocapture`
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use yukioshi_agent_protocol::{Access, Network, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Homes, Jail, Layout, RelayOptions, Sandbox, Setting};

const WAIT: Duration = Duration::from_secs(30);

fn check(name: &str, agent: Agent, program: &str, args: &[&str]) {
    let Ok(binary) = std::env::var(program) else {
        println!("{name}: skipped, {program} is not set");
        return;
    };
    // Outside /tmp: Codex refuses a home folder under the system temporary folder.
    let root = tempfile::Builder::new().prefix("rw").tempdir_in("/var/tmp/yukioshi-work").unwrap();
    let (home, project) = (root.path().join("home"), root.path().join("project"));
    for folder in [&home, &project, &root.path().join("backend"), &root.path().join("jobs")] {
        fs::create_dir_all(folder).unwrap();
    }
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = log.clone();
    let sandbox = Sandbox::new(
        Setting::On,
        Layout {
            home: home.clone(),
            backend: root.path().join("backend"),
            job_tools: root.path().join("jobs"),
        },
    )
    .with_homes(Homes {
        xdg_config: Some(home.join(".config")),
        xdg_data: Some(home.join(".local/share")),
        ..Homes::default()
    })
    .with_relay_options(RelayOptions {
        forwarder: Some(PathBuf::from(env!("CARGO_BIN_EXE_yukioshi-relay-forward"))),
        hosts: Vec::new(),
        log: Some(Arc::new(move |line: String| sink.lock().unwrap().push(line))),
        names: agent
            .service_hosts()
            .iter()
            .map(|host| ((*host).to_owned(), "127.0.0.1:9".parse().unwrap()))
            .collect(),
    });
    let jail = Jail {
        agent,
        project: project.clone(),
        access: Access::Project,
        network: Network::Service,
        endpoint: None,
        relay: None,
    };
    let spec = ProcessSpec {
        program: PathBuf::from(binary),
        args: args.iter().map(Into::into).collect(),
        cwd: project.clone(),
        env_set: BTreeMap::from([
            ("HOME".to_owned(), home.display().to_string()),
            ("XDG_CONFIG_HOME".to_owned(), home.join(".config").display().to_string()),
            ("XDG_DATA_HOME".to_owned(), home.join(".local/share").display().to_string()),
        ]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let wrapped = runtime.block_on(sandbox.wrap_for(spec, &jail)).expect("the sandbox starts");
    let mut command = Command::new(&wrapped.program);
    command
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .envs(&wrapped.env_set)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if started.elapsed() > WAIT {
            let _ = child.kill();
            break None;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let output = child.wait_with_output().unwrap();
    let mut lines = log.lock().unwrap().clone();
    lines.sort();
    lines.dedup();
    println!("{name}: status {status:?}, relay lines {lines:?}");
    let text = String::from_utf8_lossy(&output.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&output.stderr).lines())
        .take(6)
        .map(str::to_owned)
        .collect::<Vec<_>>();
    println!("{name}: first output lines {text:?}");
    // Only the agent's own service hosts may be asked for; each one ends at the closed local port.
    let own = agent.service_hosts();
    for line in &lines {
        let host = line.rsplit(' ').next().unwrap_or_default();
        assert!(own.contains(&host) || line.starts_with("denied"), "an unexpected host: {line}");
    }
}

#[test]
#[ignore = "runs the real agents by hand, with every host refused"]
fn the_real_agents_ask_the_relay_for_their_hosts_and_nothing_gets_through() {
    check("claude", Agent::Claude, "REAL_CLAUDE", &["-p", "hello"]);
    check("codex", Agent::Codex, "REAL_CODEX", &["exec", "--skip-git-repo-check", "hello"]);
    check("opencode", Agent::OpenCode, "REAL_OPENCODE", &["run", "hello"]);
}
