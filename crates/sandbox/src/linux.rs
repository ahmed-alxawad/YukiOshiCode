//! The Linux sandbox: bubblewrap. Its mounts are built from a profile in a fixed order, so that a
//! root shown inside a hidden folder stays visible and nothing else of the folder does.
//!
//! The mount order and the arguments follow what bubblewrap's own documentation describes; the
//! code is written here, not copied.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use yukioshi_agent_protocol::{AgentSandbox, Network, ProcessSpec};

use crate::error::SandboxError;
use crate::profile::{Profile, Root, Target, TargetKind};
use crate::seccomp;

const TOOL: &str = "bwrap";

/// The shell that opens the seccomp filter on descriptor 9 and then replaces itself with bubblewrap,
/// which reads the filter from that descriptor (`--seccomp 9`). The path is an argument, never part
/// of the script.
const OPEN_FILTER: &str = "f=$1; shift; exec \"$@\" 9<\"$f\"";
/// The same, for a job with its own terminal: the shell ignores Ctrl-C while it starts bubblewrap.
const OPEN_FILTER_OWN_TERMINAL: &str = "trap '' INT; f=$1; shift; exec \"$@\" 9<\"$f\"";
const SHELL: &str = "/bin/sh";
const FILTER_FD: &str = "9";

/// Holds the reason a sandbox could not start, so the message stays short.
const REASON_LIMIT: usize = 400;

pub(crate) async fn wrap(
    profile: &Profile,
    spec: ProcessSpec,
    tool_dirs: &[PathBuf],
    backend: &Path,
) -> Result<ProcessSpec, SandboxError> {
    let bwrap = find_tool(TOOL, tool_dirs).ok_or_else(missing_tool)?;
    let filter = seccomp::write_filter(&backend.join("seccomp")).map_err(|error| {
        SandboxError::Unavailable {
            why: format!("the seccomp filter of the sandbox cannot be written: {error}"),
            fix: SECCOMP_FIX.into(),
        }
    })?;
    let mut base = arguments(profile);
    base.extend(["--seccomp".into(), FILTER_FD.into()]);
    probe(&bwrap, &filter, &base).await?;

    let ProcessSpec { program, args, cwd, env_set, env_remove, env_keep } = spec;
    let mut wrapped = base;
    wrapped.push("--".into());
    // A job with its own terminal runs its program through the job helper (see sandbox.rs), which gives
    // the job the default SIGINT disposition before it starts the program.
    wrapped.push(program.into_os_string());
    wrapped.extend(args);
    // The shell opens the filter and starts bubblewrap. A job with its own terminal also needs the
    // shell's SIGINT handling: Ctrl-C from the job's terminal goes to every process of its foreground
    // group, bubblewrap included. Bubblewrap has no handler, so it would die at once and take the job
    // with it (and its trap) before the job could act on the signal. So the shell starts bubblewrap with
    // SIGINT ignored (it passes the signal on to the job), and the job helper gives the job the default back.
    let script = if profile.own_terminal { OPEN_FILTER_OWN_TERMINAL } else { OPEN_FILTER };
    let mut shell: Vec<OsString> = ["-c", script, "sh"].map(OsString::from).to_vec();
    shell.push(filter.into_os_string());
    shell.push(bwrap.into_os_string());
    shell.extend(wrapped);
    Ok(ProcessSpec {
        program: PathBuf::from(SHELL),
        args: shell,
        cwd,
        env_set,
        env_remove,
        env_keep,
    })
}

/// The bubblewrap arguments of a profile, without the program to run.
pub(crate) fn arguments(profile: &Profile) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--die-with-parent",
        "--unshare-user",
        "--unshare-pid",
        // System V message queues and shared memory are shared with the host unless they are unshared.
        "--unshare-ipc",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    push_run(&mut args);
    // The `service` level has no network of its own either: its forwarder reaches the relay through the
    // socket that is bound in, so only `full` keeps the host's network.
    if profile.network != Network::Full {
        args.push("--unshare-net".into());
    }
    // A job without a terminal of its own is put in a new session, so it has no controlling terminal:
    // nothing it types can reach the terminal of the user who started the backend (TIOCSTI), and
    // opening /dev/tty fails. A job with its own terminal is in that terminal's session instead.
    if !profile.own_terminal {
        args.push("--new-session".into());
    }
    if let Some(home) = &profile.home {
        // The home folder is an empty folder of its own. Only the roots of the profile are shown in
        // it, so the rest of the user's home (secrets, dotfiles, files made later) is not there.
        args.push("--tmpfs".into());
        args.push(home.into());
        for replacement in &profile.replaced {
            args.push("--ro-bind".into());
            args.push(replacement.source.clone().into());
            args.push(replacement.target.clone().into());
        }
    }
    for target in profile.hidden_first() {
        push_hide(&mut args, target);
    }
    for root in &profile.roots {
        let flag = if root.writable { "--bind" } else { "--ro-bind" };
        push_root(&mut args, flag, root);
    }
    // Read-only only now: the mount points of the roots above had to be made in the writable folder.
    // A mount inside it keeps its own flags, so each root keeps its access.
    if let Some(home) = &profile.home {
        args.push("--remount-ro".into());
        args.push(home.into());
    }
    for target in profile.hidden_last() {
        push_hide(&mut args, target);
    }
    args
}

/// The job's own empty /run. The host's sockets there (the session bus and systemd user manager,
/// the Docker, podman and containerd sockets, snapd) would let the job act outside the sandbox.
/// Name resolution keeps the one file it needs: when /etc/resolv.conf points into /run, that
/// target is bound read-only at its own path.
fn push_run(args: &mut Vec<OsString>) {
    args.extend(["--tmpfs", "/run"].iter().map(OsString::from));
    if let Ok(target) = std::fs::canonicalize("/etc/resolv.conf")
        && target.starts_with("/run")
    {
        args.push("--ro-bind".into());
        args.push(target.clone().into());
        args.push(target.into());
    }
}

fn push_bind(args: &mut Vec<OsString>, flag: &str, path: &Path) {
    args.push(flag.into());
    args.push(path.into());
    args.push(path.into());
}

fn push_root(args: &mut Vec<OsString>, flag: &str, root: &Root) {
    push_bind(args, flag, &root.path);
}

/// A folder is covered by an empty folder in memory; a file is replaced by the empty device.
fn push_hide(args: &mut Vec<OsString>, target: &Target) {
    match target.kind {
        TargetKind::Folder => {
            args.push("--tmpfs".into());
            args.push((&target.path).into());
        }
        TargetKind::File => {
            args.push("--ro-bind".into());
            args.push("/dev/null".into());
            args.push((&target.path).into());
        }
    }
}

/// Runs bubblewrap with the profile's arguments and a program that does nothing, so that a sandbox
/// which cannot start is found before a job is started in it.
async fn probe(bwrap: &Path, filter: &Path, base: &[OsString]) -> Result<(), SandboxError> {
    let output = tokio::process::Command::new(SHELL)
        .args(["-c", OPEN_FILTER, "sh"])
        .arg(filter)
        .arg(bwrap)
        .args(base)
        .args(["--", "/bin/true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|error| SandboxError::Unavailable {
            why: format!("bubblewrap cannot be run: {error}"),
            fix: INSTALL_FIX.into(),
        })?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(SandboxError::Unavailable {
        why: format!("bubblewrap could not create its sandbox: {}", limit(stderr.trim())),
        fix: USERNS_FIX.into(),
    })
}

/// The program that checks the sandbox from inside it, run with bubblewrap's path as `$1`. It prints the
/// process's AppArmor label first, then whether bubblewrap can make the user namespace that a nested sandbox needs.
pub(crate) const NESTED_PROBE: &str = "cat /proc/self/attr/current 2>/dev/null; echo; \"$1\" --ro-bind / / --unshare-user -- /bin/true >/dev/null 2>&1; echo \"nested-exit=$?\"";

/// What the probe printed from inside the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NestedProbe {
    pub label: String,
    pub nested_ok: bool,
}

/// Reads the probe's output: its first line is the label, and a line `nested-exit=N` says whether the nested
/// bubblewrap ran (N is 0). Without that line the check did not finish, so nothing is read from it.
pub(crate) fn parse_nested_probe(stdout: &str) -> Option<NestedProbe> {
    let label = stdout.lines().next()?.trim().to_owned();
    let exit = stdout.lines().find_map(|line| line.strip_prefix("nested-exit="))?;
    Some(NestedProbe { label, nested_ok: exit.trim() == "0" })
}

/// Whether the label is the one Ubuntu's AppArmor profile for bubblewrap gives a child: it forbids
/// user namespaces there, so a bubblewrap started inside the sandbox cannot make its own sandbox.
pub(crate) fn label_forbids_nesting(label: &str) -> bool {
    label.contains("unpriv_bwrap") && label.contains("(enforce)")
}

/// Whether a nested sandbox of an agent can start inside ours. `Blocked` names the label of the
/// process inside our sandbox, so the refusal can say what stopped it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NestedSandbox {
    Works,
    Blocked { label: String },
}

/// The refusal before an agent that brings its own bubblewrap sandbox is started, when that sandbox
/// cannot start inside ours. No sandbox is switched off to get past it.
pub(crate) fn own_sandbox_refusal(nested: &NestedSandbox) -> Option<SandboxError> {
    let NestedSandbox::Blocked { label } = nested else {
        return None;
    };
    let cause = if label_forbids_nesting(label) {
        "Ubuntu's AppArmor profile for bubblewrap forbids user namespaces in child programs"
    } else {
        "bubblewrap cannot make its user namespace inside the sandbox"
    };
    Some(SandboxError::Unavailable {
        why: format!(
            "the agent's own sandbox (bubblewrap) cannot start inside YukiOshi's sandbox: the process inside it is labelled `{label}`, and {cause}"
        ),
        fix: "run the job where bubblewrap can start inside a sandbox (on Ubuntu its AppArmor profile for bwrap decides this); the job is not started, and no sandbox is switched off".into(),
    })
}

/// Decides between `Keep`, `OnlyOuter` and the refusal, from the nested probe and the proof's output.
/// The proof is read only when the nested sandbox is blocked by the AppArmor label; it is never trusted
/// on its own.
pub(crate) fn outer_only_decision(
    nested: &NestedSandbox,
    proof: &str,
    network: Network,
) -> Result<AgentSandbox, SandboxError> {
    match nested {
        NestedSandbox::Works => Ok(AgentSandbox::Keep),
        NestedSandbox::Blocked { label } if label_forbids_nesting(label) => {
            parse_proof(proof, network)
                .map(|()| AgentSandbox::OnlyOuter)
                .map_err(|reason| SandboxError::Unavailable {
                    why: format!("the proof inside the job's sandbox did not hold: {reason}"),
                    fix: "the job is not started, and no sandbox is switched off; check the sandbox on this system, then start the job again".into(),
                })
        }
        NestedSandbox::Blocked { .. } => own_sandbox_refusal(nested).map_or(Ok(AgentSandbox::Keep), Err),
    }
}

/// Reads the proof's output and says why it does not hold. The proof prints `write-outside=`,
/// `hidden=`, and (unless the network is full) `network=`, one line each, then the `NoNewPrivs:` and
/// `Seccomp:` lines of its `/proc/self/status`. Every check must be printed exactly once with its
/// expected value; anything missing, repeated or different refuses.
pub(crate) fn parse_proof(stdout: &str, network: Network) -> Result<(), String> {
    let pairs = proof_pairs(stdout);
    expect_value(&pairs, "write-outside", "denied")?;
    expect_value(&pairs, "hidden", "unreadable")?;
    if network != Network::Full {
        expect_value(&pairs, "network", "blocked")?;
    }
    expect_value(&pairs, "NoNewPrivs", "1")?;
    expect_value(&pairs, "Seccomp", "2")?;
    Ok(())
}

/// The `key=value` and `Key: value` lines of the proof's output, trimmed.
fn proof_pairs(stdout: &str) -> Vec<(&str, &str)> {
    stdout
        .lines()
        .filter_map(|line| {
            line.split_once('=')
                .or_else(|| line.split_once(':'))
                .map(|(key, value)| (key.trim(), value.trim()))
        })
        .collect()
}

fn expect_value(pairs: &[(&str, &str)], key: &str, wanted: &str) -> Result<(), String> {
    let found: Vec<&str> =
        pairs.iter().filter(|(name, _)| *name == key).map(|(_, value)| *value).collect();
    match found.as_slice() {
        [] => Err(format!("{key} was not printed")),
        [value] if *value == wanted => Ok(()),
        [value] => Err(format!("{key} is `{value}`, not `{wanted}`")),
        _ => Err(format!("{key} was printed more than once")),
    }
}

/// What the proof runs inside the job's jail, with a folder outside the allowed ones as `$1` and a
/// file of a hidden folder as `$2`. A check that cannot be made prints nothing, which refuses.
pub(crate) const PROOF: &str = r#"
if [ -d "$1" ] || [ -d "${1%/*}" ]; then
  if (: > "$1/written") 2>/dev/null; then echo write-outside=allowed; else echo write-outside=denied; fi
fi
if [ -r /bin/sh ]; then
  if cat "$2" >/dev/null 2>&1; then echo hidden=readable; else echo hidden=unreadable; fi
fi
if links=$(tail -n +3 /proc/net/dev) && [ -n "$links" ]; then
  others=$(printf '%s\n' "$links" | grep -v '^ *lo:' | wc -l)
  if [ "$others" -eq 0 ]; then echo network=blocked; else echo network=open; fi
fi
grep -E '^(NoNewPrivs|Seccomp):' /proc/self/status
"#;

/// How long a check inside the sandbox may take.
pub(crate) const CHECK_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

pub(crate) fn check_failed(what: &str) -> SandboxError {
    SandboxError::Unavailable {
        why: format!("the check of the sandbox before the start did not pass: {what}"),
        fix: "the job is not started, and no sandbox is switched off; check that bubblewrap runs on this system, then start the job again".into(),
    }
}

/// Runs a check and returns what it printed. A check that takes longer than `limit` is ended, and
/// refuses like one that cannot be run.
pub(crate) async fn run_bounded(
    mut command: tokio::process::Command,
    limit: std::time::Duration,
) -> Result<String, SandboxError> {
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    match tokio::time::timeout(limit, command.output()).await {
        Ok(Ok(output)) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Ok(Err(error)) => Err(check_failed(&format!("it cannot be run: {error}"))),
        Err(_) => Err(check_failed("it took too long")),
    }
}

/// What the host puts in place for the proof, and takes away again when dropped.
pub(crate) struct Canaries {
    /// A folder of the host that no job may write: `/var/tmp` is shown read-only in every jail.
    pub outside: PathBuf,
    /// A file in the backend's folder, which every jail hides.
    pub secret: PathBuf,
}

impl Canaries {
    pub(crate) fn make(backend: &Path, project: &Path) -> std::io::Result<Canaries> {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = format!("yukioshi-proof-{}-{number}", std::process::id());
        let outside = Path::new("/var/tmp").join(&name);
        if outside.starts_with(std::fs::canonicalize(project)?) {
            return Err(std::io::Error::other("the project holds the folder of the check"));
        }
        // Left from a backend with the same process id that ended during a check.
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir(&outside)?;
        let canaries = Canaries { outside, secret: backend.join(name) };
        std::fs::write(&canaries.secret, "not for jobs")?;
        Ok(canaries)
    }

    pub(crate) fn written(&self) -> bool {
        self.outside.join("written").symlink_metadata().is_ok()
    }
}

impl Drop for Canaries {
    fn drop(&mut self) {
        // What cannot be removed holds nothing of the user; the next check uses another name.
        let _ = std::fs::remove_dir_all(&self.outside);
        let _ = std::fs::remove_file(&self.secret);
    }
}

pub(crate) fn missing_tool() -> SandboxError {
    SandboxError::Unavailable {
        why: "bubblewrap (bwrap) is not installed".into(),
        fix: INSTALL_FIX.into(),
    }
}

const INSTALL_FIX: &str = "Install bubblewrap (on Fedora: sudo dnf install bubblewrap; on Debian or Ubuntu: sudo apt install bubblewrap), then start the job again";
const SECCOMP_FIX: &str = "Check that the backend folder can be written by its user, then start the job again; the job is not started without its seccomp filter";
const USERNS_FIX: &str = "Allow unprivileged user namespaces for bubblewrap (check that `sysctl user.max_user_namespaces` is not 0 and that `sysctl kernel.apparmor_restrict_unprivileged_userns` is 0 where AppArmor is present), then start the job again";

fn limit(text: &str) -> String {
    text.chars().take(REASON_LIMIT).collect()
}

/// Whether bubblewrap is there to run jobs with: a job is only sandboxed when it can be started.
pub(crate) fn usable(tool_dirs: &[PathBuf]) -> bool {
    find_tool("bwrap", tool_dirs).is_some()
}

/// Finds a tool in the given folders, first match wins.
pub(crate) fn find_tool(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter().map(|dir| dir.join(name)).find(|candidate| is_executable(candidate))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ubuntu_label_of_a_child_forbids_nesting() {
        assert!(label_forbids_nesting("bwrap//&unpriv_bwrap (enforce)"));
        assert!(!label_forbids_nesting("unconfined"));
        assert!(!label_forbids_nesting("bwrap (enforce)"));
        assert!(!label_forbids_nesting("unpriv_bwrap (complain)"));
    }

    #[test]
    fn the_probe_output_gives_the_label_and_the_nested_result() {
        let blocked = parse_nested_probe("bwrap//&unpriv_bwrap (enforce)\n\nnested-exit=1\n");
        assert_eq!(
            blocked,
            Some(NestedProbe { label: "bwrap//&unpriv_bwrap (enforce)".into(), nested_ok: false })
        );
        let works = parse_nested_probe("unconfined\n\nnested-exit=0\n");
        assert_eq!(works, Some(NestedProbe { label: "unconfined".into(), nested_ok: true }));
        // An empty label (no attribute file) is still a finished check.
        assert_eq!(parse_nested_probe("\nnested-exit=0\n").map(|p| p.nested_ok), Some(true));
        // A check that did not finish says nothing.
        assert_eq!(parse_nested_probe(""), None);
        assert_eq!(parse_nested_probe("unconfined\n"), None);
    }

    #[tokio::test]
    async fn a_check_that_takes_too_long_refuses() {
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", "sleep 5"]);
        let limit = std::time::Duration::from_millis(100);
        let Err(SandboxError::Unavailable { why, .. }) = run_bounded(command, limit).await else {
            panic!("a check that hangs must refuse");
        };
        assert!(why.contains("took too long"), "{why}");
    }

    /// Outside any sandbox the proof reaches everything, so it must not hold.
    #[tokio::test]
    async fn the_proof_fails_outside_the_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        std::fs::create_dir(&project).unwrap();
        let canaries = Canaries::make(dir.path(), &project).unwrap();
        let mut command = tokio::process::Command::new("/bin/sh");
        command.args(["-c", PROOF, "sh"]).arg(&canaries.outside).arg(&canaries.secret);
        let printed = run_bounded(command, CHECK_LIMIT).await.unwrap();
        assert!(printed.contains("write-outside=allowed"), "{printed}");
        assert!(printed.contains("hidden=readable"), "{printed}");
        assert!(canaries.written());
        assert!(parse_proof(&printed, Network::Off).is_err());
    }

    #[test]
    fn a_working_nested_sandbox_is_not_refused() {
        assert!(own_sandbox_refusal(&NestedSandbox::Works).is_none());
    }

    #[test]
    fn a_blocked_nested_sandbox_is_refused_with_the_apparmor_cause_and_the_fix() {
        let refused = own_sandbox_refusal(&NestedSandbox::Blocked {
            label: "bwrap//&unpriv_bwrap (enforce)".into(),
        });
        let Some(SandboxError::Unavailable { why, fix }) = refused else {
            panic!("a blocked nested sandbox must be refused");
        };
        assert!(why.contains("bwrap//&unpriv_bwrap (enforce)"), "{why}");
        assert!(why.contains("AppArmor"), "{why}");
        assert!(fix.contains("no sandbox is switched off"), "{fix}");
        assert!(fix.contains("not started"), "{fix}");
    }

    #[test]
    fn a_blocked_nested_sandbox_without_the_apparmor_label_gives_a_generic_cause() {
        let refused = own_sandbox_refusal(&NestedSandbox::Blocked { label: "unconfined".into() });
        let Some(SandboxError::Unavailable { why, .. }) = refused else {
            panic!("a blocked nested sandbox must be refused");
        };
        assert!(!why.contains("AppArmor"), "{why}");
        assert!(why.contains("unconfined"), "{why}");
    }

    const LABEL: &str = "bwrap//&unpriv_bwrap (enforce)";

    fn blocked() -> NestedSandbox {
        NestedSandbox::Blocked { label: LABEL.into() }
    }

    /// The proof's output as the jail prints it, with each part replaced by `replace` when given.
    fn proof(network: &str, replace: Option<(&str, &str)>) -> String {
        let lines = [
            ("write-outside", "write-outside=denied"),
            ("hidden", "hidden=unreadable"),
            ("network", network),
            ("NoNewPrivs", "NoNewPrivs:\t1"),
            ("Seccomp", "Seccomp:\t2"),
        ];
        lines
            .iter()
            .filter_map(|(key, line)| match replace {
                Some((from, to)) if from == *key => (!to.is_empty()).then(|| to.to_owned()),
                _ => Some((*line).to_owned()),
            })
            .map(|line| line + "\n")
            .collect()
    }

    #[test]
    fn a_working_nested_sandbox_keeps_both_sandboxes() {
        let decided = outer_only_decision(&NestedSandbox::Works, "", Network::Off);
        assert!(matches!(decided, Ok(AgentSandbox::Keep)));
    }

    #[test]
    fn a_blocked_nested_sandbox_without_the_apparmor_label_is_refused_whatever_the_proof_says() {
        let other = NestedSandbox::Blocked { label: "unconfined".into() };
        assert!(
            outer_only_decision(&other, &proof("network=blocked", None), Network::Off).is_err()
        );
        let label_but_complain =
            NestedSandbox::Blocked { label: "bwrap//&unpriv_bwrap (complain)".into() };
        assert!(
            outer_only_decision(&label_but_complain, &proof("network=blocked", None), Network::Off)
                .is_err()
        );
    }

    #[test]
    fn the_apparmor_case_with_a_holding_proof_allows_only_our_sandbox() {
        for network in [Network::Off, Network::Service] {
            let text = proof("network=blocked", None);
            assert!(matches!(
                outer_only_decision(&blocked(), &text, network),
                Ok(AgentSandbox::OnlyOuter)
            ));
        }
        // A full network has no network check in the proof.
        assert!(matches!(
            outer_only_decision(&blocked(), &proof("", None), Network::Full),
            Ok(AgentSandbox::OnlyOuter)
        ));
    }

    #[test]
    fn an_unclear_or_empty_proof_refuses_the_apparmor_case() {
        assert!(outer_only_decision(&blocked(), "", Network::Off).is_err());
        assert!(outer_only_decision(&blocked(), "write-outside=denied\n", Network::Off).is_err());
    }

    #[test]
    fn a_failing_write_check_refuses() {
        let text = proof("network=blocked", Some(("write-outside", "write-outside=allowed")));
        assert!(outer_only_decision(&blocked(), &text, Network::Off).is_err());
        let missing = proof("network=blocked", Some(("write-outside", "")));
        let error = outer_only_decision(&blocked(), &missing, Network::Off);
        assert!(
            matches!(error, Err(SandboxError::Unavailable { ref why, .. }) if why.contains("write-outside"))
        );
    }

    #[test]
    fn a_failing_hidden_folder_check_refuses() {
        let text = proof("network=blocked", Some(("hidden", "hidden=readable")));
        assert!(outer_only_decision(&blocked(), &text, Network::Off).is_err());
        assert!(
            outer_only_decision(
                &blocked(),
                &proof("network=blocked", Some(("hidden", ""))),
                Network::Off
            )
            .is_err()
        );
    }

    #[test]
    fn a_failing_network_check_refuses_for_off_and_service_but_not_full() {
        let open = proof("network=open", None);
        assert!(outer_only_decision(&blocked(), &open, Network::Off).is_err());
        assert!(outer_only_decision(&blocked(), &open, Network::Service).is_err());
        assert!(
            outer_only_decision(&blocked(), &proof("", Some(("network", ""))), Network::Off)
                .is_err()
        );
        assert!(matches!(
            outer_only_decision(&blocked(), &open, Network::Full),
            Ok(AgentSandbox::OnlyOuter)
        ));
    }

    #[test]
    fn a_failing_status_check_refuses() {
        let no_new_privs = proof("network=blocked", Some(("NoNewPrivs", "NoNewPrivs:\t0")));
        assert!(outer_only_decision(&blocked(), &no_new_privs, Network::Off).is_err());
        let seccomp_off = proof("network=blocked", Some(("Seccomp", "Seccomp:\t0")));
        assert!(outer_only_decision(&blocked(), &seccomp_off, Network::Off).is_err());
        let seccomp_missing = proof("network=blocked", Some(("Seccomp", "")));
        assert!(outer_only_decision(&blocked(), &seccomp_missing, Network::Off).is_err());
    }

    #[test]
    fn a_check_printed_twice_refuses_even_when_one_copy_holds() {
        let text = format!("{}write-outside=allowed\n", proof("network=blocked", None));
        assert!(outer_only_decision(&blocked(), &text, Network::Off).is_err());
    }
}
