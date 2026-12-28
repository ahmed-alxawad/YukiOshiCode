//! Real bubblewrap runs with harmless programs of our own: a shell script that writes, reads and
//! connects. Secrets are fake and live in a temporary home folder.
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;
use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;
use yukioshi_agent_protocol::Network;
use yukioshi_agent_protocol::{Access, AgentKind, AgentSandbox, ProcessSpec, SandboxPlan};
use yukioshi_agent_sandbox::{Agent, Homes, Jail, Layout, Sandbox, SandboxError, Setting};

struct Fixture {
    _dir: TempDir,
    home: PathBuf,
    backend: PathBuf,
    jobs: PathBuf,
    project: PathBuf,
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let home = root.join("home");
    write(&home.join(".ssh/id_ed25519"), "FAKE-SSH-KEY");
    write(&home.join(".aws/credentials"), "FAKE-AWS-KEY");
    write(&home.join(".codex/auth.json"), "FAKE-CODEX-LOGIN");
    write(&home.join(".claude/settings.json"), "{}");
    write(&home.join(".claude/.credentials.json"), "FAKE-CLAUDE-LOGIN");
    write(&home.join(".codex/config.toml"), "model = \"fake\"");
    write(&home.join(".config/opencode/opencode.json"), "{}");
    write(&home.join(".local/share/opencode/opencode.db"), "FAKE-DB");
    write(&home.join(".claude.json"), "{\"fake\":true}");
    write(&home.join("ordinary.txt"), "visible");
    let backend = root.join("backend");
    write(&backend.join("data.db"), "FAKE-BACKEND-DATA");
    let jobs = root.join("jobs");
    write(&jobs.join("job-1/.keep"), "");
    write(&jobs.join("job-2/.keep"), "SIBLING");
    write(&jobs.join("job-1/job-1.sock"), "OWN-SOCKET");
    write(&jobs.join("job-1/claude-mcp.json"), "OWN-SECRET-FILE");
    write(&jobs.join("job-2/job-2.sock"), "SIBLING-SOCKET");
    let project = root.join("project");
    write(&project.join("main.txt"), "project");
    Fixture { _dir: dir, home, backend, jobs, project }
}

fn sandbox(f: &Fixture) -> Sandbox {
    let layout =
        Layout { home: f.home.clone(), backend: f.backend.clone(), job_tools: f.jobs.clone() };
    Sandbox::new(Setting::On, layout).with_homes(Homes::default())
}

fn jail(f: &Fixture, agent: Agent) -> Jail {
    Jail {
        agent,
        project: f.project.clone(),
        access: Access::Project,
        network: Network::Full,
        endpoint: None,
        relay: None,
    }
}

/// Runs a shell script under the sandbox for a jail, with the fake home as HOME.
fn run(f: &Fixture, sandbox: &Sandbox, jail: &Jail, script: &str) -> Output {
    let spec = ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: jail.project.clone(),
        env_set: BTreeMap::from([("HOME".to_owned(), f.home.display().to_string())]),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    };
    let wrapped = pollster(sandbox.wrap_for(spec, jail)).expect("the sandbox starts");
    Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .envs(&wrapped.env_set)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("the sandbox runs")
}

fn pollster<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const NESTED_BWRAP: &str = "bwrap --ro-bind / / --dev /dev --proc /proc --unshare-user --unshare-pid -- /bin/sh -c 'echo nested-ok'";

/// The two settings that decide whether an unprivileged user namespace may be made, as the host has them.
fn namespace_settings() -> String {
    let read = |path: &str| {
        std::fs::read_to_string(path).map_or_else(|_| "missing".to_owned(), |v| v.trim().to_owned())
    };
    format!(
        "user.max_user_namespaces={}, kernel.apparmor_restrict_unprivileged_userns={}",
        read("/proc/sys/user/max_user_namespaces"),
        read("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
    )
}

/// Whether the host itself, outside any sandbox, can make the user namespace a nested bubblewrap
/// needs. Only when the host cannot is the nested test not run, and then it says so loudly. A
/// host that can make one must run the test, so a nested sandbox that breaks is a failure.
fn nested_namespace_possible() -> bool {
    let host = Command::new("bwrap")
        .args(["--ro-bind", "/", "/", "--unshare-user", "--", "/bin/true"])
        .output();
    match host {
        Ok(out) if out.status.success() => true,
        Ok(out)
            if String::from_utf8_lossy(&out.stderr)
                .contains("No permissions to create a new namespace") =>
        {
            eprintln!(
                "WARNING: NESTED BUBBLEWRAP TEST NOT RUN: the host cannot create a user namespace ({}): {}",
                namespace_settings(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            false
        }
        _ => true,
    }
}

/// Why a nested bubblewrap failed: the host's settings and versions, and the same checks run inside
/// the sandbox (the errno of a plain user namespace, the seccomp mode, the nested bwrap's own message),
/// so the log shows whether the sandbox or the runner is the cause.
fn nested_bwrap_failure(f: &Fixture, jail: &Jail, out: &Output) -> String {
    let host = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_else(|error| format!("{program} cannot be run: {error}"))
    };
    let inside = run(
        f,
        &sandbox(f),
        jail,
        "bwrap --version; uname -r; unshare -U true; echo \"unshare exit=$?\"; \
         grep -E '^(Seccomp|NoNewPrivs):' /proc/self/status; \
         echo \"label: $(cat /proc/self/attr/current 2>&1)\"; \
         unshare -Urm true; echo \"user+mount exit=$?\"; \
         unshare -Urpf true; echo \"user+pid exit=$?\"; \
         bwrap --ro-bind / / --unshare-user -- /bin/true; echo \"plain bwrap exit=$?\"",
    );
    format!(
        "nested bubblewrap failed inside the sandbox (host: {}; host bwrap: {}; host kernel: {}): {}\n\
         inside the sandbox, stdout: {}\ninside the sandbox, stderr: {}",
        namespace_settings(),
        host("bwrap", &["--version"]),
        host("uname", &["-r"]),
        String::from_utf8_lossy(&out.stderr).trim(),
        stdout(&inside).trim(),
        String::from_utf8_lossy(&inside.stderr).trim()
    )
}

#[test]
fn write_outside_the_project_is_refused() {
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "echo x > \"$HOME/outside.txt\"");
    assert!(!out.status.success(), "a write to the read-only home must fail");
    assert!(!f.home.join("outside.txt").exists(), "nothing may appear on the host");
}

#[test]
fn project_writes_reach_the_host_and_later_files_too() {
    let f = fixture();
    let jail = jail(&f, Agent::Claude);
    let out = run(&f, &sandbox(&f), &jail, "echo new > new.txt && cat main.txt");
    assert!(out.status.success());
    assert_eq!(stdout(&out), "project");
    assert_eq!(fs::read_to_string(f.project.join("new.txt")).unwrap(), "new\n");
    // A file made on the host after the start is seen by the next start.
    write(&f.project.join("later.txt"), "after");
    assert_eq!(stdout(&run(&f, &sandbox(&f), &jail, "cat later.txt")), "after");
}

#[test]
fn a_read_only_job_cannot_write_its_project() {
    let f = fixture();
    let jail = Jail { access: Access::ReadOnly, ..jail(&f, Agent::Claude) };
    let out = run(&f, &sandbox(&f), &jail, "echo x > blocked.txt");
    assert!(!out.status.success());
    assert!(!f.project.join("blocked.txt").exists());
}

#[test]
fn secrets_in_the_home_folder_cannot_be_read() {
    let f = fixture();
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "cat \"$HOME/.ssh/id_ed25519\"; cat \"$HOME/.aws/credentials\"",
    );
    assert!(!out.status.success());
    assert!(!stdout(&out).contains("FAKE"), "the secret must not reach stdout");
    assert!(f.home.join(".ssh/id_ed25519").exists(), "hiding must not delete the host file");
}

#[test]
fn the_own_agent_folders_are_writable_and_the_other_agents_hidden() {
    let f = fixture();
    let claude = jail(&f, Agent::Claude);
    let out = run(
        &f,
        &sandbox(&f),
        &claude,
        "mkdir -p \"$HOME/.claude/projects/p\" && echo s > \"$HOME/.claude/projects/p/s.jsonl\" && cat \"$HOME/.claude/.credentials.json\" >/dev/null && echo refreshed > \"$HOME/.claude/.credentials.json\"",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(fs::read_to_string(f.home.join(".claude/projects/p/s.jsonl")).unwrap(), "s\n");
    assert_eq!(
        fs::read_to_string(f.home.join(".claude/.credentials.json")).unwrap(),
        "refreshed\n"
    );
    let other = run(&f, &sandbox(&f), &claude, "cat \"$HOME/.codex/config.toml\"");
    assert!(!other.status.success());
    assert!(!stdout(&other).contains("fake"));
}

#[test]
fn configuration_of_an_agent_folder_is_read_only() {
    let f = fixture();
    let claude = jail(&f, Agent::Claude);
    let changed = run(&f, &sandbox(&f), &claude, "echo x > \"$HOME/.claude/settings.json\"");
    assert!(!changed.status.success());
    assert_eq!(fs::read_to_string(f.home.join(".claude/settings.json")).unwrap(), "{}");
    let hooks = run(&f, &sandbox(&f), &claude, "mkdir \"$HOME/.claude/hooks\"");
    assert!(!hooks.status.success());
    let plugin = run(&f, &sandbox(&f), &claude, "echo x > \"$HOME/.claude/plugins.json\"");
    assert!(!plugin.status.success(), "a file that does not exist yet cannot be created");
    assert!(!f.home.join(".claude/hooks").exists());
    assert!(!f.home.join(".claude/plugins.json").exists());
}

#[test]
fn the_claude_state_file_is_read_only_so_the_user_file_is_never_changed() {
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "echo x > \"$HOME/.claude.json\"");
    assert!(!out.status.success());
    assert_eq!(fs::read_to_string(f.home.join(".claude.json")).unwrap(), "{\"fake\":true}");
}

#[test]
fn codex_sessions_and_sign_in_are_writable_and_its_config_is_not() {
    let f = fixture();
    let codex = jail(&f, Agent::Codex);
    let ok = run(
        &f,
        &sandbox(&f),
        &codex,
        "mkdir -p \"$HOME/.codex/sessions\" && echo s > \"$HOME/.codex/sessions/1.jsonl\" && echo t > \"$HOME/.codex/auth.json\"",
    );
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    let config = run(&f, &sandbox(&f), &codex, "echo x > \"$HOME/.codex/config.toml\"");
    assert!(!config.status.success());
    let hooks = run(&f, &sandbox(&f), &codex, "echo x > \"$HOME/.codex/hooks.json\"");
    assert!(!hooks.status.success());
    assert!(!f.home.join(".codex/hooks.json").exists());
}

#[test]
fn opencode_data_is_writable_except_programs_and_its_config_is_read_only() {
    let f = fixture();
    let opencode = jail(&f, Agent::OpenCode);
    // The database, with its journal beside it, is in the data folder and may change.
    let ok = run(
        &f,
        &sandbox(&f),
        &opencode,
        "echo more >> \"$HOME/.local/share/opencode/opencode.db\" && echo j > \"$HOME/.local/share/opencode/opencode.db-journal\"",
    );
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    assert_eq!(
        fs::read_to_string(f.home.join(".local/share/opencode/opencode.db")).unwrap(),
        "FAKE-DBmore\n"
    );
    // Installed programs and plugins stay read-only, also when the folder does not exist yet.
    let program = run(
        &f,
        &sandbox(&f),
        &opencode,
        "mkdir -p \"$HOME/.local/share/opencode/bin\" && echo x > \"$HOME/.local/share/opencode/bin/tool\"",
    );
    assert!(!program.status.success());
    assert!(!f.home.join(".local/share/opencode/bin/tool").exists());
    let config =
        run(&f, &sandbox(&f), &opencode, "echo x > \"$HOME/.config/opencode/opencode.json\"");
    assert!(!config.status.success());
    assert_eq!(fs::read_to_string(f.home.join(".config/opencode/opencode.json")).unwrap(), "{}");
}

#[test]
fn project_configuration_and_git_hooks_are_read_only_inside_a_writable_project() {
    let f = fixture();
    write(&f.project.join(".claude/settings.json"), "{}");
    write(&f.project.join("sub/.codex/config.toml"), "x");
    write(&f.project.join(".git/config"), "[core]");
    fs::create_dir_all(f.project.join(".git/hooks")).unwrap();
    let jail = jail(&f, Agent::Claude);
    let out = run(
        &f,
        &sandbox(&f),
        &jail,
        "echo x > .claude/settings.json; echo x > sub/.codex/config.toml; echo x > .git/config; echo x > .git/hooks/pre-commit; mkdir .vscode; echo x > .envrc; echo ok > src.txt",
    );
    assert!(
        out.status.success(),
        "the ordinary file must be written: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(fs::read_to_string(f.project.join(".claude/settings.json")).unwrap(), "{}");
    assert_eq!(fs::read_to_string(f.project.join("sub/.codex/config.toml")).unwrap(), "x");
    assert_eq!(fs::read_to_string(f.project.join(".git/config")).unwrap(), "[core]");
    assert!(!f.project.join(".git/hooks/pre-commit").exists());
    assert!(!f.project.join(".envrc").exists(), "the placeholder of .envrc goes after the job");
    assert!(!f.project.join(".vscode/x").exists());
    assert_eq!(fs::read_to_string(f.project.join("src.txt")).unwrap(), "ok\n");
}

#[test]
fn a_missing_git_hooks_folder_is_created_read_only() {
    let f = fixture();
    fs::create_dir_all(f.project.join(".git")).unwrap();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "echo x > .git/hooks/post-commit");
    assert!(!out.status.success());
    assert!(!f.project.join(".git/hooks/post-commit").exists());
}

#[test]
fn an_agent_without_its_folders_sees_no_agent_folder() {
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Other), "cat \"$HOME/.codex/auth.json\"");
    assert!(!out.status.success());
    assert_eq!(stdout(&out), "");
}

#[test]
fn only_the_jobs_own_endpoint_is_visible() {
    let f = fixture();
    let socket = f.jobs.join("job-1/job-1.sock");
    let jail = Jail { endpoint: Some(socket.clone()), ..jail(&f, Agent::Other) };
    let sibling = f.jobs.join("job-2/job-2.sock");
    let backend = f.backend.join("data.db");
    let own = run(
        &f,
        &sandbox(&f),
        &jail,
        &format!(
            "cat {0} && echo ok && echo x > {1}/s",
            socket.display(),
            socket.parent().unwrap().display()
        ),
    );
    assert!(stdout(&own).contains("OWN-SOCKET"), "{}", String::from_utf8_lossy(&own.stderr));
    assert!(!socket.parent().unwrap().join("s").exists(), "the job cannot add files to its folder");
    let other = run(&f, &sandbox(&f), &jail, &format!("cat {}", sibling.display()));
    assert!(!other.status.success());
    assert!(!stdout(&other).contains("SIBLING-SOCKET"));

    let data = run(&f, &sandbox(&f), &jail, &format!("cat {}", backend.display()));
    assert!(!data.status.success());
    assert!(!stdout(&data).contains("FAKE-BACKEND-DATA"));
}

#[test]
fn an_endpoint_outside_the_job_tools_folder_is_refused() {
    let f = fixture();
    let jail = Jail { endpoint: Some(f.project.clone()), ..jail(&f, Agent::Other) };
    let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

#[test]
fn the_network_stays_on_by_default() {
    let f = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected");
    let out = run_with(&f, &jail(&f, Agent::Claude), &script, "/bin/bash");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "connected\n");
}

#[test]
fn a_job_without_network_cannot_connect() {
    let f = fixture();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let script = format!("exec 3<>/dev/tcp/127.0.0.1/{port} && echo connected");
    let jail = Jail { network: Network::Off, ..jail(&f, Agent::Claude) };
    let out = run_with(&f, &jail, &script, "/bin/bash");
    assert!(!out.status.success());
}

fn run_with(f: &Fixture, jail: &Jail, script: &str, shell: &str) -> Output {
    let mut spec = spec_sh(script, &f.project);
    spec.program = PathBuf::from(shell);
    let wrapped = pollster(sandbox(f).wrap_for(spec, jail)).expect("the sandbox starts");
    Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("the sandbox runs")
}

fn spec_sh(script: &str, cwd: &Path) -> ProcessSpec {
    ProcessSpec {
        program: PathBuf::from("/bin/sh"),
        args: vec!["-c".into(), script.into()],
        cwd: cwd.to_path_buf(),
        env_set: BTreeMap::new(),
        env_remove: Vec::new(),
        env_keep: Vec::new(),
    }
}

#[test]
fn a_temporary_folder_is_the_jobs_own() {
    let f = fixture();
    let marker = format!("yukioshi-sandbox-{}", std::process::id());
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        &format!("echo t > /tmp/{marker} && cat /tmp/{marker}"),
    );
    assert!(out.status.success());
    assert!(!Path::new("/tmp").join(&marker).exists(), "the host /tmp must not get the file");
}

#[test]
fn the_exit_code_and_the_output_pass_through() {
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "echo out; echo err >&2; exit 7");
    assert_eq!(out.status.code(), Some(7));
    assert_eq!(stdout(&out), "out\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err\n");
}

#[test]
fn a_symlink_to_a_secret_folder_cannot_be_read() {
    let f = fixture();
    std::os::unix::fs::symlink(f.home.join(".ssh"), f.project.join("link")).unwrap();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "cat link/id_ed25519");
    assert!(!out.status.success());
    assert!(!stdout(&out).contains("FAKE"));
}

#[test]
fn a_secret_folder_is_not_created_on_the_host() {
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "mkdir \"$HOME/.gnupg\"");
    assert!(!out.status.success(), "the home folder is read-only inside");
    assert!(!f.home.join(".gnupg").exists());
    assert!(f.home.join(".aws").is_dir());
}

/// The backend's own folders, including the record of the accepted git folders, are not writable by a
/// job, even when the backend sits inside the project, which the job may write to.
#[test]
fn the_backend_folder_inside_a_writable_project_cannot_be_written_by_a_job() {
    let f = fixture();
    let backend = f.project.join(".yukioshi");
    write(&backend.join("data.db"), "FAKE-BACKEND-DATA");
    write(&backend.join("git-links/accepted"), "accepted\n");
    let layout =
        Layout { home: f.home.clone(), backend: backend.clone(), job_tools: f.jobs.clone() };
    let sandbox = Sandbox::new(Setting::On, layout).with_homes(Homes::default());
    let out = run(
        &f,
        &sandbox,
        &jail(&f, Agent::Claude),
        "echo changed > .yukioshi/git-links/accepted 2>/dev/null && echo WROTE-RECORD; \
         echo new > .yukioshi/git-links/other 2>/dev/null && echo WROTE-NEW; \
         cat .yukioshi/data.db 2>/dev/null && echo READ-DATA; \
         echo wrote > main.txt && echo PROJECT-OK",
    );
    let text = stdout(&out);
    assert!(text.contains("PROJECT-OK"), "the project is not writable: {text:?}");
    assert!(!text.contains("WROTE-RECORD") && !text.contains("WROTE-NEW"), "{text:?}");
    assert!(!text.contains("READ-DATA") && !text.contains("FAKE-BACKEND-DATA"), "{text:?}");
    assert_eq!(fs::read_to_string(backend.join("git-links/accepted")).unwrap(), "accepted\n");
    assert!(!backend.join("git-links/other").exists());
}

#[test]
fn a_worktree_inside_the_backend_folder_works_and_the_rest_of_it_stays_hidden() {
    let f = fixture();
    let worktree = f.backend.join("agent-worktrees/job-1");
    write(&worktree.join("file.txt"), "worktree");
    let jail = Jail { project: worktree.clone(), ..jail(&f, Agent::Claude) };
    let out = run(
        &f,
        &sandbox(&f),
        &jail,
        "cat file.txt && echo change > change.txt && cat ../../data.db",
    );
    assert!(!out.status.success(), "the backend's own data must stay hidden");
    assert!(!stdout(&out).contains("FAKE-BACKEND-DATA"));
    assert_eq!(fs::read_to_string(worktree.join("change.txt")).unwrap(), "change\n");
}

#[test]
fn a_project_inside_a_secret_folder_is_refused() {
    let f = fixture();
    let jail = Jail { project: f.home.join(".ssh"), ..jail(&f, Agent::Claude) };
    let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

#[test]
fn a_worktree_git_file_gets_its_git_folders_and_nothing_else() {
    let f = fixture();
    let repo = f.project.parent().unwrap().join("repo");
    let gitdir = repo.join(".git/worktrees/project");
    fs::create_dir_all(&gitdir).unwrap();
    fs::write(gitdir.join("commondir"), "../..\n").unwrap();
    // Git's back link: the worktree's gitdir file names the project's .git file.
    fs::write(gitdir.join("gitdir"), format!("{}\n", f.project.join(".git").display())).unwrap();
    fs::create_dir_all(repo.join(".git/objects")).unwrap();
    fs::write(f.project.join(".git"), format!("gitdir: {}\n", gitdir.display())).unwrap();
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        &format!(
            "echo ref > {0}/HEAD2 && echo obj > {1}/objects/x && echo ok",
            gitdir.display(),
            repo.join(".git").display()
        ),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(gitdir.join("HEAD2").exists());
    assert!(repo.join(".git/objects/x").exists());
}

/// Checks a nested bubblewrap of an agent jail. Where the process inside our sandbox carries Ubuntu's
/// AppArmor label for bubblewrap (which forbids namespaces in children), the job starts with our
/// sandbox alone, after the proof, or is refused when the user demands both; elsewhere it must run.
fn check_nested_bubblewrap(f: &Fixture, agent: Agent) {
    if !nested_namespace_possible() {
        return;
    }
    let label = stdout(&run(f, &sandbox(f), &jail(f, Agent::Other), "cat /proc/self/attr/current"));
    let plan = SandboxPlan {
        outer_required: false,
        agent: if agent == Agent::Claude { AgentKind::Claude } else { AgentKind::Codex },
        access: Access::Project,
        network: Network::Off,
        isolation: Default::default(),
        endpoint: None,
        notes: None,
    };
    let both = sandbox(f);
    both.set_require_agent_sandbox(true);
    let decided = pollster(sandbox(f).agent_sandbox(&f.project, &plan));
    if label.contains("unpriv_bwrap") && label.contains("(enforce)") {
        assert_eq!(decided.expect("the proof holds"), AgentSandbox::OnlyOuter);
        let refused = pollster(both.wrap_plan(spec_sh("true", &f.project), &plan));
        let Err(SandboxError::Unavailable { why, fix }) = refused else {
            panic!("with both demanded the job must be refused under the label {label:?}");
        };
        assert!(why.contains("AppArmor"), "{why}");
        assert!(fix.contains("no sandbox is switched off"), "{fix}");
        return;
    }
    assert_eq!(decided.expect("nesting works here"), AgentSandbox::Keep);
    assert!(pollster(both.wrap_plan(spec_sh("true", &f.project), &plan)).is_ok());
    let jail = jail(f, agent);
    let out = run(f, &sandbox(f), &jail, NESTED_BWRAP);
    assert!(out.status.success(), "{}", nested_bwrap_failure(f, &jail, &out));
    assert_eq!(stdout(&out), "nested-ok\n");
}

#[test]
fn bubblewrap_runs_inside_the_sandbox_for_a_nested_agent_sandbox() {
    check_nested_bubblewrap(&fixture(), Agent::Codex);
}

#[test]
fn a_program_kept_in_the_backend_folder_still_runs() {
    let f = fixture();
    let program = f.backend.join("bin/agent.sh");
    write(&program, "#!/bin/sh\necho ran\n");
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let jail = jail(&f, Agent::Other);
    let spec = ProcessSpec { program: program.clone(), ..spec_sh("", &f.project) };
    let wrapped = pollster(sandbox(&f).wrap_for(spec, &jail)).expect("the sandbox starts");
    let out = Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out), "ran\n");
}

#[test]
fn a_plan_with_read_only_access_keeps_the_project_read_only() {
    let f = fixture();
    let plan = SandboxPlan {
        outer_required: false,
        notes: None,
        agent: AgentKind::Claude,
        access: Access::ReadOnly,
        network: Network::Full,
        isolation: Default::default(),
        endpoint: None,
    };
    let spec = spec_sh("echo x > blocked.txt", &f.project);
    let wrapped = pollster(sandbox(&f).wrap_plan(spec, &plan)).expect("the sandbox starts");
    let out = Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(!f.project.join("blocked.txt").exists());
}

#[test]
fn a_plan_with_an_endpoint_shows_only_its_own_socket_and_a_read_only_folder() {
    let f = fixture();
    let plan = SandboxPlan {
        outer_required: false,
        notes: None,
        agent: AgentKind::Claude,
        access: Access::Project,
        network: Network::Full,
        isolation: Default::default(),
        endpoint: Some(f.jobs.join("job-1/job-1.sock")),
    };
    let script = format!(
        "cat {own} && echo >> {own} && echo changed > {cfg}; cat {sibling}; ls {sibling_dir}",
        own = f.jobs.join("job-1/job-1.sock").display(),
        cfg = f.jobs.join("job-1/claude-mcp.json").display(),
        sibling = f.jobs.join("job-2/job-2.sock").display(),
        sibling_dir = f.jobs.join("job-2").display(),
    );
    let spec = spec_sh(&script, &f.project);
    let wrapped = pollster(sandbox(&f).wrap_plan(spec, &plan)).expect("the sandbox starts");
    let out = Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .output()
        .unwrap();
    let text = stdout(&out);
    assert!(text.contains("OWN-SOCKET"), "its own socket is visible: {text}");
    assert!(!text.contains("SIBLING"), "a sibling's socket and folder stay hidden: {text}");
    assert_eq!(
        fs::read_to_string(f.jobs.join("job-1/claude-mcp.json")).unwrap(),
        "OWN-SECRET-FILE",
        "the job's own tool configuration cannot be changed by the job"
    );
    assert!(!f.jobs.join("job-1/new.txt").exists());
}

#[test]
fn a_job_does_not_start_without_bubblewrap_and_says_how_to_fix_it() {
    let f = fixture();
    let empty = sandbox(&f).with_tool_dirs(Vec::new());
    let result = pollster(empty.wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    let Err(SandboxError::Unavailable { why, fix }) = result else { panic!("must be refused") };
    assert!(why.contains("bubblewrap"));
    assert!(fix.contains("dnf install bubblewrap"));
}

#[test]
fn a_broken_bubblewrap_stops_the_job_with_its_reason() {
    let f = fixture();
    let tools = f._dir.path().join("tools");
    fs::create_dir_all(&tools).unwrap();
    let fake = tools.join("bwrap");
    fs::write(&fake, "#!/bin/sh\necho 'no user namespaces here' >&2\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let broken = sandbox(&f).with_tool_dirs(vec![tools]);
    let result = pollster(broken.wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    let Err(SandboxError::Unavailable { why, .. }) = result else { panic!("must be refused") };
    assert!(why.contains("no user namespaces here"), "{why}");
}

#[test]
fn the_user_can_switch_the_sandbox_off_and_nothing_else_does() {
    let f = fixture();
    let layout =
        Layout { home: f.home.clone(), backend: f.backend.clone(), job_tools: f.jobs.clone() };
    let off = Sandbox::new(Setting::Off, layout).with_homes(Homes::default());
    let spec = spec_sh("true", &f.project);
    let wrapped = pollster(off.wrap_for(spec.clone(), &jail(&f, Agent::Claude))).unwrap();
    assert_eq!(wrapped.program, spec.program);
    assert_eq!(wrapped.args, spec.args);
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Runs the wrapped program, with the wrapped job held by the caller.
fn run_held(wrapped: &yukioshi_agent_sandbox::Wrapped, _unused: &str) -> Output {
    Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .envs(&wrapped.env_set)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("the sandbox runs")
}

#[test]
fn placeholders_are_there_during_a_job_and_gone_after_it_in_a_plain_folder() {
    let f = fixture();
    let before = names(&f.project);
    let sb = sandbox(&f);
    let spec = spec_sh(
        "test -d .claude && test -d .vscode && test -d .envrc && test ! -e .git && echo held",
        &f.project,
    );
    let wrapped =
        pollster(sb.wrap_for(spec, &jail(&f, Agent::Claude))).expect("the sandbox starts");
    assert!(f.project.join(".claude").is_dir(), "the placeholder is there during the job");
    let out = run_held(&wrapped, "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout(&out).contains("held"));
    drop(wrapped);
    assert_eq!(names(&f.project), before, "nothing of the job stays in the project");
    assert!(!f.project.join(".git").exists(), "no git folder is made in a plain folder");
}

#[test]
fn two_jobs_in_one_project_share_placeholders_and_the_last_one_out_removes_them() {
    let f = fixture();
    let before = names(&f.project);
    let sb = sandbox(&f);
    let jail = jail(&f, Agent::Claude);
    let first = pollster(sb.wrap_for(spec_sh("true", &f.project), &jail)).unwrap();
    let second = pollster(sb.wrap_for(spec_sh("true", &f.project), &jail)).unwrap();
    assert!(!first.lease.paths().is_empty());
    assert_eq!(first.lease.paths(), second.lease.paths());
    drop(first);
    assert!(f.project.join(".claude").is_dir(), "the second job still holds it");
    let out = run_held(&second, "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    drop(second);
    assert_eq!(names(&f.project), before, "the last job out removes them all");
}

#[test]
fn a_placeholder_with_content_or_a_file_name_that_is_real_stays() {
    let f = fixture();
    let sb = sandbox(&f);
    let wrapped = pollster(
        sb.wrap_for(spec_sh("echo x > .claude/kept.txt", &f.project), &jail(&f, Agent::Claude)),
    )
    .unwrap();
    let out = run_held(&wrapped, "");
    assert!(!out.status.success(), "the placeholder is read-only: {}", stdout(&out));
    drop(wrapped);
    assert!(!f.project.join(".claude/kept.txt").exists());
    assert!(!f.project.join(".claude").exists(), "an empty placeholder goes after the job");
}

#[test]
fn a_git_project_is_clean_during_and_after_a_job() {
    let f = fixture();
    let git = |args: &[&str]| {
        let status = Command::new("git")
            .args(["-c", "user.name=test", "-c", "user.email=test@test"])
            .args(args)
            .current_dir(&f.project)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "start"]);
    let git_status = |dir: &Path| {
        Command::new("git")
            .args(["status", "--porcelain"])
            .current_dir(dir)
            .output()
            .unwrap()
            .stdout
    };
    assert!(git_status(&f.project).is_empty());
    let before = names(&f.project);
    let sb = sandbox(&f);
    let spec = spec_sh("git status --porcelain && test -d .claude && test -d .envrc", &f.project);
    let wrapped =
        pollster(sb.wrap_for(spec, &jail(&f, Agent::Claude))).expect("the sandbox starts");
    let out = run_held(&wrapped, "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(stdout(&out).trim().is_empty(), "clean during the job: {}", stdout(&out));
    assert!(git_status(&f.project).is_empty(), "clean during the job, from outside too");
    drop(wrapped);
    assert!(git_status(&f.project).is_empty(), "clean after the job");
    assert_eq!(names(&f.project), before);
}

#[test]
fn agent_folders_that_a_job_creates_in_the_home_folder_are_removed_after_it() {
    let f = fixture();
    let home_before = names(&f.home.join(".claude"));
    let sb = sandbox(&f);
    let mut spec = spec_sh(
        "test -d \"$HOME/.claude/projects\" && test -f \"$HOME/.claude/history.jsonl\" && echo here",
        &f.project,
    );
    spec.env_set = BTreeMap::from([("HOME".to_owned(), f.home.display().to_string())]);
    let wrapped =
        pollster(sb.wrap_for(spec, &jail(&f, Agent::Claude))).expect("the sandbox starts");
    let out = run_held(&wrapped, "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    drop(wrapped);
    assert_eq!(
        names(&f.home.join(".claude")),
        home_before,
        "nothing new stays in the agent's folder"
    );
    assert!(!f.home.join(".claude/projects").exists());
    assert!(!f.home.join(".claude/history.jsonl").exists());
}

#[test]
fn an_agent_folder_that_the_job_filled_stays_because_it_is_not_empty() {
    let f = fixture();
    let sb = sandbox(&f);
    let mut spec = spec_sh(
        "mkdir -p \"$HOME/.claude/projects/p\" && echo s > \"$HOME/.claude/projects/p/s.jsonl\"",
        &f.project,
    );
    spec.env_set = BTreeMap::from([("HOME".to_owned(), f.home.display().to_string())]);
    let wrapped =
        pollster(sb.wrap_for(spec, &jail(&f, Agent::Claude))).expect("the sandbox starts");
    let out = run_held(&wrapped, "");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    drop(wrapped);
    assert!(f.home.join(".claude/projects/p/s.jsonl").is_file(), "the agent's own session stays");
}

/// The host's per-user run folder (the session bus and systemd user manager sockets live there)
/// is not visible to a job: the job has its own empty /run.
#[test]
fn the_host_run_folder_is_not_visible_inside_a_job() {
    let Some(host) = fs::read_dir("/run/user").ok().and_then(|mut dirs| dirs.next()) else {
        eprintln!("no /run/user entry on this machine: nothing to check");
        return;
    };
    let host = host.unwrap().path();
    let f = fixture();
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        &format!("test -e {} && echo VISIBLE || echo hidden", host.display()),
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "hidden", "{} is visible inside the job", host.display());
}

/// A project that holds the home folder, or is the root, would give the job the home folder whatever
/// the home rules say, so the job is refused.
#[test]
fn a_project_that_holds_the_home_folder_or_is_the_root_is_refused() {
    let f = fixture();
    for project in [f.home.parent().unwrap().to_path_buf(), PathBuf::from("/")] {
        let jail = Jail { project, ..jail(&f, Agent::Claude) };
        let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail));
        assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
    }
}

/// The sandbox reports that it enforces only when bubblewrap is there and the setting is on.
#[test]
fn enforces_is_true_only_with_the_setting_on_and_bubblewrap_present() {
    let f = fixture();
    let bwrap_here = ["/usr/bin", "/usr/sbin", "/bin", "/usr/local/bin"]
        .iter()
        .any(|dir| Path::new(dir).join("bwrap").is_file());
    assert_eq!(sandbox(&f).enforces(), bwrap_here);
    let off = Sandbox::new(
        Setting::Off,
        Layout { home: f.home.clone(), backend: f.backend.clone(), job_tools: f.jobs.clone() },
    )
    .with_homes(Homes::default());
    assert!(!off.enforces());
}

/// The per-worktree config and the attributes file of a git folder are read-only for a job, like
/// its hooks and its config; the commit itself still works.
#[test]
fn git_worktree_config_and_attributes_are_read_only_for_a_job() {
    let f = fixture();
    fs::create_dir_all(f.project.join(".git/info")).unwrap();
    write(&f.project.join(".git/config"), "[core]");
    let jail = jail(&f, Agent::Claude);
    let out = run(
        &f,
        &sandbox(&f),
        &jail,
        "echo x > .git/config.worktree; echo x > .git/info/attributes; echo ok > src.txt",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!f.project.join(".git/config.worktree").exists());
    assert!(!f.project.join(".git/info/attributes").exists());
    assert_eq!(fs::read_to_string(f.project.join("src.txt")).unwrap(), "ok\n");
}

/// A `.git` file whose folder does not point back at the project is refused: it is not this
/// project's git folder, so no writable access is given to it.
#[test]
fn a_git_file_without_a_back_link_from_its_folder_is_refused() {
    let f = fixture();
    fs::create_dir_all(f.project.join("other/.git-data")).unwrap();
    write(&f.project.join(".git"), "gitdir: other/.git-data\n");
    let jail = jail(&f, Agent::Claude);
    let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

/// The home folder is denied by default: a dotfile, a credential file and a secret folder of the user
/// are not there for a job. Only the allow-listed tool folder is, and it is read-only.
#[test]
fn the_home_folder_shows_only_the_agent_entries_and_the_tool_allow_list() {
    let f = fixture();
    write(&f.home.join(".bashrc"), "export X=1\n");
    write(&f.home.join(".npmrc"), "//registry/:_authToken=x\n");
    write(&f.home.join(".config/git/credentials"), "https://user:pw@host\n");
    write(&f.home.join(".cargo/credentials.toml"), "[registry]\n");
    write(&f.home.join(".cargo/bin/tool"), "#!/bin/sh\n");
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(f.home.join(".cargo/bin/tool"), fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "for p in .bashrc .npmrc .config/git/credentials .cargo/credentials.toml; do \
           test -e \"$HOME/$p\" && echo \"SEEN $p\"; done; \
         test -x \"$HOME/.cargo/bin/tool\" && echo TOOL; \
         echo y >> \"$HOME/.cargo/bin/tool\" 2>/dev/null && echo WRITABLE-TOOL; \
         echo z > \"$HOME/later\" 2>/dev/null && echo WRITABLE-HOME; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "TOOL", "the home folder shows more than the allow-list");
}

/// Names that run programs in a project are read-only even when they are missing, and Claude's shell
/// snapshots and session environment (sourced by later shells) are not writable by a job. Its project
/// folder still is.
#[test]
fn names_that_run_programs_and_claude_shell_folders_are_read_only_for_a_job() {
    let f = fixture();
    fs::create_dir_all(f.home.join(".claude/shell-snapshots")).unwrap();
    fs::create_dir_all(f.home.join(".claude/session-env")).unwrap();
    fs::create_dir_all(f.home.join(".claude/projects")).unwrap();
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "echo x > .npmrc 2>/dev/null && echo W1; echo x > .cargo/config.toml 2>/dev/null && echo W2; \
         echo x > \"$HOME/.claude/shell-snapshots/s.sh\" 2>/dev/null && echo W3; \
         echo x > \"$HOME/.claude/session-env/e\" 2>/dev/null && echo W4; \
         echo x > \"$HOME/.claude/projects/p\" && echo OK5; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "OK5");
}

/// Every git folder of a project is protected, not only the top one: a submodule's hooks and config,
/// a nested repository's hooks and config, and the project's `.git` cannot be renamed. Git itself still
/// works inside the job.
#[test]
fn submodule_and_nested_git_folders_are_read_only_and_the_git_folder_cannot_be_renamed() {
    let f = fixture();
    write(&f.project.join(".git/config"), "[core]");
    write(&f.project.join(".git/HEAD"), "ref: refs/heads/main\n");
    fs::create_dir_all(f.project.join(".git/refs")).unwrap();
    fs::create_dir_all(f.project.join(".git/objects")).unwrap();
    write(&f.project.join(".git/modules/m/config"), "[core]");
    fs::create_dir_all(f.project.join(".git/modules/m/hooks")).unwrap();
    write(&f.project.join("sub/.git/config"), "[core]");
    write(&f.project.join("sub/.git/HEAD"), "ref: refs/heads/main\n");
    fs::create_dir_all(f.project.join("sub/.git/hooks")).unwrap();
    write(&f.project.join("sub/.git/hooks/pre-commit"), "#!/bin/sh\n");
    write(&f.project.join("src.txt"), "a\n");
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "echo x > .git/modules/m/config 2>/dev/null && echo W1; \
         echo x > .git/modules/m/hooks/pre-commit 2>/dev/null && echo W2; \
         echo x > sub/.git/config 2>/dev/null && echo W3; \
         echo x > sub/.git/hooks/pre-commit 2>/dev/null && echo W4; \
         mv .git .gitx 2>/dev/null && echo W5; \
         echo ok > src.txt; git status >/dev/null 2>&1 && echo GIT-OK; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "GIT-OK", "a protected git folder was changed");
    assert!(f.project.join(".git").is_dir(), ".git was renamed");
    assert_eq!(
        fs::read_to_string(f.project.join("sub/.git/hooks/pre-commit")).unwrap(),
        "#!/bin/sh\n"
    );
    assert_eq!(fs::read_to_string(f.project.join("src.txt")).unwrap(), "ok\n");
}

/// The Antigravity sign-in token file is in its own CLI folder, and a job can refresh it there (as the
/// CLI does). The folder is not writable otherwise.
#[test]
fn antigravity_sign_in_token_file_in_its_own_folder_is_writable_for_its_job() {
    let f = fixture();
    write(&f.home.join(".gemini/antigravity-cli/antigravity-oauth-token-unified"), "OLD");
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Antigravity),
        "echo NEW > \"$HOME/.gemini/antigravity-cli/antigravity-oauth-token-unified\" && echo ok; \
         echo x > \"$HOME/.gemini/antigravity-cli/other\" 2>/dev/null && echo OTHER; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "ok", "the token file cannot be written by its job");
    assert_eq!(
        fs::read_to_string(f.home.join(".gemini/antigravity-cli/antigravity-oauth-token-unified"))
            .unwrap(),
        "NEW\n"
    );
}

/// A job's commit gets the identity of the user's git configuration, which is not in the job's home.
/// Only the name and the address are passed.
#[test]
fn a_job_commits_with_the_identity_of_the_users_git_configuration() {
    let f = fixture();
    let config = f.home.parent().unwrap().join("global.gitconfig");
    fs::write(&config, "[user]\n\tname = Test Person\n\temail = person@example.test\n[credential]\n\thelper = store\n").unwrap();
    // The backend reads the user's configuration through this variable, as git does.
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", &config) };
    let git = |args: &[&str]| {
        std::process::Command::new("git").current_dir(&f.project).args(args).output().unwrap()
    };
    assert!(git(&["init", "-q"]).status.success());
    assert!(
        git(&[
            "-c",
            "user.name=Seed",
            "-c",
            "user.email=seed@example.test",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "seed"
        ])
        .status
        .success()
    );
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "git commit -q --allow-empty -m job && echo COMMITTED; git log -1 --format=%an | tr -d '\\n'",
    );
    unsafe { std::env::remove_var("GIT_CONFIG_GLOBAL") };
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(
        stdout(&out).trim(),
        "COMMITTED\nTest Person",
        "the commit did not get the identity"
    );
}

/// A worktree's `.git` file is trusted only when git's own layout confirms it: a folder with a back link
/// but outside the `worktrees/` folder of its repository is refused, and so is a `.git` file that has
/// changed since its folder was accepted. The `.git` file itself is read-only for the job.
#[test]
fn a_worktree_git_file_is_accepted_only_in_gits_own_layout_and_as_first_accepted() {
    let f = fixture();
    let repo = f.project.parent().unwrap().join("repo");
    let worktree = |name: &str| {
        let gitdir = repo.join(".git/worktrees").join(name);
        fs::create_dir_all(&gitdir).unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        fs::write(gitdir.join("gitdir"), format!("{}\n", f.project.join(".git").display()))
            .unwrap();
        gitdir
    };
    fs::create_dir_all(repo.join(".git/objects")).unwrap();
    let first = worktree("project");
    fs::write(f.project.join(".git"), format!("gitdir: {}\n", first.display())).unwrap();
    let before = fs::read_to_string(f.project.join(".git")).unwrap();

    // The job cannot rewrite the .git file, and it is not moved away.
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "echo x > .git 2>/dev/null && echo REWROTE; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!stdout(&out).contains("REWROTE"));
    assert_eq!(fs::read_to_string(f.project.join(".git")).unwrap(), before);

    // A folder with a back link that is not in the repository's worktrees/ folder is refused.
    // A fresh project, so that only the layout check can refuse it (no record exists for it yet).
    let fresh = f.project.parent().unwrap().join("fresh");
    fs::create_dir_all(&fresh).unwrap();
    let elsewhere = f.home.parent().unwrap().join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("commondir"), format!("{}\n", repo.join(".git").display())).unwrap();
    fs::write(elsewhere.join("gitdir"), format!("{}\n", fresh.join(".git").display())).unwrap();
    fs::write(fresh.join(".git"), format!("gitdir: {}\n", elsewhere.display())).unwrap();
    let fresh_jail = Jail { project: fresh.clone(), ..jail(&f, Agent::Claude) };
    let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &fresh), &fresh_jail));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");

    // A worktree of the same repository that was accepted before is refused when the file changes to it.
    let second = worktree("other");
    fs::write(f.project.join(".git"), format!("gitdir: {}\n", second.display())).unwrap();
    let result =
        pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

/// A project inside the home folder works: its files are written, while the rest of the home folder (here
/// a dotfile beside it) is not there for the job.
#[test]
fn a_project_inside_the_home_folder_works_and_the_rest_of_home_does_not_show() {
    let f = fixture();
    write(&f.home.join(".bashrc"), "export X=1\n");
    let inside = f.home.join("work/app");
    fs::create_dir_all(&inside).unwrap();
    let jail = Jail { project: inside.clone(), ..jail(&f, Agent::Claude) };
    let out = run(
        &f,
        &sandbox(&f),
        &jail,
        "echo ok > result.txt && test -e \"$HOME/.bashrc\" && echo SEEN || echo HIDDEN",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "HIDDEN");
    assert_eq!(fs::read_to_string(inside.join("result.txt")).unwrap(), "ok\n");
}

/// Claude's configuration file is seen by its job without the MCP server entries, which hold tokens. The
/// other keys stay, the user's file is unchanged, and the job cannot write it.
#[test]
fn claudes_configuration_file_seen_by_a_job_has_no_mcp_tokens() {
    let f = fixture();
    let original = concat!(
        "{\"oauthAccount\":{\"organizationRole\":\"admin\"},",
        "\"mcpServers\":{\"s\":{\"env\":{\"TOKEN\":\"SECRET-TOKEN-1\"}}},",
        "\"projects\":{\"/p\":{\"allowedTools\":[\"Bash\"],",
        "\"mcpServers\":{\"q\":{\"headers\":{\"Authorization\":\"Bearer SECRET-TOKEN-2\"}}}}}}"
    );
    write(&f.home.join(".claude.json"), original);
    let out = run(
        &f,
        &sandbox(&f),
        &jail(&f, Agent::Claude),
        "grep -q SECRET \"$HOME/.claude.json\" && echo LEAKED || echo CLEAN; \
         grep -q organizationRole \"$HOME/.claude.json\" && echo KEPT; \
         grep -q allowedTools \"$HOME/.claude.json\" && echo KEPT2; \
         echo x >> \"$HOME/.claude.json\" 2>/dev/null && echo WRITABLE; true",
    );
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(stdout(&out).trim(), "CLEAN\nKEPT\nKEPT2");
    assert_eq!(fs::read_to_string(f.home.join(".claude.json")).unwrap(), original);
}

/// A folder outside the project that a link inside the project points at. Nothing in it may change.
fn outside_folder(f: &Fixture) -> PathBuf {
    let outside = f.home.parent().unwrap().join("outside");
    write(&outside.join("keep.txt"), "FAKE-OUTSIDE");
    outside
}

#[test]
fn a_linked_git_folder_is_refused_and_nothing_is_made_outside_the_project() {
    let f = fixture();
    let outside = outside_folder(&f);
    std::os::unix::fs::symlink(&outside, f.project.join(".git")).unwrap();
    let result =
        pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
    assert!(!outside.join("hooks").exists(), "no hooks folder is made outside the project");
    assert!(!outside.join("config").exists(), "no config file is made outside the project");
    assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "FAKE-OUTSIDE");
}

#[test]
fn a_linked_protected_name_is_refused_and_its_target_is_not_shown() {
    let f = fixture();
    let outside = outside_folder(&f);
    std::os::unix::fs::symlink(outside.join("keep.txt"), f.project.join(".envrc")).unwrap();
    let result =
        pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
    assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "FAKE-OUTSIDE");
}

#[test]
fn a_dangling_link_in_git_is_refused_and_no_file_is_created_at_its_target() {
    let f = fixture();
    let outside = outside_folder(&f);
    fs::create_dir_all(f.project.join(".git")).unwrap();
    std::os::unix::fs::symlink(outside.join("created-config"), f.project.join(".git/config"))
        .unwrap();
    let result =
        pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
    assert!(!outside.join("created-config").exists(), "no file is created through the link");
}

#[test]
fn a_link_to_another_jobs_socket_is_refused_as_an_endpoint() {
    let f = fixture();
    std::os::unix::fs::symlink(f.jobs.join("job-2/job-2.sock"), f.jobs.join("job-1/link.sock"))
        .unwrap();
    let jail = Jail { endpoint: Some(f.jobs.join("job-1/link.sock")), ..jail(&f, Agent::Other) };
    let result = pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

#[test]
fn the_job_has_its_own_ipc_namespace_so_host_shared_memory_is_not_reachable() {
    let f = fixture();
    let host = fs::read_link("/proc/self/ns/ipc").unwrap();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "readlink /proc/self/ns/ipc");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_ne!(stdout(&out).trim(), host.display().to_string(), "the IPC namespace is the host's");
}

/// Runs a job under the sandbox, or says why the sandbox refused to start it.
fn attempt(f: &Fixture, jail: &Jail, script: &str) -> Result<Output, SandboxError> {
    let spec = ProcessSpec {
        env_set: BTreeMap::from([("HOME".to_owned(), f.home.display().to_string())]),
        ..spec_sh(script, &f.project)
    };
    let wrapped = pollster(sandbox(f).wrap_for(spec, jail))?;
    Ok(Command::new(&wrapped.program)
        .args(&wrapped.args)
        .current_dir(&wrapped.cwd)
        .env_clear()
        .envs(&wrapped.env_set)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("the sandbox runs"))
}

/// A refusal must name the path (its last part) and say how to get the job started again.
fn assert_refusal_names(error: &SandboxError, path: &str) {
    let message = error.to_string();
    assert!(matches!(error, SandboxError::Refused(_)), "{message}");
    assert!(message.contains(path), "the refusal must name {path}: {message}");
    assert!(message.contains("start the job again"), "the refusal must say the way out: {message}");
}

/// Git writes its config through the project, so a job that is started has the config and the
/// folders it names. A config file with the given text is written into the project's git folder.
fn git_config(f: &Fixture, text: &str) {
    write(&f.project.join(".git/config"), text);
}

#[test]
fn a_link_inside_git_for_a_protected_name_refuses_the_job_and_nothing_outside_changes() {
    for name in ["config", "config.worktree", "hooks", "commondir", "gitdir"] {
        let f = fixture();
        let outside = outside_folder(&f);
        fs::create_dir_all(f.project.join(".git")).unwrap();
        let target = if name == "hooks" { outside.clone() } else { outside.join("keep.txt") };
        std::os::unix::fs::symlink(&target, f.project.join(".git").join(name)).unwrap();
        let error = attempt(&f, &jail(&f, Agent::Claude), "echo x > .git/x")
            .expect_err(&format!("a linked .git/{name} must refuse the job"));
        assert_refusal_names(&error, name);
        assert_eq!(fs::read_to_string(outside.join("keep.txt")).unwrap(), "FAKE-OUTSIDE");
        assert!(!outside.join("x").exists());
    }
}

#[test]
fn a_relative_hooks_path_inside_the_project_cannot_be_written_or_replaced_by_a_job() {
    let f = fixture();
    git_config(&f, "[core]\n\thooksPath = .githooks\n");
    write(&f.project.join(".githooks/pre-commit"), "ORIGINAL");
    let out = attempt(
        &f,
        &jail(&f, Agent::Claude),
        "rm -f .githooks/pre-commit; echo EVIL > .githooks/pre-commit; echo EVIL > .githooks/new; echo ok > src.txt",
    )
    .expect("the job starts");
    assert_eq!(
        fs::read_to_string(f.project.join(".githooks/pre-commit")).unwrap(),
        "ORIGINAL",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!f.project.join(".githooks/new").exists());
}

#[test]
fn an_absolute_hooks_path_inside_the_project_cannot_be_written_by_a_job() {
    let f = fixture();
    let hooks = f.project.join("hooks-abs");
    git_config(&f, &format!("[core]\n\thooksPath = {}\n", hooks.display()));
    write(&hooks.join("pre-commit"), "ORIGINAL");
    let _ = attempt(
        &f,
        &jail(&f, Agent::Claude),
        "rm -f hooks-abs/pre-commit; echo EVIL > hooks-abs/pre-commit; echo EVIL > hooks-abs/new",
    )
    .expect("the job starts");
    assert_eq!(fs::read_to_string(hooks.join("pre-commit")).unwrap(), "ORIGINAL");
    assert!(!hooks.join("new").exists());
}

#[test]
fn an_include_path_inside_the_project_cannot_be_written_or_replaced_by_a_job() {
    let f = fixture();
    git_config(&f, "[include]\n\tpath = ../extra.cfg\n");
    write(&f.project.join("extra.cfg"), "ORIGINAL");
    let _ = attempt(&f, &jail(&f, Agent::Claude), "rm -f extra.cfg; echo EVIL > extra.cfg")
        .expect("the job starts");
    assert_eq!(fs::read_to_string(f.project.join("extra.cfg")).unwrap(), "ORIGINAL");
}

#[test]
fn an_include_if_path_inside_the_project_cannot_be_written_by_a_job() {
    let f = fixture();
    git_config(&f, "[includeIf \"gitdir:/nowhere/\"]\n\tpath = ../cond.cfg\n");
    write(&f.project.join("cond.cfg"), "ORIGINAL");
    let _ = attempt(&f, &jail(&f, Agent::Claude), "rm -f cond.cfg; echo EVIL > cond.cfg")
        .expect("the job starts");
    assert_eq!(fs::read_to_string(f.project.join("cond.cfg")).unwrap(), "ORIGINAL");
}

#[test]
fn a_hooks_path_whose_leaf_is_a_link_refuses_the_job_and_names_the_path() {
    let f = fixture();
    write(&f.project.join("real-hooks/pre-commit"), "ORIGINAL");
    std::os::unix::fs::symlink(f.project.join("real-hooks"), f.project.join("hooks-link")).unwrap();
    git_config(&f, "[core]\n\thooksPath = hooks-link\n");
    let error =
        attempt(&f, &jail(&f, Agent::Claude), "true").expect_err("a linked leaf must refuse");
    assert_refusal_names(&error, "hooks-link");
}

#[test]
fn a_hooks_path_through_a_linked_parent_refuses_the_job_and_names_the_path() {
    let f = fixture();
    write(&f.project.join("real/hooks/pre-commit"), "ORIGINAL");
    std::os::unix::fs::symlink(f.project.join("real"), f.project.join("parent-link")).unwrap();
    git_config(&f, "[core]\n\thooksPath = parent-link/hooks\n");
    let error =
        attempt(&f, &jail(&f, Agent::Claude), "true").expect_err("a linked parent must refuse");
    assert_refusal_names(&error, "parent-link");
}

#[test]
fn an_absolute_hooks_path_through_a_link_refuses_the_job() {
    let f = fixture();
    write(&f.project.join("real/hooks/pre-commit"), "ORIGINAL");
    std::os::unix::fs::symlink(f.project.join("real"), f.project.join("abs-link")).unwrap();
    git_config(&f, &format!("[core]\n\thooksPath = {}/abs-link/hooks\n", f.project.display()));
    let error = attempt(&f, &jail(&f, Agent::Claude), "true")
        .expect_err("a linked absolute path must refuse");
    assert_refusal_names(&error, "abs-link");
}

#[test]
fn an_include_path_through_a_link_refuses_the_job_and_names_the_path() {
    let f = fixture();
    write(&f.project.join("real/extra.cfg"), "ORIGINAL");
    std::os::unix::fs::symlink(f.project.join("real"), f.project.join("inc-link")).unwrap();
    git_config(&f, "[include]\n\tpath = ../inc-link/extra.cfg\n");
    let error =
        attempt(&f, &jail(&f, Agent::Claude), "true").expect_err("a linked include must refuse");
    assert_refusal_names(&error, "inc-link");
}

#[test]
fn a_link_in_the_hooks_folder_to_a_project_file_refuses_the_job() {
    let f = fixture();
    write(&f.project.join("evil.sh"), "ORIGINAL");
    write(&f.project.join(".git/hooks/keep"), "");
    std::os::unix::fs::symlink(f.project.join("evil.sh"), f.project.join(".git/hooks/pre-commit"))
        .unwrap();
    let error =
        attempt(&f, &jail(&f, Agent::Claude), "true").expect_err("a link in hooks must refuse");
    assert_refusal_names(&error, "pre-commit");
    assert_eq!(fs::read_to_string(f.project.join("evil.sh")).unwrap(), "ORIGINAL");
}

#[test]
fn the_local_servers_password_cannot_be_read_from_a_project_that_holds_its_folder() {
    // The home folder itself is refused as a project, so these are the folders above the two.
    for (project, file) in [
        (".config", ".config/yukioshi/service.json"),
        (".local", ".local/state/yukioshi/service.json"),
    ] {
        let f = fixture();
        write(&f.home.join(file), "FAKE-SERVER-PASSWORD");
        write(&f.home.join(project).join("ordinary.txt"), "visible");
        let jail = Jail { project: f.home.join(project), ..jail(&f, Agent::Claude) };
        let script = format!("cat ordinary.txt; cat \"$HOME/{file}\"");
        let out = run(&f, &sandbox(&f), &jail, &script);
        assert!(stdout(&out).contains("visible"), "{}", String::from_utf8_lossy(&out.stderr));
        assert!(!stdout(&out).contains("PASSWORD"), "{file} must not reach the job");
    }
}

#[test]
fn a_job_tools_folder_inside_the_state_folder_still_starts() {
    let f = fixture();
    let jobs = f.home.join(".local/state/yukioshi/jobs");
    write(&jobs.join("job-1/job-1.sock"), "OWN-SOCKET");
    let f = Fixture { jobs: jobs.clone(), ..f };
    let jail = Jail { endpoint: Some(jobs.join("job-1/job-1.sock")), ..jail(&f, Agent::Claude) };
    let out = run(&f, &sandbox(&f), &jail, "cat main.txt");
    assert_eq!(stdout(&out), "project", "{}", String::from_utf8_lossy(&out.stderr));
}

/// A folder outside /tmp, which the sandbox covers: a job sees what is there.
fn seen_folder() -> tempfile::TempDir {
    tempfile::tempdir_in("/var/tmp").unwrap()
}

fn with_config(f: &Fixture, config: PathBuf) -> Sandbox {
    sandbox(f).with_homes(Homes { yukioshi_config: Some(config), ..Homes::default() })
}

#[test]
fn the_local_servers_password_cannot_be_read_from_a_custom_config_folder() {
    let f = fixture();
    let outside = seen_folder();
    let custom = outside.path().join("custom");
    write(&custom.join("service.json"), "FAKE-SERVER-PASSWORD");
    let script = format!("cat main.txt; cat {}/service.json", custom.display());
    let out = run(&f, &with_config(&f, custom), &jail(&f, Agent::Claude), &script);
    assert!(stdout(&out).contains("project"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!stdout(&out).contains("PASSWORD"), "{}", stdout(&out));
}

#[test]
fn a_folder_behind_a_link_is_hidden_at_both_names() {
    let f = fixture();
    let outside = seen_folder();
    write(&outside.path().join("real/service.json"), "FAKE-SERVER-PASSWORD");
    std::os::unix::fs::symlink(outside.path().join("real"), outside.path().join("link")).unwrap();
    let script = format!(
        "cd {}; cat real/service.json link/service.json; echo end",
        outside.path().display()
    );
    let sandbox = with_config(&f, outside.path().join("link"));
    let out = run(&f, &sandbox, &jail(&f, Agent::Claude), &script);
    assert!(stdout(&out).contains("end"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!stdout(&out).contains("PASSWORD"), "{}", stdout(&out));
}

#[test]
fn a_server_folder_made_after_the_job_started_stays_hidden() {
    let f = fixture();
    let outside = seen_folder();
    let custom = outside.path().join("later");
    let (seen, ready) = (custom.clone(), f.project.join("ready"));
    let writer = std::thread::spawn(move || {
        for _ in 0..1000 {
            if ready.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        write(&seen.join("service.json"), "FAKE-SERVER-PASSWORD");
        write(&ready.with_file_name("written"), "");
    });
    let script = format!(
        "touch ready; while [ ! -e written ]; do sleep 0.05; done; cat {}/service.json; echo end",
        custom.display()
    );
    let out = run(&f, &with_config(&f, custom), &jail(&f, Agent::Claude), &script);
    writer.join().unwrap();
    assert!(stdout(&out).contains("end"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!stdout(&out).contains("PASSWORD"), "{}", stdout(&out));
}

#[test]
fn a_folder_the_client_names_is_hidden_and_stays_so_after_a_restart() {
    let f = fixture();
    let outside = seen_folder();
    write(&outside.path().join("service.json"), "FAKE-SERVER-PASSWORD");
    let list = f.backend.join("hidden-folders.json");
    let first = sandbox(&f).with_hidden_file(list.clone());
    first.hidden_folders().add(&[outside.path().to_path_buf()]).unwrap();
    let again = sandbox(&f).with_hidden_file(list);
    let script = format!("echo end; cat {}/service.json", outside.path().display());
    let out = run(&f, &again, &jail(&f, Agent::Claude), &script);
    assert!(stdout(&out).contains("end"), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(!stdout(&out).contains("PASSWORD"), "{}", stdout(&out));
}

#[test]
fn a_job_is_refused_when_a_server_folder_cannot_be_hidden() {
    let f = fixture();
    // Under /proc nothing can be made, so the missing folder cannot be covered.
    let sandbox = with_config(&f, PathBuf::from("/proc/yukioshi-none/config"));
    let result = pollster(sandbox.wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Refused(_))), "{result:?}");
}

/// Calls that the seccomp filter fails with EPERM, and sockets that it lets through, printed one per
/// line as `name=result`. Run under python3 from the project, so the job's own tools are used.
const SECCOMP_PROBE: &str = r#"
import ctypes, errno, platform, socket
libc = ctypes.CDLL(None, use_errno=True)
arm = platform.machine() in ("aarch64", "arm64")
NR = {"bpf": 280 if arm else 321, "keyctl": 219 if arm else 250, "io_uring_setup": 425}

def call(name, *args):
    ctypes.set_errno(0)
    r = libc.syscall(ctypes.c_long(NR[name]), *[ctypes.c_long(a) for a in args])
    return "ok" if r >= 0 else errno.errorcode.get(ctypes.get_errno(), "errno")

def sock(family, kind):
    try:
        socket.socket(family, kind, 0).close()
        return "ok"
    except OSError as error:
        return errno.errorcode.get(error.errno, "errno")

params = ctypes.create_string_buffer(256)
print("bpf=" + call("bpf", 0, 0, 0))
print("keyctl=" + call("keyctl", 1, 0, 0, 0, 0))
print("io_uring_setup=" + call("io_uring_setup", 1, ctypes.addressof(params)))
print("AF_PACKET=" + sock(socket.AF_PACKET, socket.SOCK_RAW))
print("AF_ALG=" + sock(38, socket.SOCK_SEQPACKET))
print("AF_UNIX=" + sock(socket.AF_UNIX, socket.SOCK_STREAM))
print("AF_INET=" + sock(socket.AF_INET, socket.SOCK_STREAM))
print("AF_INET6=" + sock(socket.AF_INET6, socket.SOCK_STREAM))
print("AF_NETLINK=" + sock(socket.AF_NETLINK, socket.SOCK_RAW))
if not arm:
    NR["x32_getpid"] = 0x40000000 + 39
    print("x32=" + call("x32_getpid"))
"#;

fn probe_lines(text: &str) -> Vec<String> {
    text.lines().map(str::to_owned).collect()
}

#[test]
fn blocked_calls_fail_with_eperm_inside_the_sandbox() {
    let f = fixture();
    write(&f.project.join("probe.py"), SECCOMP_PROBE);
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Other), "python3 -I probe.py");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines = probe_lines(&stdout(&out));
    for blocked in
        ["bpf=EPERM", "keyctl=EPERM", "io_uring_setup=EPERM", "AF_PACKET=EPERM", "AF_ALG=EPERM"]
    {
        assert!(lines.iter().any(|line| line == blocked), "{blocked} missing in {lines:?}");
    }
    #[cfg(target_arch = "x86_64")]
    assert!(lines.iter().any(|line| line == "x32=EPERM"), "x32 call not refused: {lines:?}");
}

#[test]
fn allowed_sockets_and_calls_still_work_inside_the_sandbox() {
    let f = fixture();
    write(&f.project.join("probe.py"), SECCOMP_PROBE);
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Claude), "python3 -I probe.py");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines = probe_lines(&stdout(&out));
    for allowed in ["AF_UNIX=ok", "AF_INET=ok", "AF_INET6=ok", "AF_NETLINK=ok"] {
        assert!(lines.iter().any(|line| line == allowed), "{allowed} missing in {lines:?}");
    }
}

#[test]
fn a_nested_bubblewrap_of_a_claude_jail_still_runs_under_the_filter() {
    check_nested_bubblewrap(&fixture(), Agent::Claude);
}

#[test]
fn ptrace_is_not_blocked_so_strace_works_inside_the_sandbox() {
    let have = Command::new("sh").args(["-c", "command -v strace"]).output().unwrap();
    if !have.status.success() {
        eprintln!("strace is not installed: the ptrace check is skipped");
        return;
    }
    let f = fixture();
    let out = run(&f, &sandbox(&f), &jail(&f, Agent::Other), "strace -f true");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn the_same_probe_outside_the_sandbox_gets_past_the_filtered_calls() {
    // The control: without the sandbox the keyring call succeeds, so the EPERM above comes from the
    // filter and not from the host.
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("probe.py");
    write(&script, SECCOMP_PROBE);
    let out = Command::new("python3").arg("-I").arg(&script).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines = probe_lines(&stdout(&out));
    assert!(lines.iter().any(|line| line == "keyctl=ok"), "{lines:?}");
}

#[test]
fn a_job_is_refused_when_its_seccomp_filter_cannot_be_written() {
    let f = fixture();
    // The filter folder is a file: the filter cannot be written there, so the job is refused.
    write(&f.backend.join("seccomp"), "not a folder");
    let result =
        pollster(sandbox(&f).wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Claude)));
    assert!(matches!(result, Err(SandboxError::Unavailable { .. })), "{result:?}");
}

/// A Playwright folder with one "browser" that can be started, and a neighbour in the cache folder.
fn browsers_in(folder: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let program = folder.join("chromium-1/chrome");
    write(&program, "#!/bin/sh\necho browser-started\n");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    program
}

fn with_browsers_path(f: &Fixture, path: &Path) -> Sandbox {
    let homes = Homes { playwright: Some(path.to_owned()), ..Homes::default() };
    sandbox(f).with_homes(homes)
}

#[test]
fn installed_playwright_browsers_can_be_started_but_not_changed() {
    let f = fixture();
    let program = browsers_in(&f.home.join(".cache/ms-playwright"));
    write(&f.home.join(".cache/neighbour/secret"), "FAKE-NEIGHBOUR");
    let script = "\"$HOME/.cache/ms-playwright/chromium-1/chrome\"; \
        cat \"$HOME/.cache/neighbour/secret\" 2>/dev/null; ls \"$HOME/.cache\"; \
        mkdir \"$HOME/.cache/ms-playwright/chromium-2\"; echo x >> \"$HOME/.cache/ms-playwright/chromium-1/chrome\"; true";
    let out = run(&f, &sandbox(&f).with_homes(Homes::default()), &jail(&f, Agent::Other), script);
    assert_eq!(stdout(&out), "browser-started\nms-playwright\n");
    let errors = String::from_utf8_lossy(&out.stderr);
    assert!(errors.contains("Read-only file system"), "{errors}");
    assert!(!f.home.join(".cache/ms-playwright/chromium-2").exists());
    assert!(std::fs::read_to_string(program).unwrap().ends_with("browser-started\n"));
}

#[test]
fn the_browsers_of_a_named_folder_are_shown_read_only() {
    let f = fixture();
    let folder = f.home.canonicalize().unwrap().join("tools/browsers");
    browsers_in(&folder);
    let script =
        format!("{0}/chromium-1/chrome; touch {0}/new 2>/dev/null; true", folder.display());
    let out = run(&f, &with_browsers_path(&f, &folder), &jail(&f, Agent::Other), &script);
    assert_eq!(stdout(&out), "browser-started\n");
    assert!(!folder.join("new").exists());
}

#[test]
fn a_crafted_browsers_path_is_ignored() {
    let f = fixture();
    let home = f.home.canonicalize().unwrap();
    // Each holds something that looks like a browser, so only the rule under test refuses it.
    browsers_in(&home.join(".hidden-tools"));
    browsers_in(&home.join(".ssh/browsers"));
    browsers_in(&home.join("real/browsers"));
    std::os::unix::fs::symlink(home.join("real/browsers"), home.join("linked")).unwrap();
    browsers_in(&home.join("mixed"));
    write(&home.join("mixed/notes.txt"), "FAKE-NOTES");
    let outside = tempfile::tempdir_in("/var/tmp").unwrap();
    browsers_in(outside.path());
    for path in [
        home.clone(),
        home.join(".cache"),
        home.join(".hidden-tools"),
        home.join(".ssh/browsers"),
        home.join("linked"),
        home.join("mixed"),
        home.join("real/browsers/../browsers"),
    ] {
        let script = format!("cat '{}/chromium-1/chrome' 2>/dev/null; true", path.display());
        let out = run(&f, &with_browsers_path(&f, &path), &jail(&f, Agent::Other), &script);
        assert_eq!(stdout(&out), "", "{} was shown", path.display());
    }
    // A folder outside the home folder gets no mount of its own.
    let wrapped = pollster(
        with_browsers_path(&f, outside.path())
            .wrap_for(spec_sh("true", &f.project), &jail(&f, Agent::Other)),
    )
    .unwrap();
    assert!(!wrapped.spec.args.iter().any(|arg| arg == outside.path().as_os_str()));
}
