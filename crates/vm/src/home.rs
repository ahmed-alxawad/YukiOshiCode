//! The HOME of one job that has a sign-in. Every job gets a new volume of its own as its HOME.
//! Before the program starts, only the allowlisted files of the agent's sign-in volume are copied
//! into it; after the job's container is gone, the same files, and only those, are copied back.
//! Hooks, settings, plugins, instruction files and shell start files of one job therefore never
//! reach the sign-in volume or a later job. Both copies run in helper containers with no network,
//! no mount but the two volumes they need, all capabilities dropped and `--pull=never`.

use std::path::Path;

use crate::commands::NAME_PREFIX;
use crate::detect::output;
use crate::error::VmError;
use crate::run::UserMap;
use crate::signin::{chown_args, is_volume_name as is_sign_in_name};

/// Every job HOME volume starts with this. A job's run line takes only a name with this start.
pub const JOB_PREFIX: &str = "yukioshi-home-";

/// The files kept between jobs, by exact path in the HOME. Only files that the vendor documents as
/// the place of the sign-in. Config files are not kept: they can hold MCP servers, hooks or
/// settings. OpenCode and Antigravity have no source for the exact file, so nothing is kept.
pub fn allowlist(agent: &str) -> &'static [&'static str] {
    match agent {
        // Claude Code on Linux: https://code.claude.com/docs/en/authentication (Credential management).
        // ~/.claude.json is not kept: it holds MCP servers and settings.
        "claude" => &[".claude/.credentials.json"],
        // Codex CLI file storage: https://learn.chatgpt.com/docs/auth ($CODEX_HOME/auth.json).
        // config.toml is not kept: it can hold MCP servers and hooks.
        "codex" => &[".codex/auth.json"],
        _ => &[],
    }
}

/// The copy script, run by `sh -c` in the helper. Arguments: the source folder, the target folder,
/// then the relative paths. A source is copied only when every folder on its way is a real folder
/// (no link), and the file is one regular file with one link and at most 1 MiB. The copy is made
/// under a temporary name and renamed, so a half copy never replaces a good sign-in.
const COPY_SCRIPT: &str = r#"set -eu
from=$1; to=$2; shift 2
usable() {
  (
    IFS=/
    set -- $1
    n=$#; i=0; cur=$from
    for c in "$@"; do
      i=$((i + 1)); cur=$cur/$c
      if [ "$i" -lt "$n" ]; then
        [ -d "$cur" ] && [ ! -L "$cur" ] || exit 1
      else
        [ -f "$cur" ] && [ ! -L "$cur" ] || exit 1
        [ "$(stat -c %h "$cur")" = 1 ] || exit 1
        [ "$(stat -c %s "$cur")" -le 1048576 ] || exit 1
      fi
    done
  )
}
for rel in "$@"; do
  if usable "$rel" && { [ -z "${NEWER_ONLY:-}" ] || { [ -f "$to/$rel" ] && [ "$from/$rel" -nt "$to/$rel" ]; }; }; then
    parent=${rel%/*}
    if [ -L "$to/$parent" ]; then echo "a link is in the target" >&2; exit 1; fi
    mkdir -p "$to/$parent"
    rm -f -- "${to:?}/${rel:?}.part"
    cp -p -- "$from/$rel" "$to/$rel.part"
    chmod 600 "$to/$rel.part"
    mv -f -- "$to/$rel.part" "$to/$rel"
  fi
done
"#;

/// The name of a job's HOME volume, from its container's name: the same backend and sequence.
pub fn job_volume_name(container: &str) -> String {
    format!("{JOB_PREFIX}{}", container.trim_start_matches(NAME_PREFIX))
}

/// A name the run line may take as a job HOME: our prefix, lower case letters, digits and dashes.
pub fn is_job_volume_name(name: &str) -> bool {
    name.starts_with(JOB_PREFIX)
        && name.len() <= 120
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// The backend id in a job HOME volume's name, when it is one of ours.
pub fn backend_of(name: &str) -> Option<u32> {
    name.strip_prefix(JOB_PREFIX)?.split('-').next()?.parse().ok()
}

/// The job HOME volumes to remove: ours, of a backend other than this one, that is not running.
pub fn leftovers(names: &[String], own_backend: u32, alive: impl Fn(u32) -> bool) -> Vec<String> {
    names
        .iter()
        .filter(|name| {
            is_job_volume_name(name)
                && matches!(backend_of(name), Some(backend) if backend != own_backend && !alive(backend))
        })
        .cloned()
        .collect()
}

/// The job HOME volumes made where `host` says (see `host_label`). Only these carry that label.
pub fn list_args(host: &str) -> Vec<String> {
    vec![
        "volume".into(),
        "ls".into(),
        format!("--filter=label={host}"),
        "--format={{.Name}}".into(),
    ]
}

/// The job HOME volume, labelled so that a sweep can find it. Local driver, no options.
pub fn create_args(backend: u32, agent: &str, name: &str, host: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec![
        "volume".into(),
        "create".into(),
        "--driver=local".into(),
        "--label=yukioshi.managed=job-home".into(),
        format!("--label=yukioshi.agent={agent}"),
        format!("--label=yukioshi.backend={backend}"),
    ];
    args.extend(host.map(|host| format!("--label={host}")));
    args.push(name.into());
    args
}

pub fn remove_args(name: &str) -> Vec<String> {
    vec!["volume".into(), "rm".into(), name.into()]
}

/// The helper that copies the allowlisted files from one volume to the other. It has no network,
/// no capability, a read-only root, and runs as the user, so what it writes belongs to the user.
pub fn copy_args(image: &str, user: UserMap, from: &str, to: &str, paths: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = [
        "run",
        "--rm",
        "--pull=never",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--entrypoint=sh",
    ]
    .iter()
    .map(|flag| (*flag).to_owned())
    .collect();
    match user {
        UserMap::KeepId { uid, gid } => {
            args.push(format!("--userns=keep-id:uid={uid},gid={gid}"));
            args.push(format!("--user={uid}:{gid}"));
        }
        UserMap::Direct { uid, gid } => args.push(format!("--user={uid}:{gid}")),
        UserMap::RootlessRoot => args.push("--user=0:0".into()),
    }
    args.push(format!("--mount=type=volume,source={from},target=/from,readonly,volume-nocopy"));
    args.push(format!("--mount=type=volume,source={to},target=/to,volume-nocopy"));
    args.push(image.into());
    args.push("-c".into());
    args.push(COPY_SCRIPT.into());
    args.push("sh".into());
    args.push("/from".into());
    args.push("/to".into());
    args.extend(paths.iter().map(|path| (*path).to_owned()));
    args
}

/// The HOME of one job: its volume, and the sign-in volume it is seeded from and stored to.
pub struct Home {
    pub volume: String,
    pub sign_in: String,
    pub agent: &'static str,
    pub backend: u32,
    pub image: String,
    pub user: UserMap,
    /// Where the volume is made (see `host_label`).
    pub host: Option<String>,
}

impl Home {
    /// Makes the volume, gives it to the user, and copies in the allowlisted files. Any failure
    /// removes the volume again; the caller removes only the network it made.
    pub async fn prepare(&self, engine: &Path) -> Result<(), VmError> {
        if !is_job_volume_name(&self.volume) || !is_sign_in_name(&self.sign_in) {
            return Err(VmError::Refused("a home volume has a name that is not ours".into()));
        }
        let create = create_args(self.backend, self.agent, &self.volume, self.host.as_deref());
        output(engine, &create).await.ok_or_else(|| {
            VmError::Engine(format!("cannot create the home volume {}", self.volume))
        })?;
        let paths = allowlist(self.agent);
        let chowned = output(engine, &chown_args(&self.image, &self.volume, self.user)).await;
        let copied = if chowned.is_none() {
            Err(VmError::Engine(format!("cannot give the home volume {} to the user", self.volume)))
        } else if paths.is_empty() {
            Ok(())
        } else {
            output(engine, &copy_args(&self.image, self.user, &self.sign_in, &self.volume, paths))
                .await
                .map(|_| ())
                .ok_or_else(|| {
                    VmError::Refused(format!(
                        "the sign-in of {} could not be copied into the job's home; the job is not started",
                        self.agent
                    ))
                })
        };
        if copied.is_err() {
            let _ = output(engine, &remove_args(&self.volume)).await;
        }
        copied
    }

    /// Copies the allowlisted files back to the sign-in volume and removes the job's volume. Only
    /// called after the job's container is removed, so nothing writes to the volume any more.
    /// A file that is missing after the job is kept as it was: a job cannot empty a sign-in.
    /// When the copy fails the volume is kept, as it may hold the only good sign-in: the sweep of a
    /// later backend tries again.
    pub async fn finish(&self, engine: &Path) {
        let paths = allowlist(self.agent);
        let args = copy_args(&self.image, self.user, &self.volume, &self.sign_in, paths);
        if !paths.is_empty() && output(engine, &args).await.is_none() {
            eprintln!(
                "the sign-in of {} was not stored; the job's home volume {} is kept and the copy is \
                 tried again at the next start",
                self.agent, self.volume
            );
            return;
        }
        let _ = output(engine, &remove_args(&self.volume)).await;
    }

    /// Like `finish` for a job whose backend died. Only a file that is newer than the stored one is
    /// copied: a later job or sign-in may have replaced it since. Says whether the volume is gone.
    pub async fn recover(&self, engine: &Path) -> bool {
        let paths = allowlist(self.agent);
        let mut args = copy_args(&self.image, self.user, &self.volume, &self.sign_in, paths);
        args.insert(1, "--env=NEWER_ONLY=1".into());
        if output(engine, &args).await.is_none() {
            eprintln!(
                "the sign-in of {} could not be stored from the home volume {}; it is kept",
                self.agent, self.volume
            );
            return false;
        }
        output(engine, &remove_args(&self.volume)).await.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_allowlisted_path_is_one_folder_and_one_file_with_plain_characters() {
        for agent in ["claude", "codex", "opencode", "antigravity"] {
            for path in allowlist(agent) {
                assert_eq!(path.matches('/').count(), 1, "{path} has one folder and one file");
                assert!(!path.starts_with('/') && !path.contains(".."), "{path} is relative");
                assert!(path.chars().all(|c| c.is_ascii_alphanumeric() || "./_-".contains(c)));
            }
        }
        assert!(allowlist("opencode").is_empty() && allowlist("antigravity").is_empty());
    }

    #[test]
    fn no_config_file_is_kept_for_claude_or_codex() {
        assert_eq!(allowlist("claude"), [".claude/.credentials.json"]);
        assert_eq!(allowlist("codex"), [".codex/auth.json"]);
    }

    #[test]
    fn a_job_volume_name_comes_from_the_container_and_is_ours() {
        let name = job_volume_name("yukioshi-agent-42-7-99");
        assert_eq!(name, "yukioshi-home-42-7-99");
        assert!(is_job_volume_name(&name));
        assert_eq!(backend_of(&name), Some(42));
        assert!(!is_job_volume_name("yukioshi-signin-1000-claude"));
    }

    #[test]
    fn only_dead_other_backends_home_volumes_are_leftovers() {
        let names: Vec<String> =
            ["yukioshi-home-1-1-1", "yukioshi-home-2-1-1", "yukioshi-home-3-1-1", "x"]
                .map(str::to_owned)
                .to_vec();
        assert_eq!(leftovers(&names, 1, |pid| pid == 2), ["yukioshi-home-3-1-1"]);
    }

    #[test]
    fn the_copy_helper_is_locked_down_and_mounts_only_the_two_volumes() {
        let args = copy_args(
            "agents:1",
            UserMap::Direct { uid: 1000, gid: 1000 },
            "sign",
            "job",
            &[".a/b"],
        );
        for flag in
            ["--pull=never", "--network=none", "--read-only", "--cap-drop=ALL", "--user=1000:1000"]
        {
            assert!(args.contains(&flag.to_owned()), "missing {flag}");
        }
        assert!(!args.iter().any(|arg| arg.contains("cap-add")));
        let mounts: Vec<&String> = args.iter().filter(|arg| arg.starts_with("--mount=")).collect();
        assert_eq!(mounts.len(), 2);
        assert!(mounts[0].contains("source=sign,target=/from,readonly"));
        assert!(mounts[1].contains("source=job,target=/to"));
        assert!(args.iter().all(|arg| !arg.starts_with("-v") && !arg.starts_with("--volume")));
        assert_eq!(args[args.len() - 1], ".a/b");
    }

    #[test]
    fn the_job_volume_is_labelled_with_the_local_driver_and_no_options() {
        let args = create_args(42, "claude", "yukioshi-home-42-7-99", Some("yukioshi.host=ab"));
        assert!(args.contains(&"--label=yukioshi.host=ab".to_owned()));
        assert_eq!(args.last().map(String::as_str), Some("yukioshi-home-42-7-99"));
        assert!(args.contains(&"--driver=local".to_owned()));
        assert!(args.contains(&"--label=yukioshi.managed=job-home".to_owned()));
        assert!(args.iter().all(|arg| !arg.contains("--opt")));
    }
}
