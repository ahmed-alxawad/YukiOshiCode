//! Real tools inside the full Linux job profile, seccomp filter included, started the way a job is:
//! plain, with its own terminal (job helper), and with its own terminal behind the service relay.
//! The helper and the forwarder are the backend's own binary. A tool that is not installed is skipped
//! and named. Only `--version` and tiny local programs run: no sign-in, no message, no outside request.
//! `--nocapture` shows what ran and what was skipped.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use yukioshi_agent_protocol::{Access, Network, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Jail, Layout, RelayOptions, Sandbox, Setting};

const BACKEND: &str = env!("CARGO_BIN_EXE_yukioshi-agentd");

#[derive(Clone, Copy, Debug)]
enum Start {
    Plain,
    OwnTerminal,
    OwnTerminalRelay,
}

struct Fixture {
    _dir: tempfile::TempDir,
    backend: PathBuf,
    jobs: PathBuf,
    project: PathBuf,
}

/// Folders outside /tmp: the job has a /tmp of its own.
fn fixture() -> Fixture {
    let dir = tempfile::tempdir_in("/var/tmp").unwrap();
    let [backend, jobs, project] = ["backend", "jobs", "project"].map(|name| dir.path().join(name));
    for folder in [&backend, &jobs, &project] {
        std::fs::create_dir_all(folder).unwrap();
    }
    Fixture { _dir: dir, backend, jobs, project }
}

fn program(tool: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|dir| dir.join(tool)).find(|file| file.is_file())
}

fn user_home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME is set"))
}

/// Runs a shell script as a job of an agent with no folders of its own, so no sign-in is in the job.
/// The home folder is the user's, so the tools are where a real job finds them.
fn run(f: &Fixture, start: Start, script: &str) -> Output {
    // A private home: the user's HOME is never read by a test that is not ignored.
    let home = f._dir.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    run_as(f, start, Agent::Other, home, script)
}

fn run_as(f: &Fixture, start: Start, agent: Agent, home: PathBuf, script: &str) -> Output {
    let layout =
        Layout { home: home.clone(), backend: f.backend.clone(), job_tools: f.jobs.clone() };
    let sandbox = Sandbox::new(Setting::On, layout).with_relay_options(RelayOptions {
        forwarder: Some(PathBuf::from(BACKEND)),
        hosts: vec!["example.invalid".to_owned()],
        log: None,
        names: Default::default(),
    });
    let jail = Jail {
        agent,
        project: f.project.clone(),
        access: Access::Project,
        network: match start {
            Start::OwnTerminalRelay => Network::Service,
            Start::Plain | Start::OwnTerminal => Network::Full,
        },
        endpoint: None,
        relay: None,
    };
    let env = [("HOME", home.into_os_string()), ("PATH", std::env::var_os("PATH").unwrap())];
    let spec = ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: f.project.clone(),
        env_set: env
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned()))
            .collect::<BTreeMap<_, _>>(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    let wrapped = runtime
        .block_on(async {
            match start {
                Start::Plain => sandbox.wrap_for(spec, &jail).await,
                _ => sandbox.wrap_for_own_terminal(spec, &jail).await,
            }
        })
        .expect("the sandbox starts");
    Command::new(&wrapped.spec.program)
        .args(&wrapped.spec.args)
        .current_dir(&wrapped.spec.cwd)
        .env_clear()
        .envs(&wrapped.spec.env_set)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the sandbox runs")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Name, programs it needs, and the script. A step passes when its script exits with 0.
const TOOLS: &[(&str, &[&str], &str)] = &[
    ("filter-active", &["python3"], "python3 -I filter.py"),
    (
        "git",
        &["git"],
        "rm -rf repo && git init -q repo && git -C repo -c user.name=t -c user.email=t@t commit -q --allow-empty -m x",
    ),
    ("node", &["node"], "UV_USE_IO_URING=1 timeout 30 node io.js 2>err && test ! -s err"),
    ("bun", &["bun"], "timeout 30 bun io.js 2>err && test ! -s err"),
    (
        "python",
        &["python3"],
        "python3 -I -c 'import subprocess; subprocess.run([\"true\"], check=True)'",
    ),
    ("gcc", &["gcc"], "gcc a.c -o a.out && ./a.out"),
    (
        "gdb",
        &["gdb", "gcc"],
        "gcc a.c -o d.out && timeout 60 gdb --batch -nx -ex run ./d.out | grep -q 'exited normally'",
    ),
    ("cargo", &["cargo"], "cargo build -q --offline -j1 --target-dir built && ./built/debug/tiny"),
    (
        "nested-bwrap",
        &["bwrap"],
        "bwrap --ro-bind / / --dev /dev --proc /proc --unshare-user --unshare-pid -- true",
    ),
];

/// keyctl must fail with EPERM, which shows that the job runs under the filter.
const FILTER_CHECK: &str = r#"
import ctypes, errno, platform, sys
libc = ctypes.CDLL(None, use_errno=True)
nr = 219 if platform.machine() in ("aarch64", "arm64") else 250
r = libc.syscall(ctypes.c_long(nr), *[ctypes.c_long(a) for a in (1, 0, 0, 0, 0)])
sys.exit(0 if r < 0 and ctypes.get_errno() == errno.EPERM else 1)
"#;

/// File and network work that may use io_uring; it must succeed without writing an error.
const IO_PROGRAM: &str = r#"
const fs = require("fs"), http = require("http");
(async () => {
  for (let i = 0; i < 20; i++) await fs.promises.writeFile("io" + i, "x");
  await fs.promises.readFile("io0");
  const server = http.createServer((q, r) => r.end("ok")).listen(0, "127.0.0.1", () =>
    http.get({ host: "127.0.0.1", port: server.address().port, agent: false }, (r) =>
      r.on("data", () => {}).on("end", () => server.close())));
})();
"#;

fn tools_work(start: Start) {
    let f = fixture();
    write(&f.project.join("filter.py"), FILTER_CHECK);
    write(&f.project.join("io.js"), IO_PROGRAM);
    write(&f.project.join("a.c"), "int main(void) { return 0; }\n");
    write(
        &f.project.join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n",
    );
    write(&f.project.join("src/main.rs"), "fn main() {}\n");
    let mut script = String::new();
    let mut expected = Vec::new();
    for (name, needs, command) in TOOLS {
        if let Some(missing) = needs.iter().find(|tool| program(tool).is_none()) {
            println!("SKIP {name} ({start:?}): {missing} is not installed");
            continue;
        }
        expected.push(*name);
        // The proxy variables of the relay are dropped for the local HTTP requests.
        script.push_str(&format!(
            "if (unset HTTP_PROXY HTTPS_PROXY ALL_PROXY http_proxy https_proxy all_proxy; {command}) >log 2>&1; \
             then echo 'PASS {name}'; else echo \"FAIL {name}: $(cat err log 2>/dev/null | tail -n 5)\"; fi; rm -f err\n"
        ));
    }
    let out = run(&f, start, &script);
    let text = String::from_utf8_lossy(&out.stdout);
    println!("{start:?}:\n{text}");
    for name in expected {
        assert!(
            text.lines().any(|line| line == format!("PASS {name}")),
            "{start:?}: {name} failed\n{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
#[ignore = "uses the installed toolchains of the user's HOME; run on purpose with --ignored"]
fn real_tools_work_in_a_plain_job() {
    tools_work(Start::Plain);
}

#[test]
#[ignore = "uses the installed toolchains of the user's HOME; run on purpose with --ignored"]
fn real_tools_work_in_a_job_with_its_own_terminal() {
    tools_work(Start::OwnTerminal);
}

#[test]
#[ignore = "uses the installed toolchains of the user's HOME; run on purpose with --ignored"]
fn real_tools_work_in_a_job_behind_the_service_relay() {
    tools_work(Start::OwnTerminalRelay);
}

/// Each agent's program in that agent's own job profile. The home folder is a new empty one with a
/// copy of the program at the same place as in the user's, so no sign-in of the user is in the job.
fn agents_start(start: Start) {
    for (tool, agent) in [
        ("claude", Agent::Claude),
        ("codex", Agent::Codex),
        ("agy", Agent::Antigravity),
        ("opencode", Agent::OpenCode),
    ] {
        let Some(found) = program(tool) else {
            println!("SKIP {tool} ({start:?}): not installed");
            continue;
        };
        let f = fixture();
        let home = f._dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let real = std::fs::canonicalize(found).unwrap();
        let inside = match real.strip_prefix(user_home()) {
            Ok(relative) => {
                let copy = home.join(relative);
                std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
                let copied =
                    Command::new("cp").arg("--reflink=auto").arg(&real).arg(&copy).status();
                assert!(copied.unwrap().success());
                copy
            }
            Err(_) => real,
        };
        let script = format!("timeout 60 '{}' --version", inside.display());
        let out = run_as(&f, start, agent, home, &script);
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{start:?}: {tool}: {}\n{errors}", out.status);
        println!("PASS {tool} ({start:?}): {}", String::from_utf8_lossy(&out.stdout).trim());
    }
}

#[test]
#[ignore = "starts the installed agent programs; run on purpose with --ignored"]
fn every_agent_program_starts_in_a_plain_job() {
    agents_start(Start::Plain);
}

#[test]
#[ignore = "starts the installed agent programs; run on purpose with --ignored"]
fn every_agent_program_starts_in_a_job_with_its_own_terminal() {
    agents_start(Start::OwnTerminal);
}

#[test]
#[ignore = "starts the installed agent programs; run on purpose with --ignored"]
fn every_agent_program_starts_in_a_job_behind_the_service_relay() {
    agents_start(Start::OwnTerminalRelay);
}

/// The headless shell of a Playwright install, the newest one.
fn headless_shell() -> Option<PathBuf> {
    let cache = PathBuf::from(std::env::var_os("HOME")?).join(".cache/ms-playwright");
    std::fs::read_dir(cache)
        .ok()?
        .flatten()
        .map(|entry| entry.path().join("chrome-headless-shell-linux64"))
        .filter(|folder| folder.join("chrome-headless-shell").is_file())
        .max()
}

#[test]
#[ignore = "reads the Playwright browser of the user's HOME; run on purpose with --ignored"]
fn a_fake_agent_starts_a_headless_browser_in_its_job() {
    let Some(browser) = headless_shell() else {
        println!("SKIP browser: no Playwright headless shell is installed");
        return;
    };
    let f = fixture();
    write(
        &f.project.join("fake-agent.sh"),
        "#!/bin/sh\ntimeout 60 \"$1\" --headless --disable-gpu \
         --dump-dom 'data:text/html,<p>browser-ok</p>'\n",
    );
    // Started where Playwright installed it: the job sees that folder, read-only.
    let program = browser.join("chrome-headless-shell");
    let out = run(&f, Start::Plain, &format!("sh fake-agent.sh '{}'", program.display()));
    assert!(
        out.status.success() && String::from_utf8_lossy(&out.stdout).contains("browser-ok"),
        "{}\n{}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
}
