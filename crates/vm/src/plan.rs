//! The steps that would make the VM usable, as data. The program shows each step and runs one
//! only when the user confirms it. This crate never runs a step itself, so nothing is installed
//! or downloaded without that confirmation.

use crate::engine::Detection;
use crate::error::VmError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub title: String,
    /// The command as a list of words, never a shell line. Empty for a step the user does by hand.
    pub argv: Vec<String>,
    pub needs_admin: bool,
    /// The step downloads software or an image.
    pub downloads: bool,
    pub note: String,
}

impl Step {
    /// The command of the step, only when the user confirmed this very step.
    pub fn confirmed_argv(&self, confirmed: bool) -> Result<&[String], VmError> {
        if !confirmed {
            return Err(VmError::Refused(format!("the user has not confirmed: {}", self.title)));
        }
        if self.argv.is_empty() {
            return Err(VmError::Refused(format!("{} is done by hand", self.title)));
        }
        Ok(&self.argv)
    }
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// Steps for a real virtual machine (libkrun through Podman's `krun` runtime). Empty when it is
/// ready. Package names are the Fedora ones and are not verified on this computer.
pub fn plan_real_vm(detection: &Detection) -> Vec<Step> {
    let mut steps = Vec::new();
    if detection.krun.is_none() {
        steps.push(Step {
            title: "Install the libkrun runtime for Podman (crun-krun)".into(),
            argv: match detection.distro_id.as_deref() {
                Some("fedora") => words(&["sudo", "dnf", "install", "crun-krun"]),
                _ => Vec::new(),
            },
            needs_admin: true,
            downloads: true,
            note: "Gives Podman the `krun` runtime. The job then runs in a virtual machine with its own kernel.".into(),
        });
    }
    if detection.kvm != crate::engine::Kvm::Usable {
        steps.push(Step {
            title: "Give this user access to KVM".into(),
            argv: Vec::new(),
            needs_admin: true,
            downloads: false,
            note: "Needs /dev/kvm to be writable by the user (the kvm group). Done by hand; log out and back in afterwards.".into(),
        });
    }
    steps
}

/// The step that asks the user to accept what a job's network can reach. No firewall rule can be
/// set without administrator rights, so private, loopback and cloud-metadata addresses may be reachable.
pub fn plan_network_reach() -> Step {
    Step {
        title: "Accept that jobs with network access can reach private addresses".into(),
        argv: Vec::new(),
        needs_admin: false,
        downloads: false,
        note: "A job gets its own network. Private ranges, loopback of the computer and cloud metadata addresses are not blocked without administrator rights. The user decides.".into(),
    }
}

/// The steps that are missing for the VM to run jobs with `image`. `image_present` comes from a
/// read-only check made by the caller.
pub fn plan(detection: &Detection, image: &str, image_present: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    let usable = detection.usable_engine();

    if usable.is_none() {
        let podman_installed =
            detection.engines.iter().any(|e| e.kind == crate::engine::EngineKind::Podman);
        if !podman_installed {
            let argv = match detection.distro_id.as_deref() {
                Some("fedora") => words(&["sudo", "dnf", "install", "podman"]),
                Some("ubuntu") | Some("debian") => words(&["sudo", "apt", "install", "podman"]),
                _ => Vec::new(),
            };
            steps.push(Step {
                title: "Install Podman (runs without administrator rights after the install)".into(),
                argv,
                needs_admin: true,
                downloads: true,
                note: "Podman is the recommended engine: it runs containers as the user. Other systems: install it with the system's package manager.".into(),
            });
        }
        if detection
            .engines
            .iter()
            .any(|e| e.kind == crate::engine::EngineKind::Docker && !e.running)
        {
            steps.push(Step {
                title: "Start the Docker engine".into(),
                argv: words(&["sudo", "systemctl", "enable", "--now", "docker"]),
                needs_admin: true,
                downloads: false,
                note: "Docker runs as root. Members of the docker group can become root on this computer.".into(),
            });
        }
    }

    if let Some(engine) = usable {
        if engine.kind == crate::engine::EngineKind::Podman {
            steps.push(Step {
                title: "Podman is the engine in use".into(),
                argv: Vec::new(),
                needs_admin: false,
                downloads: false,
                note: "Podman is preferred over Docker here: it runs without administrator rights, while Docker is reached through the docker group, which is root-equivalent.".into(),
            });
        }
        if !image_present {
            steps.push(Step {
                title: format!("Download the image {image}"),
                argv: vec![engine.kind.program_name().to_owned(), "pull".into(), image.to_owned()],
                needs_admin: false,
                downloads: true,
                note: "Size unknown: YukiOshi does not contact the registry to ask. The image must contain the agent programs (claude, codex, agy, opencode) that the jobs use.".into(),
            });
        }
        if !engine.rootless {
            steps.push(Step {
                title: "Prefer a rootless engine (Podman)".into(),
                argv: Vec::new(),
                needs_admin: false,
                downloads: false,
                note: "The running engine is rootful. Podman without administrator rights is the safer choice for agents.".into(),
            });
        }
    }

    steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{EngineKind, EngineStatus};
    use std::path::PathBuf;

    fn engine(kind: EngineKind, running: bool, rootless: bool) -> EngineStatus {
        EngineStatus {
            kind,
            program: PathBuf::from("/usr/bin/x"),
            version: None,
            running,
            rootless,
            desktop: false,
        }
    }

    #[test]
    fn nothing_installed_offers_podman_for_fedora() {
        let detection = Detection { distro_id: Some("fedora".into()), ..Detection::default() };
        let steps = plan(&detection, "agents:1", false);
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].argv, ["sudo", "dnf", "install", "podman"]);
        assert!(steps[0].needs_admin && steps[0].downloads);
    }

    #[test]
    fn unknown_system_gets_a_step_done_by_hand() {
        let steps = plan(&Detection::default(), "agents:1", false);
        assert!(steps[0].argv.is_empty());
        assert!(steps[0].confirmed_argv(true).is_err());
    }

    #[test]
    fn a_running_rootless_engine_needs_only_the_image() {
        let detection = Detection {
            engines: vec![engine(EngineKind::Podman, true, true)],
            ..Detection::default()
        };
        let steps = plan(&detection, "agents:1", false);
        let pulls: Vec<&Step> = steps.iter().filter(|step| !step.argv.is_empty()).collect();
        assert_eq!(pulls.len(), 1);
        assert_eq!(pulls[0].argv, ["podman", "pull", "agents:1"]);
        // Only the note that Podman is in use remains once the image is there.
        assert!(plan(&detection, "agents:1", true).iter().all(|step| step.argv.is_empty()));
    }

    #[test]
    fn rootful_docker_is_reported_with_the_rootless_advice() {
        let detection = Detection {
            engines: vec![engine(EngineKind::Docker, true, false)],
            ..Detection::default()
        };
        let steps = plan(&detection, "agents:1", true);
        assert_eq!(steps.len(), 1);
        assert!(steps[0].argv.is_empty());
    }

    #[test]
    fn a_step_runs_only_when_confirmed() {
        let step = Step {
            title: "t".into(),
            argv: words(&["echo", "hi"]),
            needs_admin: false,
            downloads: false,
            note: String::new(),
        };
        assert!(step.confirmed_argv(false).is_err());
        assert_eq!(step.confirmed_argv(true).unwrap(), ["echo", "hi"]);
    }
}
