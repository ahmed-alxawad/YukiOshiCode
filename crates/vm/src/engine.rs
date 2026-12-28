//! What the computer offers for the VM. The `parse_*` functions read text the tools print, so
//! they can be tested with fixed text. They run nothing.

use std::path::PathBuf;

/// The container engines the VM can use. Docker Desktop counts as Docker; it runs containers in
/// its own Linux virtual machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineKind {
    Docker,
    Podman,
}

impl EngineKind {
    pub fn program_name(self) -> &'static str {
        match self {
            EngineKind::Docker => "docker",
            EngineKind::Podman => "podman",
        }
    }
}

/// One engine found on the computer, and whether it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineStatus {
    pub kind: EngineKind,
    pub program: PathBuf,
    pub version: Option<String>,
    /// The engine answers now (the daemon runs, or Podman is usable).
    pub running: bool,
    /// The engine runs without administrator rights.
    pub rootless: bool,
    pub desktop: bool,
}

/// Whether KVM, the Linux virtualisation interface, can be used. Containers do not need it; a
/// virtual machine with its own kernel does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kvm {
    #[default]
    Absent,
    Denied,
    Usable,
}

/// Everything the detection found. Empty fields mean "not found", never "no".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Detection {
    pub engines: Vec<EngineStatus>,
    /// `krun`, the libkrun runtime that Podman uses for a real virtual machine.
    pub krun: Option<PathBuf>,
    /// `sbx`, the Docker Sandboxes command. Found, but not used by this crate yet.
    pub sbx: Option<PathBuf>,
    pub sbx_version: Option<String>,
    pub kvm: Kvm,
    /// The `ID=` of /etc/os-release, such as `fedora`.
    pub distro_id: Option<String>,
}

/// What an engine reports about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub version: String,
    pub rootless: bool,
    pub desktop: bool,
}

/// The format string of `info`. Both engines print three fields separated by `|`: the version,
/// the security options (Docker) or rootless flag (Podman), and the operating system.
pub const INFO_FORMAT_DOCKER: &str = "{{.ServerVersion}}|{{.SecurityOptions}}|{{.OperatingSystem}}";
pub const INFO_FORMAT_PODMAN: &str =
    "{{.Version.Version}}|{{.Host.Security.Rootless}}|{{.Host.Distribution.Distribution}}";

/// Reads the output of `docker info` with [`INFO_FORMAT_DOCKER`]. Docker runs rootless when its
/// security options name it. An empty version means the daemon did not answer.
pub fn parse_docker_info(output: &str) -> Option<Facts> {
    let fields: Vec<&str> = output.trim().split('|').collect();
    match fields.as_slice() {
        [version, security, os] if !version.trim().is_empty() => Some(Facts {
            version: version.trim().to_owned(),
            rootless: security.contains("name=rootless"),
            desktop: os.contains("Docker Desktop"),
        }),
        _ => None,
    }
}

/// Reads the output of `podman info` with [`INFO_FORMAT_PODMAN`].
pub fn parse_podman_info(output: &str) -> Option<Facts> {
    let fields: Vec<&str> = output.trim().split('|').collect();
    match fields.as_slice() {
        [version, rootless, _] if !version.trim().is_empty() => Some(Facts {
            version: version.trim().to_owned(),
            rootless: rootless.trim() == "true",
            desktop: false,
        }),
        _ => None,
    }
}

/// The first line of `sbx version`, trimmed. Its wording is not documented, so the line is kept
/// as printed.
pub fn parse_sbx_version(output: &str) -> Option<String> {
    output.lines().map(str::trim).find(|line| !line.is_empty()).map(str::to_owned)
}

/// The `ID=` value of /etc/os-release.
pub fn parse_os_release_id(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("ID="))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .filter(|value| !value.is_empty())
}

pub fn kvm_state(exists: bool, writable: bool) -> Kvm {
    match (exists, writable) {
        (false, _) => Kvm::Absent,
        (true, false) => Kvm::Denied,
        (true, true) => Kvm::Usable,
    }
}

impl Detection {
    /// Whether a real virtual machine (libkrun through Podman) can be used now.
    pub fn real_vm_ready(&self) -> bool {
        self.krun.is_some()
            && self.kvm == Kvm::Usable
            && self.engines.iter().any(|engine| engine.running && engine.kind == EngineKind::Podman)
    }

    /// The engine the VM would use: the first running one, with rootless engines ranked first.
    pub fn usable_engine(&self) -> Option<&EngineStatus> {
        self.engines.iter().filter(|engine| engine.running).min_by_key(|engine| !engine.rootless)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docker_rootful_is_not_rootless() {
        let facts = parse_docker_info(
            "29.10.2|[name=seccomp,profile=builtin name=cgroupns]|Fedora Linux 45",
        )
        .unwrap();
        assert_eq!(facts.version, "29.10.2");
        assert!(!facts.rootless);
        assert!(!facts.desktop);
    }

    #[test]
    fn docker_rootless_and_desktop_are_read() {
        let facts = parse_docker_info("29.0|[name=rootless name=seccomp]|Docker Desktop").unwrap();
        assert!(facts.rootless);
        assert!(facts.desktop);
    }

    #[test]
    fn docker_without_daemon_is_not_running() {
        assert_eq!(parse_docker_info(""), None);
        assert_eq!(parse_docker_info("|[]|Fedora"), None);
    }

    #[test]
    fn podman_rootless_flag_is_read() {
        let facts = parse_podman_info("6.2.1|true|fedora").unwrap();
        assert!(facts.rootless);
        assert!(!parse_podman_info("6.2.1|false|fedora").unwrap().rootless);
        assert_eq!(parse_podman_info("garbage"), None);
    }

    #[test]
    fn kvm_states_are_told_apart() {
        assert_eq!(kvm_state(false, false), Kvm::Absent);
        assert_eq!(kvm_state(true, false), Kvm::Denied);
        assert_eq!(kvm_state(true, true), Kvm::Usable);
    }

    #[test]
    fn os_release_id_is_read_without_quotes() {
        assert_eq!(parse_os_release_id("NAME=x\nID=fedora\n").as_deref(), Some("fedora"));
        assert_eq!(parse_os_release_id("ID=\"ubuntu\"\n").as_deref(), Some("ubuntu"));
        assert_eq!(parse_os_release_id("NAME=x\n"), None);
    }

    #[test]
    fn usable_engine_prefers_running_rootless() {
        let engine = |kind, running, rootless| EngineStatus {
            kind,
            program: PathBuf::from("/usr/bin/x"),
            version: None,
            running,
            rootless,
            desktop: false,
        };
        let detection = Detection {
            engines: vec![
                engine(EngineKind::Docker, true, false),
                engine(EngineKind::Podman, true, true),
                engine(EngineKind::Docker, false, true),
            ],
            ..Detection::default()
        };
        let chosen = detection.usable_engine().unwrap();
        assert_eq!(chosen.kind, EngineKind::Podman);
        assert!(Detection::default().usable_engine().is_none());
    }
}
