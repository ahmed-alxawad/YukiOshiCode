//! The short engine commands this crate sends: look, list, stop, remove. Each returns the list
//! of arguments only; nothing here runs a program. The job's own `run` line is in `run.rs`.

use std::time::Duration;

use crate::engine::{EngineKind, INFO_FORMAT_DOCKER, INFO_FORMAT_PODMAN};

/// Every container this crate starts has this name prefix. The name also carries the backend's
/// id, so that a later start can tell which leftovers belong to a backend that has died.
pub const NAME_PREFIX: &str = "yukioshi-agent-";

/// The label every container of this crate carries, so that listing finds ours and no other.
pub const LABEL: &str = "yukioshi.managed=agent";

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// `info` with the format of the engine kind; exits with success only when the engine answers.
pub fn info_args(kind: EngineKind) -> Vec<String> {
    let format = match kind {
        EngineKind::Docker => INFO_FORMAT_DOCKER,
        EngineKind::Podman => INFO_FORMAT_PODMAN,
    };
    words(&["info", "--format", format])
}

/// Succeeds only when the image is on this computer. Never pulls.
pub fn image_present_args(image: &str) -> Vec<String> {
    words(&["image", "inspect", "--format", "{{.Id}}", image])
}

/// The names of the containers this crate made where `host` says (see `host_label`), one per line,
/// still present or stopped. Containers of another computer or process id space are not listed: one
/// without the label, from a build before it, is left too, as nothing says whose it is. One filter
/// only, since engines differ in how they combine several.
pub fn list_ours_args(host: &str) -> Vec<String> {
    words(&["ps", "--all", "--filter", &format!("label={host}"), "--format", "{{.Names}}"])
}

/// Stops a container of ours and gives it `grace` to end first.
pub fn stop_args(name: &str, grace: Duration) -> Vec<String> {
    let seconds = grace.as_secs().max(1).to_string();
    vec!["stop".into(), "--time".into(), seconds, name.into()]
}

/// Removes a container of ours, running or not. Used after an end and after a crash.
pub fn remove_args(name: &str) -> Vec<String> {
    words(&["rm", "--force", name])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_uses_the_format_of_each_engine() {
        assert_eq!(info_args(EngineKind::Podman)[2], INFO_FORMAT_PODMAN);
        assert_eq!(info_args(EngineKind::Docker)[2], INFO_FORMAT_DOCKER);
    }

    #[test]
    fn stop_gives_at_least_one_second() {
        assert_eq!(
            stop_args("yukioshi-agent-1-1-1", Duration::from_millis(200)),
            ["stop", "--time", "1", "yukioshi-agent-1-1-1"]
        );
        assert_eq!(stop_args("n", Duration::from_secs(10))[2], "10");
    }

    #[test]
    fn listing_filters_on_the_label_of_this_computer() {
        let args = list_ours_args("yukioshi.host=ab");
        assert!(args.contains(&"label=yukioshi.host=ab".to_owned()));
        assert!(args.iter().all(|arg| !arg.contains("all=") && arg != "--all-namespaces"));
    }

    #[test]
    fn image_check_never_pulls() {
        let args = image_present_args("redis:7");
        assert_eq!(args[..2], ["image".to_owned(), "inspect".to_owned()]);
        assert!(!args.iter().any(|arg| arg == "pull"));
    }
}

/// Creates the user-defined network of one job. Rootless engines do this without administrator
/// rights. The network gets no firewall rule: see `STRENGTH_NOTE` for what it does and does not stop.
pub fn network_create_args(name: &str) -> Vec<String> {
    words(&["network", "create", name])
}

/// Removes a job's network after the job ends.
pub fn network_remove_args(name: &str) -> Vec<String> {
    words(&["network", "rm", "--force", name])
}

/// Command lines of `sbx`, the Docker Sandboxes CLI. The flags are the documented local ones of
/// the CLI reference; the mount behaviour of `sbx run` is not confirmed on this computer, so no
/// job is started through it yet (see the report).
pub mod sbx {
    use std::path::Path;

    pub fn list_args() -> Vec<String> {
        words(&["ls", "--json"])
    }

    pub fn remove_args(name: &str) -> Vec<String> {
        words(&["rm", "--force", name])
    }

    /// The detached run of a named sandbox with memory and CPU limits, for the planned start.
    pub fn run_args(name: &str, memory_mb: u64, cpus: u32, workspace: &Path) -> Vec<String> {
        vec![
            "run".into(),
            "--detach".into(),
            format!("--name={name}"),
            format!("--memory={memory_mb}m"),
            format!("--cpus={cpus}"),
            workspace.display().to_string(),
        ]
    }

    fn words(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }
}
