//! Writes the Seatbelt rules of a profile. The rules are plain text, so they are tested on every
//! system, while `macos.rs` only runs them on a Mac.
//!
//! The rules are read in order and the last matching rule wins, so hidden folders are denied
//! before the roots are allowed, and hidden folders inside a root are denied after it.

use std::fmt::Write;

use yukioshi_agent_protocol::Network;

use crate::profile::{Profile, Root, Target, TargetKind};

pub(crate) fn rules(profile: &Profile) -> String {
    // Processes may fork and run programs, but not the launchers that start programs outside this
    // profile (`open` and `osascript`), and not the keychain or the launch services that would hand a
    // job the user's secrets. The denies come after the allows, so they win (the last match wins).
    let mut text = String::from(
        "(version 1)\n(deny default)\n(allow process-fork)\n(allow process-exec)\n\
         (allow signal (target same-sandbox))\n\
         (allow sysctl-read)\n(allow mach-lookup)\n(allow ipc-posix*)\n(allow file-read*)\n\
         (allow file-write* (literal \"/dev/null\"))\n\
         (deny process-exec (literal \"/usr/bin/open\") (literal \"/usr/bin/osascript\"))\n\
         (deny mach-lookup (global-name \"com.apple.SecurityServer\") \
         (global-name \"com.apple.securityd\") (global-name \"com.apple.coreservices.launchservicesd\"))\n",
    );
    if let Some(home) = &profile.home {
        deny_home(&mut text, home);
    }
    for target in profile.hidden_first() {
        deny(&mut text, target);
    }
    // After the hidden folders: a metadata allow for a folder that is hidden must not be undone by
    // the deny of that folder's own hidden parent, which is written above.
    if let Some(home) = &profile.home {
        home_metadata(&mut text, home, &profile.roots);
    }
    for root in &profile.roots {
        allow_root(&mut text, root);
    }
    for target in profile.hidden_last() {
        deny(&mut text, target);
    }
    match profile.network {
        Network::Full => text.push_str("(allow network*)\n"),
        // The forwarder listens on the relay's loopback port and connects to the relay's socket, and
        // nothing else: no other address, and no DNS.
        Network::Service => {
            if let Some(relay) = &profile.relay {
                let _ =
                    writeln!(text, "(allow network-bind (local ip \"localhost:{0}\"))", relay.port);
                let _ = writeln!(
                    text,
                    "(allow network-inbound (local ip \"localhost:{0}\"))",
                    relay.port
                );
                let _ = writeln!(
                    text,
                    "(allow network-outbound (remote ip \"localhost:{0}\"))",
                    relay.port
                );
                allow_socket(&mut text, &relay.socket);
            }
        }
        Network::Off => {}
    }
    // A write permission on the socket's file is not enough to connect to it.
    if let Some(endpoint) = &profile.endpoint {
        allow_socket(&mut text, endpoint);
    }
    text
}

/// Lets the program connect to one Unix socket, named by its real path.
fn allow_socket(text: &mut String, socket: &std::path::Path) {
    let socket = socket.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let _ =
        writeln!(text, "(allow network-outbound (remote unix-socket (path-literal \"{socket}\")))");
}

/// The home folder is denied for reading first. The roots of the profile are read again after it (the
/// same list the Linux sandbox shows in its empty home).
fn deny_home(text: &mut String, home: &std::path::Path) {
    let _ = writeln!(text, "(deny file-read* {})", filter(TargetKind::Folder, home));
}

/// The folders above each root, up to the home folder, keep their metadata, so that programs can
/// resolve the paths. Their contents stay hidden. Written after the hidden folders are denied, so the
/// last matching rule keeps the metadata of a hidden folder that is one of these parents.
fn home_metadata(text: &mut String, home: &std::path::Path, roots: &[Root]) {
    let mut parents = std::collections::BTreeSet::new();
    parents.insert(home.to_path_buf());
    for root in roots.iter().filter(|root| root.path.starts_with(home)) {
        for parent in root.path.ancestors().filter(|parent| parent.starts_with(home)) {
            parents.insert(parent.to_path_buf());
        }
    }
    for parent in parents {
        let _ = writeln!(text, "(allow file-read-metadata {})", filter(TargetKind::File, &parent));
    }
}

fn deny(text: &mut String, target: &Target) {
    let _ = writeln!(text, "(deny file-read* file-write* {})", filter(target.kind, &target.path));
}

fn allow_root(text: &mut String, root: &Root) {
    let filter = filter(root.kind, &root.path);
    if root.writable {
        let _ = writeln!(text, "(allow file-read* file-write* {filter})");
    } else {
        // Seatbelt uses the last matching rule per operation. A read-only root inside a writable one
        // (a protected name in the project) is therefore denied writes after the writable allow.
        let _ = writeln!(text, "(allow file-read* {filter})");
        let _ = writeln!(text, "(deny file-write* {filter})");
    }
}

/// The SBPL filter for a path. Quotes and backslashes are escaped, so a path cannot end a rule.
fn filter(kind: TargetKind, path: &std::path::Path) -> String {
    let escaped = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    match kind {
        TargetKind::Folder => format!("(subpath \"{escaped}\")"),
        TargetKind::File => format!("(literal \"{escaped}\")"),
    }
}

#[cfg(test)]
mod tests {
    use super::rules;
    use crate::profile::{Profile, Root, Target, TargetKind};
    use yukioshi_agent_protocol::Network;

    fn profile(roots: Vec<Root>, hidden: Vec<Target>, network: Network) -> Profile {
        Profile {
            home: None,
            network,
            relay: None,
            endpoint: None,
            roots,
            hidden,
            replaced: Vec::new(),
            own_terminal: false,
        }
    }

    #[test]
    fn a_server_folder_outside_the_home_is_denied_by_name_even_when_missing() {
        let folder = Target { path: "/var/custom/yukioshi".into(), kind: TargetKind::Folder };
        let text = rules(&profile(Vec::new(), vec![folder], Network::Full));
        let deny = "(deny file-read* file-write* (subpath \"/var/custom/yukioshi\"))";
        assert!(text.contains(deny), "{text}");
    }

    #[test]
    fn hidden_folders_are_denied_before_the_roots_and_the_rest_is_allowed() {
        let project = Root { path: "/work/p".into(), kind: TargetKind::Folder, writable: true };
        let secret = Target { path: "/home/u/.ssh".into(), kind: TargetKind::Folder };
        let text = rules(&profile(vec![project], vec![secret], Network::Off));
        let deny = text.find("(deny file-read* file-write* (subpath \"/home/u/.ssh\"))").unwrap();
        let allow = text.find("(allow file-read* file-write* (subpath \"/work/p\"))").unwrap();
        assert!(deny < allow, "a later allow must not reopen the hidden folder");
        assert!(!text.contains("(allow network*)"));
    }

    #[test]
    fn the_service_level_reaches_only_the_relay_loopback_port_and_its_socket() {
        use crate::profile::RelayEnd;
        let mut service = profile(Vec::new(), Vec::new(), Network::Service);
        service.relay = Some(RelayEnd { socket: "/work/jobs/r/relay.sock".into(), port: 40123 });
        let text = rules(&service);
        assert!(!text.contains("(allow network*)"), "{text}");
        assert!(
            text.contains("(allow network-outbound (remote ip \"localhost:40123\"))"),
            "{text}"
        );
        assert!(
            text.contains("(remote unix-socket (path-literal \"/work/jobs/r/relay.sock\"))"),
            "{text}"
        );
        assert!(!text.contains("(remote ip \"localhost:*\")"), "{text}");
        let off = rules(&profile(Vec::new(), Vec::new(), Network::Off));
        assert!(!off.contains("network"), "{off}");
    }

    #[test]
    fn the_jobs_own_tools_are_reachable_without_a_network() {
        for network in [Network::Off, Network::Service] {
            let mut job = profile(Vec::new(), Vec::new(), network);
            job.endpoint = Some("/work/jobs/j1/job.sock".into());
            let text = rules(&job);
            let allowed: Vec<_> = text.lines().filter(|line| line.contains("network")).collect();
            assert_eq!(
                allowed,
                [
                    "(allow network-outbound (remote unix-socket (path-literal \"/work/jobs/j1/job.sock\")))"
                ]
            );
        }
    }

    #[test]
    fn a_hidden_folder_inside_a_root_is_denied_after_it() {
        let root = Root { path: "/work/p".into(), kind: TargetKind::Folder, writable: true };
        let inner = Target { path: "/work/p/.secrets".into(), kind: TargetKind::Folder };
        let text = rules(&profile(vec![root], vec![inner], Network::Full));
        let allow = text.find("(allow file-read* file-write* (subpath \"/work/p\"))").unwrap();
        let deny =
            text.find("(deny file-read* file-write* (subpath \"/work/p/.secrets\"))").unwrap();
        assert!(allow < deny);
        assert!(text.contains("(allow network*)"));
    }

    #[test]
    fn the_home_folder_is_denied_then_the_roots_are_read_again_and_parents_keep_their_metadata() {
        let mut profile = profile(Vec::new(), Vec::new(), Network::Off);
        profile.home = Some("/Users/u".into());
        profile.roots = vec![
            Root { path: "/Users/u/Projects/p".into(), kind: TargetKind::Folder, writable: true },
            Root { path: "/Users/u/.cargo/bin".into(), kind: TargetKind::Folder, writable: false },
        ];
        let text = rules(&profile);
        let deny = text.find("(deny file-read* (subpath \"/Users/u\"))").expect("home is denied");
        let project =
            text.find("(allow file-read* file-write* (subpath \"/Users/u/Projects/p\"))").unwrap();
        assert!(deny < project, "the home deny must come before the root that is read again");
        assert!(text.contains("(allow file-read* (subpath \"/Users/u/.cargo/bin\"))"));
        // Metadata only, for the home folder and the folders above each root under it.
        assert!(text.contains("(allow file-read-metadata (literal \"/Users/u\"))"));
        assert!(text.contains("(allow file-read-metadata (literal \"/Users/u/Projects\"))"));
        assert!(!text.contains("(allow file-read* (subpath \"/Users/u\"))"));
        assert!(
            !text.contains("(allow file-read-metadata (literal \"/Users\"))"),
            "above home is already readable"
        );
    }

    #[test]
    fn a_read_only_root_is_not_writable_and_quotes_cannot_end_a_rule() {
        let odd = Root { path: "/x\"y/z".into(), kind: TargetKind::File, writable: false };
        let text = rules(&profile(vec![odd], Vec::<Target>::new(), Network::Off));
        assert!(text.contains("(allow file-read* (literal \"/x\\\"y/z\"))"));
        assert!(text.contains("(deny file-write* (literal \"/x\\\"y/z\"))"));
        assert!(!text.contains("(allow file-read* file-write*"));
    }

    /// Signals are allowed only inside the sandbox: a bare `allow signal` reaches same-user processes outside it.
    #[test]
    fn signals_reach_only_processes_of_the_same_sandbox() {
        let text = rules(&profile(Vec::new(), Vec::new(), Network::Off));
        assert!(text.contains("(allow signal (target same-sandbox))"), "{text}");
        assert!(
            !text.contains("(allow signal)"),
            "a bare signal allow reaches other processes: {text}"
        );
    }

    /// The folders above a root keep their metadata after the hidden folders are denied. Seatbelt uses
    /// the last matching rule, so an earlier metadata allow is undone by the deny of its parent.
    #[test]
    fn the_metadata_of_folders_above_a_root_comes_after_the_hidden_folders_are_denied() {
        let mut profile = profile(Vec::new(), Vec::new(), Network::Off);
        profile.home = Some("/home/u".into());
        profile.roots = vec![Root {
            path: "/home/u/.local/share/yukioshi/agent-worktrees/job".into(),
            kind: TargetKind::Folder,
            writable: true,
        }];
        profile.hidden =
            vec![Target { path: "/home/u/.local/share/yukioshi".into(), kind: TargetKind::Folder }];
        let text = rules(&profile);
        let deny = text
            .find("(deny file-read* file-write* (subpath \"/home/u/.local/share/yukioshi\"))")
            .expect("the backend folder is hidden");
        let metadata = text
            .find("(allow file-read-metadata (literal \"/home/u/.local/share/yukioshi\"))")
            .expect("the folder above the root keeps its metadata");
        assert!(deny < metadata, "the metadata allow must come after the hidden deny: {text}");
    }

    /// A protected read-only folder inside a writable project must be denied writes after the
    /// project's allow, or the last matching rule would leave it writable.
    #[test]
    fn a_read_only_root_inside_a_writable_root_is_denied_writes_after_the_allow() {
        let project = Root { path: "/work/p".into(), kind: TargetKind::Folder, writable: true };
        let hooks =
            Root { path: "/work/p/.git/hooks".into(), kind: TargetKind::Folder, writable: false };
        let text = rules(&profile(vec![project, hooks], Vec::new(), Network::Off));
        let allow = text.find("(allow file-read* file-write* (subpath \"/work/p\"))").unwrap();
        let deny = text
            .find("(deny file-write* (subpath \"/work/p/.git/hooks\"))")
            .expect("the read-only folder must be denied writes");
        assert!(deny > allow, "the deny must come after the writable allow");
    }
}

#[cfg(test)]
mod launcher_tests {
    use super::*;
    use crate::profile::{Profile, Root};

    /// Programs and shell scripts throw output away into `/dev/null`; no other device is writable.
    #[test]
    fn dev_null_can_be_written() {
        let profile = Profile {
            home: None,
            network: Network::Off,
            relay: None,
            endpoint: None,
            roots: Vec::<Root>::new(),
            hidden: Vec::new(),
            replaced: Vec::new(),
            own_terminal: false,
        };
        let text = rules(&profile);
        assert!(text.contains("(allow file-write* (literal \"/dev/null\"))"), "{text}");
    }

    /// The launchers and the keychain services are denied, after the general allows.
    #[test]
    fn launchers_and_the_keychain_are_denied_after_the_allows() {
        let profile = Profile {
            home: None,
            network: Network::Off,
            relay: None,
            endpoint: None,
            roots: Vec::<Root>::new(),
            hidden: Vec::new(),
            replaced: Vec::new(),
            own_terminal: false,
        };
        let text = rules(&profile);
        let allow = text.find("(allow process-exec)").expect("exec is allowed");
        let open =
            text.find("(deny process-exec (literal \"/usr/bin/open\")").expect("open is denied");
        assert!(open > allow, "the launcher deny must come after the allow");
        assert!(text.contains("(global-name \"com.apple.SecurityServer\")"));
        assert!(!text.contains("(allow process*)"), "process operations are not all allowed");
    }
}
