//! The installed agent programs, started inside the sandbox for a handshake only: `--version`,
//! the probe, and a session opened at each access level. No message and no turn is ever sent, so
//! no quota is used. Every program gets a temporary home and project, and the real home folder and
//! its sign-ins are never read. Ignored by default; run it on purpose with
//! `cargo test -p yukioshi-agentd --test real_agents -- --ignored --nocapture`.
#![cfg(unix)]

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use tokio::sync::mpsc;
use yukioshi_agent_acp::{AcpAdapter, Launch};
use yukioshi_agent_claude::ClaudeAdapter;
use yukioshi_agent_codex::CodexAdapter;
use yukioshi_agent_protocol::{
    Access, Action, Adapter, Effect, Policy, PolicyRule, ProcessSpec, SessionSpec, Spawner,
};
use yukioshi_agent_sandbox::{Layout, Sandbox, Setting};
use yukioshi_agent_supervisor::Supervisor;

const LIMIT: Duration = Duration::from_secs(30);

/// The environment that the agents keep: the rest is cleared, so that this session's variables and
/// any keys do not reach them.
const KEEP: [&str; 3] = ["PATH", "LANG", "TERM"];

fn installed(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(name)).find(|file| file.is_file())
}

/// Every file and folder below `dir`, as paths relative to it.
fn listing(dir: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            out.insert(path.strip_prefix(root).unwrap_or(&path).display().to_string());
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                walk(root, &path, out);
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(dir, dir, &mut out);
    out
}

/// Sets the environment of this process for one run: nothing of the real home folder or of this
/// session is left in it.
fn set_environment(home: &Path) {
    for (name, _) in std::env::vars() {
        if !KEEP.contains(&name.as_str()) {
            // SAFETY-free: the test is the only user of the environment in this process.
            unsafe { std::env::remove_var(&name) };
        }
    }
    let set = |name: &str, value: &Path| unsafe { std::env::set_var(name, value) };
    set("HOME", home);
    set("XDG_CONFIG_HOME", &home.join(".config"));
    set("XDG_DATA_HOME", &home.join(".local/share"));
    set("XDG_STATE_HOME", &home.join(".local/state"));
    set("XDG_CACHE_HOME", &home.join(".cache"));
    set("CODEX_HOME", &home.join(".codex"));
}

/// Allows every action, which the agents that cannot ask need before a session can open. No message
/// is sent, so nothing runs.
fn allow_everything() -> Vec<PolicyRule> {
    [Action::Command, Action::Edit, Action::Network, Action::Read, Action::Tool]
        .into_iter()
        .map(|action| PolicyRule { action, pattern: "*".into(), effect: Effect::Allow })
        .collect()
}

/// Starts the program directly, as the backend would, and reports how it ended or what it printed
/// to stderr in the first seconds. Never sends anything to it.
async fn raw(spawner: &Arc<dyn Spawner>, program: &Path, args: &[&str], cwd: &Path) -> String {
    let spec = ProcessSpec {
        program: program.to_path_buf(),
        args: args.iter().map(|arg| arg.into()).collect(),
        cwd: cwd.to_path_buf(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    match spawner.spawn(spec).await {
        Err(error) => format!("raw {args:?}: cannot start: {error}"),
        Ok(io) => {
            let ended = tokio::time::timeout(Duration::from_secs(4), io.control.wait()).await;
            let tail: String = io
                .control
                .stderr_tail()
                .chars()
                .rev()
                .take(1500)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            match ended {
                Ok(info) => format!(
                    "raw {args:?}: ended code={:?} signal={:?} stderr=...{tail}",
                    info.code, info.signal
                ),
                Err(_) => {
                    let _ = io.control.stop(Duration::from_secs(1)).await;
                    format!("raw {args:?}: still running after 4 s (stopped), stderr=...{tail}")
                }
            }
        }
    }
}

/// The harmless configuration of YukiOshi's own test, present or missing.
fn write_configs(home: &Path) {
    for (rel, text) in [
        (".claude/settings.json", "{}"),
        (".claude.json", "{}"),
        (".codex/config.toml", ""),
        (".gemini/settings.json", "{}"),
        (".config/opencode/opencode.json", "{}"),
    ] {
        let path = home.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
}

struct Agent {
    name: &'static str,
    program: &'static str,
    /// The arguments of the handshake-only start, as the backend starts the program.
    raw_args: &'static [&'static [&'static str]],
    /// Whether the agent cannot ask before it acts, so a session needs allow-everything.
    cannot_ask: bool,
    build: fn(Arc<dyn Spawner>, PathBuf, PathBuf) -> Arc<dyn Adapter>,
}

fn build_claude(spawner: Arc<dyn Spawner>, program: PathBuf, scratch: PathBuf) -> Arc<dyn Adapter> {
    Arc::new(ClaudeAdapter::new(spawner, program, scratch))
}

fn build_codex(spawner: Arc<dyn Spawner>, program: PathBuf, _scratch: PathBuf) -> Arc<dyn Adapter> {
    Arc::new(CodexAdapter::new(spawner, program))
}

fn build_agy(spawner: Arc<dyn Spawner>, program: PathBuf, _scratch: PathBuf) -> Arc<dyn Adapter> {
    Arc::new(AcpAdapter::new(Launch::antigravity(program, Vec::new()), spawner))
}

fn build_opencode(
    spawner: Arc<dyn Spawner>,
    program: PathBuf,
    _scratch: PathBuf,
) -> Arc<dyn Adapter> {
    Arc::new(AcpAdapter::new(Launch::opencode(program, Vec::new()), spawner))
}

const AGENTS: [Agent; 4] = [
    Agent {
        name: "claude",
        program: "claude",
        raw_args: &[&["--version"]],
        cannot_ask: false,
        build: build_claude,
    },
    Agent {
        name: "codex",
        program: "codex",
        raw_args: &[
            &["--version"],
            &["app-server", "--listen", "stdio://"],
            &["sandbox", "--", "/bin/true"],
        ],
        cannot_ask: false,
        build: build_codex,
    },
    Agent {
        name: "antigravity",
        program: "agy",
        raw_args: &[&["--version"], &["acp", "--sandbox"]],
        cannot_ask: true,
        build: build_agy,
    },
    Agent {
        name: "opencode",
        program: "opencode",
        raw_args: &[&["--version"], &["acp"]],
        cannot_ask: true,
        build: build_opencode,
    },
];

#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts the installed agent programs; run on purpose with --ignored"]
async fn installed_agents_start_inside_the_sandbox_for_a_handshake_only() {
    let mut report = Vec::new();
    for agent in AGENTS {
        let Some(program) = installed(agent.program) else {
            report.push(format!("{}: not installed", agent.name));
            continue;
        };
        for variant in ["missing-configs", "present-configs"] {
            // Not under /tmp: Codex refuses a home folder there, and a real home is never there.
            let base = PathBuf::from("/var/tmp/yukioshi-work/real-agents");
            fs::create_dir_all(&base).unwrap();
            let root = tempfile::tempdir_in(&base).unwrap();
            let home = root.path().join("home");
            let project = root.path().join("project");
            let (backend, jobs, state, scratch) = (
                root.path().join("backend"),
                root.path().join("jobs"),
                root.path().join("state"),
                root.path().join("scratch"),
            );
            for dir in [&home, &project, &backend, &jobs, &scratch] {
                fs::create_dir_all(dir).unwrap();
            }
            if variant == "present-configs" {
                write_configs(&home);
            }
            set_environment(&home);
            let before = listing(&home);
            let project_before = listing(&project);
            let sandbox =
                Sandbox::new(Setting::On, Layout { home: home.clone(), backend, job_tools: jobs });
            let supervisor = Supervisor::start(state, sandbox).expect("the supervisor starts");
            let spawner: Arc<dyn Spawner> = Arc::new(supervisor);
            let adapter = (agent.build)(spawner.clone(), program.clone(), scratch.clone());
            let mut lines = vec![format!("{} [{}]", agent.name, variant)];
            for args in agent.raw_args {
                lines.push(format!("  {}", raw(&spawner, &program, args, &project).await));
            }
            match tokio::time::timeout(LIMIT, adapter.probe()).await {
                Ok(Ok(info)) => lines.push(format!(
                    "  probe: version={:?} problem={:?}",
                    info.version, info.problem
                )),
                Ok(Err(error)) => lines.push(format!("  probe: refused: {error}")),
                Err(_) => lines.push("  probe: no answer within 30 s".into()),
            }
            for access in [Access::ReadOnly, Access::Project, Access::Full] {
                // An agent that cannot ask only opens with full access and allow-everything, or no
                // session opens at all, so the other levels would repeat one open.
                if agent.cannot_ask && access != Access::Full {
                    continue;
                }
                let rules = if agent.cannot_ask { allow_everything() } else { Vec::new() };
                let (access, network) = if agent.cannot_ask {
                    (Access::Full, yukioshi_agent_protocol::Network::Full)
                } else {
                    (access, yukioshi_agent_protocol::Network::Off)
                };
                let spec = SessionSpec {
                    isolation: Default::default(),
                    resume_as: Default::default(),
                    cwd: project.clone(),
                    model: None,
                    effort: None,
                    policy: Policy { access, network, rules },
                    output_schema: None,
                    resume: None,
                    instructions: None,
                    job_tools: None,
                };
                let (events, _rx) = mpsc::channel(64);
                match tokio::time::timeout(LIMIT, adapter.open(spec, events)).await {
                    Ok(Ok(session)) => {
                        lines.push(format!("  open {access:?}: starts"));
                        let _ = tokio::time::timeout(LIMIT, session.close(Duration::from_secs(2)))
                            .await;
                    }
                    Ok(Err(error)) => lines.push(format!("  open {access:?}: refused: {error}")),
                    Err(_) => lines.push(format!("  open {access:?}: no answer within 30 s")),
                }
            }
            let _ = tokio::time::timeout(Duration::from_secs(10), adapter.shutdown()).await;
            // The children end a moment after they are told to; their placeholders go with them.
            tokio::time::sleep(Duration::from_secs(2)).await;
            for file in listing(&home).difference(&before) {
                let path = home.join(file);
                if path.extension().is_some_and(|ext| ext == "log") {
                    let text = fs::read_to_string(&path).unwrap_or_default();
                    lines.push(format!("  log {file}: {}", text.replace('\n', " | ")));
                }
            }
            let added: Vec<String> = listing(&home).difference(&before).cloned().collect();
            let added_project: Vec<String> =
                listing(&project).difference(&project_before).cloned().collect();
            lines.push(format!("  new in home: {added:?}"));
            lines.push(format!("  new in project: {added_project:?}"));
            report.push(lines.join("\n"));
        }
    }
    eprintln!("REAL AGENTS REPORT\n{}", report.join("\n"));
}

/// A session that the user made outside the sandbox is listed by OpenCode inside it. Only the ACP
/// handshake and session/new are sent (no message), and `session list` only reads the database.
#[tokio::test]
#[ignore = "runs the installed OpenCode; run with --ignored"]
async fn opencode_sessions_made_outside_the_sandbox_are_listed_inside() {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    let Some(program) = installed("opencode") else {
        eprintln!("opencode is not installed: nothing to check");
        return;
    };
    let base = PathBuf::from("/var/tmp/yukioshi-work/real-agents");
    fs::create_dir_all(&base).unwrap();
    let root = tempfile::tempdir_in(&base).unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    for dir in [&home, &project] {
        fs::create_dir_all(dir).unwrap();
    }
    set_environment(&home);
    let layout = |name: &str| Layout {
        home: home.clone(),
        backend: root.path().join(format!("{name}-backend")),
        job_tools: root.path().join(format!("{name}-jobs")),
    };
    let outside: Arc<dyn Spawner> = Arc::new(
        Supervisor::start(
            root.path().join("state-outside"),
            Sandbox::new(Setting::Off, layout("outside")),
        )
        .expect("the supervisor starts"),
    );
    let inside: Arc<dyn Spawner> = Arc::new(
        Supervisor::start(
            root.path().join("state-inside"),
            Sandbox::new(Setting::On, layout("inside")),
        )
        .expect("the supervisor starts"),
    );
    let spec = |args: &[&str]| ProcessSpec {
        program: program.clone(),
        args: args.iter().map(|arg| arg.into()).collect(),
        cwd: project.clone(),
        env_set: Default::default(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };

    // Outside: make a session with session/new, then stop the server.
    let mut io = outside.spawn(spec(&["acp"])).await.expect("opencode acp starts outside");
    let request = |id: u32, method: &str, params: serde_json::Value| {
        format!(
            "{}\n",
            serde_json::json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
        )
    };
    io.stdin
        .write_all(
            request(
                1,
                "initialize",
                serde_json::json!({"protocolVersion": 1, "clientCapabilities": {}}),
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    io.stdin
        .write_all(
            request(2, "session/new", serde_json::json!({"cwd": project, "mcpServers": []}))
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut lines = BufReader::new(io.stdout).lines();
    let session = tokio::time::timeout(LIMIT, async {
        while let Some(line) = lines.next_line().await.unwrap() {
            let value: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
            if value["id"] == 2 {
                return value["result"]["sessionId"].as_str().map(str::to_string);
            }
        }
        None
    })
    .await
    .expect("session/new answers in time")
    .expect("session/new gives a session id");
    let _ = io.control.stop(Duration::from_secs(2)).await;

    // Inside: the sandboxed OpenCode lists the sessions of the project from the same data folder.
    let mut listed = inside
        .spawn(spec(&["--standalone", "session", "list"]))
        .await
        .expect("opencode starts inside");
    let mut output = String::new();
    tokio::time::timeout(LIMIT, listed.stdout.read_to_string(&mut output))
        .await
        .expect("session list ends in time")
        .unwrap();
    let _ = listed.control.wait().await;
    assert!(
        output.contains(&session),
        "the session {session} made outside is not listed inside:\n{output}"
    );
    eprintln!("opencode: session {session} made outside is listed inside the sandbox");
}
