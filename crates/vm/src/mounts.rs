//! The folders a container sees. Only the project, the agent's own folders and the job's
//! endpoint are mounted; everything else of the computer is absent. A folder the job may change
//! is writable; a file that would run outside the sandbox later stays read-only.

use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::error::VmError;

/// One folder or file mounted into the container at the same path it has on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub path: PathBuf,
    pub writable: bool,
}

/// A folder or file of an agent's own state, and what the agent may change in it. The connector
/// builds these from the sandbox's rules for each agent, so the VM and the sandbox agree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateRule {
    pub path: PathBuf,
    pub writable: bool,
    /// Names inside the folder that stay read-only even when the folder is writable.
    pub except: Vec<String>,
}

/// Mounts that must never reach the container, whatever the project says. A mount of a parent
/// of one of these is refused too, since it would show the one.
const DENIED_TREES: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/etc",
    "/boot",
    "/root",
    "/var/run",
    "/run/user",
    "/run/podman",
    "/var/lib/docker",
    "/var/lib/containers",
];

/// Too wide to mount: they hold every user's files.
const DENIED_EXACT: &[&str] = &["/", "/home", "/Users", "/mnt", "/media"];

/// Where a job's sign-in volume is mounted. A bind mount may not be this place, lie in it or
/// hold it, so nothing is laid over the volume or shows a folder of the computer through it.
pub const SIGNIN_TARGET: &str = "/yukioshi/signin";

/// Folder names of secret stores. Refused anywhere in a path.
const SECRET_NAMES: &[&str] =
    &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".password-store"];

/// The one socket a container may get: the relay socket of its own job, inside the job's endpoint
/// folder. Every other socket is refused, including the engine's.
pub const RELAY_SOCKET_NAME: &str = "relay.sock";

/// Refuses every mount that would let the container reach the host's engine, its sockets, the
/// system or secrets. The only socket allowed is `relay_socket`, the job's relay, mounted writable.
pub fn validate_mounts(mounts: &[Mount], relay_socket: Option<&Path>) -> Result<(), VmError> {
    for mount in mounts {
        let path = &mount.path;
        let text = path.to_string_lossy();
        if !path.is_absolute() {
            return Err(VmError::Refused(format!("the mount {text} is not an absolute path")));
        }
        if text.contains([',', '\n', '\0']) {
            return Err(VmError::Refused(format!(
                "the path {text} has a comma or a line break and cannot be mounted"
            )));
        }
        if DENIED_EXACT.iter().any(|exact| path == Path::new(exact)) {
            return Err(VmError::Refused(format!(
                "{text} is too wide to mount; mount a folder inside it"
            )));
        }
        if DENIED_TREES
            .iter()
            .any(|tree| path.starts_with(tree) || Path::new(tree).starts_with(path))
        {
            return Err(VmError::Refused(format!(
                "{text} is a system folder or holds the engine's sockets; it is never mounted"
            )));
        }
        let is_socket =
            path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".sock"));
        if is_socket {
            let own_relay = relay_socket == Some(path.as_path())
                && path.file_name().is_some_and(|name| name == RELAY_SOCKET_NAME)
                && mount.writable;
            if !own_relay {
                return Err(VmError::Refused(format!(
                    "{text} is a socket; only the job's own relay socket may be mounted"
                )));
            }
        }
        if is_secret_store(path) {
            return Err(VmError::Refused(format!("{text} is a secret store; it is never mounted")));
        }
        // A bind mount of the sign-in place would lay a folder over the volume (or hide it).
        let signin = Path::new(SIGNIN_TARGET);
        if path.starts_with(signin) || signin.starts_with(path) {
            return Err(VmError::Refused(format!(
                "{text} is the place of the sign-in volume; a folder is never mounted there"
            )));
        }
        // The engine keeps the volumes' data in these folders: a bind mount of one would reach
        // a sign-in through the back door.
        if is_engine_storage(path) {
            return Err(VmError::Refused(format!(
                "{text} is the engine's storage of volumes; it is never mounted"
            )));
        }
    }
    Ok(())
}

/// Whether a path is, or is inside, the engine's storage of volumes (rootless Podman and Docker
/// keep them under a user's home, rootful ones under `/var/lib`). Also refused when the walk of a
/// folder meets it.
fn is_engine_storage(path: &Path) -> bool {
    let names: Vec<String> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    names.windows(2).any(|pair| {
        matches!(
            (pair[0].as_str(), pair[1].as_str()),
            ("share", "containers")
                | ("share", "docker")
                | ("containers", "storage")
                | ("docker", "volumes")
        )
    })
}

/// Refuses a mount that holds a folder of YukiOshi's local server, or lies in one: the server's
/// password is there. A folder that does not exist yet counts too, since it can be made later.
pub fn refuse_server_folders(mounts: &[Mount], folders: &[PathBuf]) -> Result<(), VmError> {
    for folder in folders {
        let real = real_place(folder);
        for mount in mounts {
            let path = &mount.path;
            if [folder, &real].iter().any(|at| at.starts_with(path) || path.starts_with(at)) {
                return Err(VmError::Refused(format!(
                    "the mount {} would show the folder {} of YukiOshi's local server; it is never mounted",
                    path.display(),
                    folder.display()
                )));
            }
        }
    }
    Ok(())
}

/// The path with the links of its existing part followed.
fn real_place(path: &Path) -> PathBuf {
    let existing = path.ancestors().find_map(|at| {
        let real = std::fs::canonicalize(at).ok()?;
        Some(real.join(path.strip_prefix(at).ok()?))
    });
    existing.unwrap_or_else(|| path.to_path_buf())
}

/// Whether a path is, or is inside, a secret store of the computer. The names are the same as the
/// sandbox's: a folder of keys, a cloud or forge sign-in, a password manager.
fn is_secret_store(path: &Path) -> bool {
    let text = path.to_string_lossy();
    path.components().any(|part| match part {
        Component::Normal(name) => SECRET_NAMES.iter().any(|secret| name == *secret),
        _ => false,
    }) || text.contains("/.config/gcloud")
        || text.contains("/.config/gh")
        || text.contains("/.config/op")
}

#[cfg(unix)]
fn is_socket(kind: &std::fs::FileType) -> bool {
    std::os::unix::fs::FileTypeExt::is_socket(kind)
}

/// Windows has no socket files of this kind; the relay runs on Unix only.
#[cfg(not(unix))]
fn is_socket(_kind: &std::fs::FileType) -> bool {
    false
}

/// The most entries one folder walk looks at before the job is refused.
pub const WALK_MAX_ENTRIES: usize = 200_000;
/// The most time one folder walk may take before the job is refused.
pub const WALK_MAX_TIME: Duration = Duration::from_secs(10);

/// How far one walk may go. A walk that reaches a limit refuses the job; it never skips entries.
struct Budget {
    entries: usize,
    max_entries: usize,
    deadline: Instant,
    max_time: Duration,
}

/// Walks a mounted folder and refuses it when anything in it is a socket (other than
/// `allowed_socket`, the job's own relay) or a secret store. A link is not followed: a link inside
/// the folder points to a path the container does not have, and a link to a folder is checked as
/// the folder it names when that folder is mounted. Refuses a folder that cannot be read, and a
/// folder whose walk reaches `WALK_MAX_ENTRIES` entries or `WALK_MAX_TIME` time.
pub fn check_tree(root: &Path, allowed_socket: Option<&Path>) -> Result<(), VmError> {
    let mut budget = Budget {
        entries: 0,
        max_entries: WALK_MAX_ENTRIES,
        deadline: Instant::now() + WALK_MAX_TIME,
        max_time: WALK_MAX_TIME,
    };
    walk(root, allowed_socket, &mut budget)
}

fn walk(root: &Path, allowed_socket: Option<&Path>, budget: &mut Budget) -> Result<(), VmError> {
    let entries = std::fs::read_dir(root)
        .map_err(|error| VmError::Refused(format!("{} cannot be read: {error}", root.display())))?;
    for entry in entries {
        budget.entries += 1;
        if budget.entries > budget.max_entries {
            return Err(VmError::Refused(format!(
                "the folder {} has more than {} entries (the limit of the folder check); the job is refused, nothing is skipped",
                root.display(),
                budget.max_entries
            )));
        }
        if Instant::now() > budget.deadline {
            return Err(VmError::Refused(format!(
                "checking the folder {} took longer than {} s (the time limit of the folder check); the job is refused, nothing is skipped",
                root.display(),
                budget.max_time.as_secs()
            )));
        }
        let entry = entry.map_err(|error| {
            VmError::Refused(format!("{} cannot be read: {error}", root.display()))
        })?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| {
            VmError::Refused(format!("{} cannot be read: {error}", path.display()))
        })?;
        if is_secret_store(&path) {
            return Err(VmError::Refused(format!(
                "{} is inside {} and is a secret store; the folder is never mounted",
                path.display(),
                root.display()
            )));
        }
        if is_engine_storage(&path) {
            return Err(VmError::Refused(format!(
                "{} is inside {} and is the engine's storage of volumes; the folder is never mounted",
                path.display(),
                root.display()
            )));
        }
        if kind.is_symlink() {
            continue;
        }
        if is_socket(&kind) {
            if allowed_socket != Some(path.as_path()) {
                return Err(VmError::Refused(format!(
                    "{} is a socket inside {}; a folder with a socket is never mounted",
                    path.display(),
                    root.display()
                )));
            }
        } else if kind.is_dir() {
            walk(&path, allowed_socket, budget)?;
        }
    }
    Ok(())
}

/// The mounts for an agent's own state. A folder that does not exist yet is skipped; the
/// connector creates the folders that the sandbox creates.
pub fn state_mounts(rules: &[StateRule], exists: impl Fn(&Path) -> bool) -> Vec<Mount> {
    let mut mounts = Vec::new();
    for rule in rules {
        if !exists(&rule.path) {
            continue;
        }
        mounts.push(Mount { path: rule.path.clone(), writable: rule.writable });
        if rule.writable {
            for name in &rule.except {
                let inner = rule.path.join(name);
                if exists(&inner) {
                    mounts.push(Mount { path: inner, writable: false });
                }
            }
        }
    }
    mounts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writable(path: &str) -> Mount {
        Mount { path: PathBuf::from(path), writable: true }
    }

    // POSIX paths: a Windows path is not a mount of the Linux container, so this runs on unix only.
    #[cfg(unix)]
    #[test]
    fn project_and_state_folders_are_accepted() {
        let mounts = [writable("/home/ana/projects/app"), writable("/home/ana/.claude/projects")];
        assert!(validate_mounts(&mounts, None).is_ok());
        assert!(validate_mounts(&[writable("/var/tmp/job-1")], None).is_ok());
    }

    #[test]
    fn engine_sockets_and_system_folders_are_refused() {
        for path in [
            "/",
            "/home",
            "/run",
            "/var",
            "/var/run/docker.sock",
            "/run/user/1000/podman/podman.sock",
            "/run/user/1000",
            "/var/run",
            "/etc",
            "/proc",
            "/home/ana/app/docker.sock",
        ] {
            assert!(validate_mounts(&[writable(path)], None).is_err(), "{path} must be refused");
        }
    }

    // POSIX paths: a Windows path is not a mount of the Linux container, so this runs on unix only.
    #[cfg(unix)]
    #[test]
    fn only_the_jobs_own_relay_socket_may_be_mounted() {
        let relay = Path::new("/var/tmp/yukioshi-job/relay.sock");
        let own = Mount { path: relay.into(), writable: true };
        assert!(validate_mounts(std::slice::from_ref(&own), Some(relay)).is_ok());
        // Declared as the relay, the engine's socket and other sockets still stay out.
        for path in ["/var/tmp/yukioshi-job/other.sock", "/var/run/docker.sock"] {
            let mount = Mount { path: path.into(), writable: true };
            assert!(
                validate_mounts(&[mount], Some(path.as_ref())).is_err(),
                "{path} must be refused"
            );
        }
        // Without a declared relay, no socket at all; a read-only relay mount is refused too.
        assert!(validate_mounts(std::slice::from_ref(&own), None).is_err());
        let read_only = Mount { path: relay.into(), writable: false };
        assert!(validate_mounts(&[read_only], Some(relay)).is_err());
    }

    #[test]
    fn secret_stores_and_odd_paths_are_refused() {
        for path in [
            "/home/ana/.ssh",
            "/home/ana/.ssh/keys",
            "/home/ana/.config/gcloud",
            "/home/ana/a,b",
            "relative/path",
        ] {
            assert!(validate_mounts(&[writable(path)], None).is_err(), "{path} must be refused");
        }
    }

    #[test]
    fn state_rules_make_listed_names_read_only_inside_writable_folders() {
        let rules = [
            StateRule {
                path: "/h/.claude".into(),
                writable: true,
                except: vec!["hooks".into(), "gone".into()],
            },
            StateRule { path: "/h/.claude.json".into(), writable: false, except: vec![] },
            StateRule { path: "/h/missing".into(), writable: true, except: vec![] },
        ];
        let exists = |path: &Path| !path.ends_with("gone") && !path.ends_with("missing");
        let mounts = state_mounts(&rules, exists);
        assert_eq!(
            mounts,
            vec![
                Mount { path: "/h/.claude".into(), writable: true },
                Mount { path: "/h/.claude/hooks".into(), writable: false },
                Mount { path: "/h/.claude.json".into(), writable: false },
            ]
        );
    }

    /// A folder with `count` files in it, under a name unique to this test run.
    fn folder_with(name: &str, count: usize) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("yukioshi-walk-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for index in 0..count {
            std::fs::write(root.join(format!("file-{index}")), b"").unwrap();
        }
        root
    }

    fn budget(max_entries: usize, deadline: Instant) -> Budget {
        Budget { entries: 0, max_entries, deadline, max_time: Duration::from_secs(10) }
    }

    #[test]
    fn a_folder_walk_over_the_entry_limit_refuses_and_names_the_limit() {
        let root = folder_with("entries", 5);
        let far = Instant::now() + Duration::from_secs(60);
        assert!(walk(&root, None, &mut budget(10, far)).is_ok(), "under the limit passes");
        let error = walk(&root, None, &mut budget(3, far)).unwrap_err().to_string();
        assert!(error.contains("more than 3 entries"), "names the limit: {error}");
        assert!(error.contains("nothing is skipped"), "says it is not skipped: {error}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_folder_walk_over_the_time_limit_refuses_and_names_the_limit() {
        let root = folder_with("time", 2);
        let past = Instant::now() - Duration::from_secs(1);
        let error = walk(&root, None, &mut budget(100, past)).unwrap_err().to_string();
        assert!(error.contains("longer than 10 s"), "names the time limit: {error}");
        let _ = std::fs::remove_dir_all(&root);
    }
}
