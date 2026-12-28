//! The finished program, over its socket. It runs with an empty home and a PATH without agents, so
//! that no real agent of the user is ever found or started.
#![cfg(unix)]

use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    process::Command,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use backend::{Backend, Client, NO_SANDBOX, PATIENCE, PROGRAM};

/// The data folder of a test, one level down in its own temporary folder. The backend's job tools
/// folder is beside its data folder, so a data folder at the top of the temporary folder would share
/// that folder with every other test running at once (in `/tmp`), and the backends would race for it.
struct Data {
    _root: tempfile::TempDir,
    path: std::path::PathBuf,
}

impl Data {
    fn new() -> Data {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("data");
        std::fs::create_dir(&path).unwrap();
        Data { _root: root, path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[allow(dead_code)]
#[path = "support/backend.rs"]
mod backend;

#[test]
fn the_version_is_all_it_prints() {
    let output = Command::new(PROGRAM).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), env!("CARGO_PKG_VERSION"));
}

#[test]
fn it_answers_refuses_a_second_copy_and_ends_when_asked_to_finish() {
    let data = Data::new();
    let mut backend = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    assert_eq!(client.call("job.list", json!({}))["result"], json!([]));

    let mut second = Backend::start_with(data.path(), NO_SANDBOX);
    assert!(!second.ended(), "a second backend must not run beside the first");

    client.call("server.finish", json!({}));
    assert!(backend.ended());
}

#[test]
fn a_signal_ends_it_cleanly() {
    let data = Data::new();
    let mut backend = Backend::start_with(data.path(), NO_SANDBOX);
    Client::connect(data.path());
    let id = backend.0.id().to_string();
    assert!(Command::new("kill").args(["-TERM", &id]).status().unwrap().success());
    assert!(backend.ended());
    assert!(!data.path().join("agents/agentd.sock").exists());
}

#[test]
fn a_terminal_is_held_by_the_program_itself_and_outlives_it() {
    use std::os::unix::fs::PermissionsExt;

    let data = Data::new();
    // Stands in for the agent's own interface. Only shell builtins: the PATH has nothing else.
    let fake = data.path().join("claude");
    let script = "#!/bin/sh\necho key=${ANTHROPIC_API_KEY-none} mark=${YUKIOSHI_AGENT_CHILD:+set}\n\
                  while read line; do echo got $line; done\n";
    let script = script.replace("YUKIOSHI_AGENT_CHILD", yukioshi_agent_protocol::AGENT_MARK_ENV);
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backend = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    let open = json!({"agent": "claude", "cwd": data.path(), "cols": 80, "rows": 24});
    let opened = client.call("terminal.open", open);
    let id = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
    let attach = json!({"terminal": id, "cols": 80, "rows": 24});
    client.call("terminal.attach", attach.clone());
    client.output_until(&mut String::new(), "key=none mark=set");

    client.call("server.finish", json!({}));
    drop(client);
    assert!(backend.ended());

    let _next = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    client.call("terminal.attach", attach);
    let typed = STANDARD.encode("hi\n");
    client.call("terminal.input", json!({"terminal": id, "data": typed}));
    client.output_until(&mut String::new(), "got hi");
    assert!(client.call("terminal.close", json!({"terminal": id}))["error"].is_null());
}

/// A terminal's program is in the sandbox: it reads its project, and it cannot read a secret of the
/// home folder or write outside its project. The backend runs with the sandbox on (its default).
#[test]
fn a_terminal_program_runs_in_the_sandbox_and_reaches_only_its_project() {
    use std::os::unix::fs::PermissionsExt;

    let data = Data::new();
    // The home folder of the test is the data folder; the project is inside it.
    let project = data.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::create_dir_all(data.path().join(".ssh")).unwrap();
    std::fs::write(data.path().join(".ssh/id_ed25519"), "FAKE-SSH-KEY").unwrap();
    let fake = data.path().join("claude");
    let script = "#!/bin/sh\n\
        cat \"$HOME/.ssh/id_ed25519\" 2>/dev/null && echo SECRET-READ\n\
        echo x > \"$HOME/escaped\" 2>/dev/null && echo WROTE-HOME\n\
        echo x > inside.txt && echo PROJECT-OK\n\
        echo done\n";
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backend = Backend::start(data.path());
    let mut client = Client::connect(data.path());
    let open = json!({"agent": "claude", "cwd": project, "cols": 80, "rows": 24});
    let opened = client.call("terminal.open", open);
    let id = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
    client.call("terminal.attach", json!({"terminal": id, "cols": 80, "rows": 24}));
    let mut seen = String::new();
    client.output_until(&mut seen, "done");
    assert!(seen.contains("PROJECT-OK"), "the project is not writable: {seen}");
    assert!(!seen.contains("FAKE-SSH-KEY") && !seen.contains("SECRET-READ"), "{seen}");
    assert!(!seen.contains("WROTE-HOME"), "{seen}");
    assert!(!data.path().join("escaped").exists());
    assert!(project.join("inside.txt").exists());

    assert!(client.call("terminal.close", json!({"terminal": id}))["error"].is_null());
    client.call("server.finish", json!({}));
    drop(client);
    assert!(backend.ended());
}

/// A terminal's program has no network unless its terminal is given one: without it, the program
/// cannot reach a server on this computer; with it, it can. The same as a job's network setting.
#[test]
fn a_terminal_program_reaches_a_server_only_when_its_terminal_has_the_network() {
    use std::os::unix::fs::PermissionsExt;

    let data = Data::new();
    let project = data.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fake = data.path().join("claude");
    let script = format!(
        "#!/bin/bash\nif exec 3<>/dev/tcp/127.0.0.1/{port}; then echo REACHED; else echo BLOCKED; fi\n\
         echo done-$1\n"
    );
    std::fs::write(&fake, script).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backend = Backend::start(data.path());
    let mut client = Client::connect(data.path());
    let open = |client: &mut Client, extra: Value| {
        let mut params = json!({"agent": "claude", "cwd": project, "cols": 80, "rows": 24});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let opened = client.call("terminal.open", params);
        let id = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
        client.call("terminal.attach", json!({"terminal": id, "cols": 80, "rows": 24}));
        id
    };
    open(&mut client, json!({}));
    let mut seen = String::new();
    client.output_until(&mut seen, "done-");
    assert!(seen.contains("BLOCKED") && !seen.contains("REACHED"), "no network by default: {seen}");

    let networked = open(&mut client, json!({"network": true}));
    let mut seen = String::new();
    client.output_until(&mut seen, "done-");
    assert!(seen.contains("REACHED"), "a terminal with the network cannot reach a server: {seen}");
    assert!(client.call("terminal.close", json!({"terminal": networked}))["error"].is_null());
    client.call("server.finish", json!({}));
    drop(client);
    assert!(backend.ended());
    drop(listener);
}

/// A `claude` that speaks just enough of its protocol, in shell builtins only.
const FAKE_CLAUDE: &str = r##"#!/bin/sh
echo "$*" >> "$HOME/started"
# Opened in a terminal for a session: the interface, not the protocol.
case "$1" in --resume) case "$2" in s-1) echo resumed $2; read -r x ;; *) exit 3 ;; esac ;; esac
say() { echo "$1"; }
init() { say '{"type":"system","subtype":"init","session_id":"s-1","model":"fake"}'; }
finish() {
  say '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"all done"}]}}'
  say '{"type":"result","subtype":"success","is_error":false,"result":"all done","session_id":"s-1"}'
}
while read -r line; do
  case "$line" in
    *'"subtype":"initialize"'*)
      id=${line#*'"request_id":"'}; id=${id%%'"'*}
      say '{"type":"control_response","response":{"subtype":"success","request_id":"'"$id"'","response":{}}}' ;;
    *'"behavior":"allow"'*) finish ;;
    *'spawn a stray'*)
      init
      # Cut loose from this process and without the mark: only the process group tells.
      ( /usr/bin/env -i STRAY_SOCKET="$HOME/agents/agentd.sock" STRAY_REPLY="$HOME/reply" \
          "@HELPER@" stray_client --exact --ignored --nocapture >/dev/null 2>&1 & ) ;;
    *'ask me'*)
      init
      say '{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"make"},"tool_use_id":"t-1"}}' ;;
    *'"content":"hang"'*) init ;;
    *'"type":"user"'*) init; finish ;;
  esac
done
"##;

#[test]
fn a_job_runs_over_the_socket_and_is_resumed_after_the_backend_is_killed() {
    use std::os::unix::fs::PermissionsExt;

    let data = Data::new();
    let fake = data.path().join("claude");
    std::fs::write(&fake, FAKE_CLAUDE).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut backend = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    // No network: the default level needs the sandbox, which these tests do not run.
    let spec = |prompt: &str| json!({"agent": "claude", "prompt": prompt, "cwd": data.path(), "policy": {"network": "off"}});

    let job = client.call("job.start", spec("ask me"));
    let job = job["result"]["id"].as_str().unwrap_or_else(|| panic!("{job}")).to_owned();
    let waited = client.call("job.wait", json!({"jobs": [job], "seconds": 8}));
    assert_eq!(waited["result"][0]["state"], "waiting", "{waited}");
    let request = waited["result"][0]["requests"][0]["id"].clone();
    let answer = json!({"job": job, "request": request, "answer": {"decision": "allow"}});
    client.call("job.answer", answer);
    let waited = client.call("job.wait", json!({"jobs": [job], "seconds": 8}));
    assert_eq!(waited["result"][0]["state"], "idle", "{waited}");
    let result = client.call("job.result", json!({"job": job}));
    assert_eq!(result["result"]["text"], "all done", "{result}");

    let open = json!({"job": job, "cols": 80, "rows": 24});
    let opened = client.call("terminal.open", open);
    let id = opened["result"]["id"].as_str().unwrap_or_else(|| panic!("{opened}")).to_owned();
    assert_eq!(client.call("job.get", json!({"job": job}))["result"]["state"], "done");
    client.call("terminal.close", json!({"terminal": id}));

    let job = client.call("job.start", spec("hang"));
    let job = job["result"]["id"].as_str().unwrap().to_owned();
    let deadline = Instant::now() + PATIENCE;
    loop {
        let info = client.call("job.get", json!({"job": job}))["result"].clone();
        if info["state"] == "working" && info["native_session_id"] == "s-1" {
            break;
        }
        assert!(Instant::now() < deadline, "{info}");
        std::thread::sleep(Duration::from_millis(10));
    }
    backend.0.kill().unwrap();
    backend.0.wait().unwrap();
    let before = std::fs::read_to_string(data.path().join("started")).unwrap().lines().count();

    let _next = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    let waited = client.call("job.wait", json!({"jobs": [job], "seconds": 8}));
    assert_eq!(waited["result"][0]["state"], "idle", "{waited}");
    let started = std::fs::read_to_string(data.path().join("started")).unwrap();
    // A background quota check may also start `claude` after the restart.
    assert!(started.lines().skip(before).any(|line| line.contains("--resume=s-1")), "{started}");
}

/// Run by the fake agent as a process of its own; does nothing in a normal test run.
#[test]
#[ignore = "a helper of another test"]
fn stray_client() {
    let (Ok(socket), Ok(reply)) = (std::env::var("STRAY_SOCKET"), std::env::var("STRAY_REPLY"))
    else {
        return;
    };
    let mut stream = BufReader::new(UnixStream::connect(socket).unwrap());
    let hello = json!({"protocol_version": 1});
    let start = json!({"agent": "claude", "prompt": "more of me", "cwd": "/"});
    let mut answer = String::new();
    for (id, method, params) in [(1, "hello", hello), (2, "job.start", start)] {
        let call = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        writeln!(stream.get_mut(), "{call}").unwrap();
        answer.clear();
        stream.read_line(&mut answer).unwrap();
    }
    // Renamed into place, so that the other test never reads half of it.
    std::fs::write(format!("{reply}.part"), &answer).unwrap();
    std::fs::rename(format!("{reply}.part"), reply).unwrap();
}

#[test]
fn a_stray_process_of_an_agent_may_not_start_jobs() {
    use std::os::unix::fs::PermissionsExt;

    let data = Data::new();
    let fake = data.path().join("claude");
    let helper = std::env::current_exe().unwrap();
    std::fs::write(&fake, FAKE_CLAUDE.replace("@HELPER@", helper.to_str().unwrap())).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

    let _backend = Backend::start_with(data.path(), NO_SANDBOX);
    let mut client = Client::connect(data.path());
    let spec = json!({
        "agent": "claude",
        "prompt": "spawn a stray",
        "cwd": data.path(),
        "policy": {"network": "off"}
    });
    client.call("job.start", spec);
    let reply = data.path().join("reply");
    let deadline = Instant::now() + PATIENCE;
    while !reply.exists() {
        assert!(Instant::now() < deadline, "the stray process did not call");
        std::thread::sleep(Duration::from_millis(10));
    }
    let reply: Value = serde_json::from_str(&std::fs::read_to_string(reply).unwrap()).unwrap();
    assert_eq!(reply["error"]["code"], -32002, "{reply}");
}

/// A fake agent program that records every start in a file, and ends at once.
fn counting_agent(folder: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let marker = folder.join("started.txt");
    let program = folder.join("fake-agy");
    let script = format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", marker.display());
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    (program, marker)
}

#[test]
fn a_backend_that_uses_only_claude_starts_no_other_agent_program() {
    let data = Data::new();
    let root = data.path.parent().unwrap().to_path_buf();
    let (program, marker) = counting_agent(&root);
    let arg = format!("antigravity={}", program.display());
    let mut backend =
        Backend::start_with(&data.path, &[NO_SANDBOX[0], NO_SANDBOX[1], "--program", &arg]);
    // Long enough for any start-up work to show; the backend has no job and no request.
    std::thread::sleep(Duration::from_secs(3));
    assert!(backend.0.try_wait().unwrap().is_none(), "the backend is still running");
    assert!(
        !marker.exists(),
        "the agent program was started: {:?}",
        std::fs::read_to_string(&marker)
    );
}
