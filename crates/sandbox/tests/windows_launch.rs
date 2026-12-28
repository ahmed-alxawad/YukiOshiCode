//! The Windows launcher: a program runs in its own AppContainer with only the folders of its plan.
//! Windows only, one short test per fact; each runs a few commands and takes a few seconds.
//! NOT YET RUN on a Windows computer: written in this round (tasks/windows-sandbox-design.md).
#![cfg(windows)]

use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus};

use yukioshi_agent_protocol::{Access, Network, ProcessSpec};
use yukioshi_agent_sandbox::{Agent, Jail, Layout, Sandbox, SandboxError, Setting, WindowsOptions};

const LAUNCHER: &str = env!("CARGO_BIN_EXE_yukioshi-sandbox-windows");

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    project: PathBuf,
    home: PathBuf,
    layout: Layout,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temporary folder");
    // Canonical paths have the `\\?\` prefix, which cmd.exe cannot use for redirection or as a
    // folder; the program gets the plain form that the user types.
    let canonical = dir.path().canonicalize().expect("canonical folder");
    let text = canonical.display().to_string();
    let root = PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
    let project = root.join("project");
    let home = root.join("home");
    std::fs::create_dir_all(&project).expect("project folder");
    std::fs::create_dir_all(home.join(".ssh")).expect("home folder");
    let layout =
        Layout { home: home.clone(), backend: root.join("backend"), job_tools: root.join("jobs") };
    Fixture { _dir: dir, root, project, home, layout }
}

fn sandbox(f: &Fixture) -> Sandbox {
    Sandbox::new(Setting::On, f.layout.clone())
        .with_windows(WindowsOptions { launcher: PathBuf::from(LAUNCHER) })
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

/// Runs one command line through cmd.exe inside the sandbox, the way the backend starts a job.
async fn run(f: &Fixture, network: Network, command: &str) -> ExitStatus {
    let spec = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec is set on Windows")),
        args: vec!["/C".into(), command.into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let wrapped =
        sandbox(f).wrap_for(spec, &jail(f, network)).await.expect("the sandbox starts the job");
    Command::new(&wrapped.spec.program)
        .args(&wrapped.spec.args)
        .envs(&wrapped.spec.env_set)
        .current_dir(&wrapped.spec.cwd)
        .status()
        .expect("the launcher runs")
}

#[tokio::test]
async fn the_program_runs_and_its_exit_code_comes_back() {
    let f = fixture();
    assert_eq!(run(&f, Network::Off, "exit 7").await.code(), Some(7));
}

#[tokio::test]
async fn the_project_can_be_written_and_the_rest_cannot() {
    let f = fixture();
    let inside = f.project.join("inside.txt");
    let outside = f.root.join("outside.txt");
    // Relative names: the job starts in the project folder. Quoted paths would reach cmd.exe with
    // the backslash escapes that Rust adds to arguments, and cmd.exe takes them as part of the name.
    let written = run(&f, Network::Off, "echo ok> inside.txt").await;
    assert!(written.success(), "the project must be writable: exit {:?}", written.code());
    assert!(inside.exists(), "the project must be writable");
    let refused = run(&f, Network::Off, "echo no> ..\\outside.txt").await;
    assert!(!refused.success(), "a folder outside the plan was written: exit {:?}", refused.code());
    assert!(!outside.exists(), "a folder outside the plan must not be written");
}

#[tokio::test]
async fn the_secrets_of_the_home_folder_cannot_be_read() {
    let f = fixture();
    std::fs::write(f.home.join(".ssh").join("id_test"), "SECRET").expect("secret file");
    let leak = f.project.join("leak.txt");
    let _ = run(
        &f,
        Network::Off,
        &format!(
            "type \"{}\" > \"{}\"",
            f.home.join(".ssh").join("id_test").display(),
            leak.display()
        ),
    )
    .await;
    let copied = std::fs::read_to_string(&leak).unwrap_or_default();
    assert!(!copied.contains("SECRET"), "the program read a secret");
}

#[tokio::test]
async fn a_protected_project_folder_stays_read_only() {
    let f = fixture();
    std::fs::create_dir(f.project.join(".claude")).expect("protected folder");
    let target = f.project.join(".claude").join("settings.json");
    let _ = run(&f, Network::Off, "echo x> .claude\\settings.json").await;
    assert!(!target.exists(), "a job created a file in a read-only project folder");
}

#[tokio::test]
async fn network_off_refuses_a_connection_to_the_local_port() {
    let f = fixture();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("local listener");
    let port = listener.local_addr().expect("address").port();
    let status =
        run(&f, Network::Off, &format!("curl.exe -s --max-time 5 http://127.0.0.1:{port}/ > nul"))
            .await;
    assert!(!status.success(), "a job with the network off reached a local port");
    drop(listener);
}

#[tokio::test]
async fn grants_are_taken_back_when_the_program_ends() {
    let f = fixture();
    let before = icacls(&f.project);
    assert!(run(&f, Network::Off, "exit 0").await.success());
    let after = icacls(&f.project);
    assert!(!after.contains("S-1-15-2"), "an AppContainer entry is left: {after}");
    assert_eq!(
        access_meaning(&f.project, &after),
        access_meaning(&f.project, &before),
        "the project's access list changed: before {before:?}, after {after:?}"
    );
}

#[tokio::test]
async fn a_plan_that_cannot_be_read_starts_nothing() {
    let f = fixture();
    let marker = f.root.join("started.txt");
    let status = Command::new(LAUNCHER)
        .args(["--plan", "{}", "--", "cmd.exe", "/C"])
        .arg(format!("echo x> \"{}\"", marker.display()))
        .status()
        .expect("the launcher runs");
    assert_eq!(status.code(), Some(125));
    assert!(!marker.exists(), "the program ran with a bad plan");
}

#[tokio::test]
async fn a_leftover_grant_record_is_taken_back_at_the_next_start() {
    let f = fixture();
    let state = f.layout.backend.join("windows-launch");
    std::fs::create_dir_all(&state).expect("state folder");
    let record = state.join("YukiOshi-leftover-test.grant");
    // The launcher id is one no process has, so the launcher is gone; the start time is then unused.
    std::fs::write(
        &record,
        format!("YukiOshi-leftover-test\n4294967295 0\n{}\n", f.project.display()),
    )
    .expect("record");
    assert!(run(&f, Network::Off, "exit 0").await.success());
    assert!(!record.exists(), "the record of an earlier launch was not taken back");
}

#[tokio::test]
async fn a_missing_launcher_refuses_every_job() {
    let f = fixture();
    let sandbox = Sandbox::new(Setting::On, f.layout.clone()).with_windows(WindowsOptions {
        launcher: f.root.join("missing").join("yukioshi-sandbox-windows.exe"),
    });
    assert!(!sandbox.enforces());
    let spec = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec")),
        args: vec!["/C".into(), "exit 0".into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let error = sandbox.wrap_for(spec, &jail(&f, Network::Off)).await.expect_err("refused");
    assert!(matches!(error, SandboxError::Unavailable { .. }), "{error:?}");
}

#[tokio::test]
async fn service_is_refused_before_anything_is_changed() {
    let f = fixture();
    let spec = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec")),
        args: vec!["/C".into(), "exit 0".into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let error = sandbox(&f)
        .wrap_for(spec, &jail(&f, Network::Service))
        .await
        .expect_err("service must be refused");
    let SandboxError::Unavailable { why, .. } = error else {
        panic!("expected Unavailable, got {error:?}");
    };
    assert!(why.contains("service"), "{why}");
    assert!(
        !f.layout.backend.join("windows-launch").exists(),
        "a folder was made for a refused job"
    );
}

/// What a folder's access list allows, as (account, rights) pairs. The inherited marker `(I)` tells
/// where an entry comes from, not what it allows, so it is left out.
fn access_meaning(folder: &Path, text: &str) -> BTreeSet<(String, Vec<String>)> {
    let prefix = folder.display().to_string();
    let mut meaning = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        let line = line.strip_prefix(prefix.as_str()).unwrap_or(line).trim();
        let Some(at) = line.find(":(") else { continue };
        let account = line[..at].trim().to_owned();
        let rights: Vec<String> = line[at + 1..]
            .split_inclusive(')')
            .map(str::trim)
            .filter(|right| !right.is_empty() && *right != "(I)")
            .map(str::to_owned)
            .collect();
        meaning.insert((account, rights));
    }
    meaning
}

fn icacls(folder: &Path) -> String {
    let output = Command::new("icacls").arg(folder).output().expect("icacls runs");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Answers nothing: the greeting, which the transport answers itself, is all the test needs.
struct Silent;

#[async_trait::async_trait]
impl yukioshi_agent_protocol::Handler for Silent {
    async fn call(
        &self,
        _peer: &yukioshi_agent_protocol::Peer,
        _method: &str,
        _params: serde_json::Value,
    ) -> Result<yukioshi_agent_protocol::Reply, yukioshi_agent_protocol::RpcError> {
        Ok(yukioshi_agent_protocol::Reply::Value(serde_json::Value::Null))
    }
}

/// A job's endpoint in the job tools folder, served as the engine serves it.
async fn job_endpoint(f: &Fixture, job: &str) -> (PathBuf, yukioshi_agent_transport::Server) {
    let folder = f.layout.job_tools.join(job);
    std::fs::create_dir_all(&folder).expect("job folder");
    let path = folder.join(format!("{job}-{}.sock", std::process::id()));
    let server = yukioshi_agent_transport::serve(
        yukioshi_agent_transport::Endpoint::Job(path.clone()),
        std::sync::Arc::new(Silent),
    )
    .await
    .expect("the job's pipe is served");
    (path, server)
}

/// Not a check: the program `greets` runs inside a job. It says hello over the named pipe that
/// the environment names, and prints a line that the caller looks for. Without the environment
/// it does nothing, so the normal test run is unchanged.
#[test]
fn pipe_probe() {
    let Some(name) = std::env::var_os("YUKIOSHI_PIPE_PROBE") else { return };
    let code = say_hello(&name.to_string_lossy());
    println!("pipe-probe: code {code}");
    std::process::exit(code);
}

/// 0 when an answer came, 3 when none came, 4 when the pipe cannot be opened.
fn say_hello(name: &str) -> i32 {
    use std::io::BufRead;
    use std::io::BufReader;
    use std::io::Write;
    let Ok(pipe) =
        std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\{name}"))
    else {
        return 4;
    };
    let Ok(copy) = pipe.try_clone() else { return 4 };
    let mut writer = pipe;
    let hello = r#"{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol_version":1}}"#;
    if writeln!(writer, "{hello}").is_err() {
        return 3;
    }
    let mut answer = String::new();
    match BufReader::new(copy).read_line(&mut answer) {
        Ok(read) if read > 0 => 0,
        _ => 3,
    }
}

/// Says hello over the pipe of `target` from inside the job of `own`. Tells whether an answer came, and
/// what the job printed and how it ended, for the assertion message. The probe is a copy of this test
/// program, in the project folder, so that the job can run it without PowerShell.
async fn greets(f: &Fixture, own: &Path, target: &Path) -> (bool, String) {
    let name = target.file_name().and_then(|name| name.to_str()).expect("a pipe name");
    let probe = f.project.join("pipe-probe.exe");
    std::fs::copy(std::env::current_exe().expect("the test program"), &probe).expect("probe copy");
    let spec = ProcessSpec {
        program: probe,
        // --nocapture: the test harness would otherwise capture the probe's line, which is never printed.
        args: vec![
            "--exact".into(),
            "pipe_probe".into(),
            "--test-threads=1".into(),
            "--nocapture".into(),
        ],
        cwd: f.project.clone(),
        env_set: BTreeMap::from([("YUKIOSHI_PIPE_PROBE".to_owned(), name.to_owned())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let jail = Jail { endpoint: Some(own.to_owned()), ..jail(f, Network::Off) };
    let wrapped = sandbox(f).wrap_for(spec, &jail).await.expect("the sandbox starts the job");
    // The server must keep running while the job talks to it.
    let output = tokio::process::Command::new(&wrapped.spec.program)
        .args(&wrapped.spec.args)
        .envs(&wrapped.spec.env_set)
        .current_dir(&wrapped.spec.cwd)
        .output()
        .await
        .expect("the launcher runs");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let log = format!(
        "exit {:?}; stdout: {}; stderr: {}",
        output.status.code(),
        stdout.trim(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    // The probe's own line shows that it ran with the environment; an exit code alone would not.
    let answered = output.status.code() == Some(0) && stdout.contains("pipe-probe: code 0");
    (answered, log)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_reaches_its_own_pipe_and_another_container_does_not() {
    let f = fixture();
    let (first, first_server) = job_endpoint(&f, "job-a").await;
    let (second, second_server) = job_endpoint(&f, "job-b").await;
    let (reached, log) = greets(&f, &first, &first).await;
    assert!(reached, "the job does not reach its own pipe: {log}");
    let (reached_other, log) = greets(&f, &second, &first).await;
    assert!(!reached_other, "another job's container reached the pipe: {log}");
    first_server.stop().await.expect("server stops");
    second_server.stop().await.expect("server stops");
}

/// Makes `.claude` and `.git\hooks` inside the project, each with a file, as a repository and an agent
/// settings folder have them. Returns the two folders.
fn protected_folders(f: &Fixture) -> (PathBuf, PathBuf) {
    let claude = f.project.join(".claude");
    let hooks = f.project.join(".git").join("hooks");
    std::fs::create_dir_all(&claude).expect("protected folder");
    std::fs::create_dir_all(&hooks).expect("hooks folder");
    std::fs::write(claude.join("settings.json"), "{}").expect("settings file");
    std::fs::write(hooks.join("pre-commit"), "old").expect("hook file");
    (claude, hooks)
}

/// Starts a job without waiting for it, for the tests that run two at once.
async fn start(f: &Fixture, command: &str) -> std::process::Child {
    let spec = ProcessSpec {
        program: PathBuf::from(std::env::var_os("ComSpec").expect("ComSpec is set on Windows")),
        args: vec!["/C".into(), command.into()],
        cwd: f.project.clone(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let wrapped = sandbox(f)
        .wrap_for(spec, &jail(f, Network::Off))
        .await
        .expect("the sandbox starts the job");
    Command::new(&wrapped.spec.program)
        .args(&wrapped.spec.args)
        .envs(&wrapped.spec.env_set)
        .current_dir(&wrapped.spec.cwd)
        .spawn()
        .expect("the launcher starts")
}

#[tokio::test]
async fn a_protected_folder_cannot_be_written_deleted_or_renamed() {
    let f = fixture();
    let (claude, hooks) = protected_folders(&f);
    let refused = [
        "echo x> .claude\\new.txt",
        "echo x>> .claude\\settings.json",
        "del /q .claude\\settings.json",
        "rmdir .claude",
        "move .claude .claude2",
        "echo x> .git\\hooks\\pre-commit",
        "del /q .git\\hooks\\pre-commit",
        "move .git\\hooks .git\\hooks2",
        "move .git .git2",
    ];
    for command in refused {
        assert!(!run(&f, Network::Off, command).await.success(), "the job ran `{command}`");
    }
    assert!(claude.join("settings.json").exists(), "settings.json was removed or renamed");
    assert!(hooks.join("pre-commit").exists(), "the hook was removed or renamed");
    assert!(!claude.join("new.txt").exists(), "a file was created in .claude");
    assert_eq!(std::fs::read_to_string(hooks.join("pre-commit")).expect("hook"), "old");
}

#[tokio::test]
async fn a_hidden_folder_inside_the_project_is_unreadable() {
    let mut f = fixture();
    // A folder of YukiOshi's own lies inside the project, so it is hidden inside a writable folder. (The
    // home folder cannot be used here: a project that holds the home folder is refused by design.)
    f.layout.job_tools = f.project.join("jobs");
    let secret = f.layout.job_tools.join("secret");
    std::fs::create_dir_all(&secret).expect("hidden folder");
    std::fs::write(secret.join("id_test"), "SECRET").expect("secret file");
    let before = icacls(&secret);
    let leak = f.project.join("leak.txt");
    let _ = run(
        &f,
        Network::Off,
        &format!("type \"{}\" > \"{}\"", secret.join("id_test").display(), leak.display()),
    )
    .await;
    let copied = std::fs::read_to_string(&leak).unwrap_or_default();
    assert!(!copied.contains("SECRET"), "the program read a hidden folder inside the project");
    assert_eq!(access_meaning(&secret, &icacls(&secret)), access_meaning(&secret, &before));
}

#[tokio::test]
async fn the_access_lists_are_equal_after_a_job_with_protected_folders() {
    let f = fixture();
    let (claude, hooks) = protected_folders(&f);
    let folders = [
        f.project.clone(),
        claude.clone(),
        hooks.parent().expect("git").to_path_buf(),
        hooks.clone(),
    ];
    let before: Vec<String> = folders.iter().map(|folder| icacls(folder)).collect();
    assert!(run(&f, Network::Off, "exit 0").await.success());
    for (index, folder) in folders.iter().enumerate() {
        let after = icacls(folder);
        assert!(
            !after.contains("S-1-15-2"),
            "an AppContainer entry is left on {}: {after}",
            folder.display()
        );
        assert_eq!(
            access_meaning(folder, &after),
            access_meaning(folder, &before[index]),
            "the access list of {} changed",
            folder.display()
        );
    }
    assert!(icacls(&claude).contains("(I)"), "inheritance is not on again for .claude");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_jobs_at_once_on_one_project_keep_the_protected_folders_protected() {
    let f = fixture();
    let (claude, _hooks) = protected_folders(&f);
    let before = icacls(&claude);
    let mut first = start(&f, "ping -n 3 127.0.0.1 > nul & echo x> .claude\\first.txt").await;
    let mut second = start(&f, "ping -n 3 127.0.0.1 > nul & echo x> .claude\\second.txt").await;
    let first = first.wait().expect("first job ends");
    let second = second.wait().expect("second job ends");
    assert!(!first.success() && !second.success(), "a job wrote into .claude");
    assert!(!claude.join("first.txt").exists() && !claude.join("second.txt").exists());
    assert_eq!(access_meaning(&claude, &icacls(&claude)), access_meaning(&claude, &before));
    assert!(
        !icacls(&f.project).contains("S-1-15-2"),
        "an AppContainer entry is left on the project"
    );
}

/// The access list of a path as its SDDL text: every entry in order, with its flags and the list's
/// own marks. Two equal texts are the same list, byte for byte.
fn sddl(f: &Fixture, path: &Path) -> String {
    let saved = f.root.join("acl.txt");
    let status =
        Command::new("icacls").arg(path).arg("/save").arg(&saved).status().expect("icacls runs");
    assert!(status.success(), "icacls cannot save the list of {}", path.display());
    let bytes = std::fs::read(&saved).expect("the saved list");
    let wide: Vec<u16> =
        bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair)).collect();
    String::from_utf16_lossy(&wide)
}

#[tokio::test]
async fn grant_then_restore_twice_leaves_the_lists_byte_for_byte_the_same() {
    let f = fixture();
    let (claude, hooks) = protected_folders(&f);
    let git = hooks.parent().expect("git").to_path_buf();
    // The runner's temp folder gives new folders their entries without the "inherited" mark, and Windows
    // adds it at the first change of any kind. So the lists start in the form Windows writes itself.
    let reset = Command::new("icacls").arg(&f.project).args(["/reset", "/T", "/Q"]).status();
    assert!(reset.expect("icacls runs").success());
    let folders = [f.project.clone(), claude, git, hooks];
    let before: Vec<String> = folders.iter().map(|folder| sddl(&f, folder)).collect();
    for job in 1..=2 {
        assert!(run(&f, Network::Off, "exit 0").await.success());
        for (folder, expected) in folders.iter().zip(&before) {
            assert_eq!(&sddl(&f, folder), expected, "{} after job {job}", folder.display());
        }
    }
}

#[tokio::test]
async fn a_grant_record_cut_in_half_is_set_aside_and_jobs_go_on() {
    let f = fixture();
    let state = f.layout.backend.join("windows-launch");
    std::fs::create_dir_all(&state).expect("state folder");
    let record = state.join("YukiOshi-cut-test.grant");
    std::fs::write(&record, "YukiOshi-cut-test\n42").expect("record");
    assert!(run(&f, Network::Off, "exit 0").await.success(), "a damaged record stopped the job");
    assert!(!record.exists());
    assert!(state.join("YukiOshi-cut-test.grant.bad").exists(), "the record was not kept");
}
