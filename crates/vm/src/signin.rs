//! The sign-in volume of one agent: where the agent's sign-in is kept between jobs. There is one
//! volume per user and per agent. A job never mounts it: a job's HOME is a new volume of its own
//! (see `home`), filled from this volume with the allowlisted files only, and only one job of an
//! agent with a sign-in runs at a time. Nothing here reads what is inside the volume: the checks
//! look at the volume's name, driver, options and labels only.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use yukioshi_agent_protocol::AgentKind;

use crate::detect::output;
use crate::error::VmError;
use crate::mounts::SIGNIN_TARGET;
use crate::run::UserMap;

/// Every sign-in volume starts with this. A job's run line takes only a name with this start.
pub const VOLUME_PREFIX: &str = "yukioshi-signin-";

/// The name of the agent as it appears in the volume name and its labels.
pub fn agent_name(agent: AgentKind) -> &'static str {
    match agent {
        AgentKind::Claude => "claude",
        AgentKind::Codex => "codex",
        AgentKind::Antigravity => "antigravity",
        AgentKind::Opencode => "opencode",
    }
}

/// The volume name of one user's agent. `test_tag` is only for the crate's own tests: it gives a
/// name with `test-` in it, which no user's volume (named with a uid) can have.
pub fn volume_name(owner: u32, agent: &str, test_tag: Option<&str>) -> String {
    match test_tag {
        Some(tag) => format!("{VOLUME_PREFIX}test-{tag}-{agent}"),
        None => format!("{VOLUME_PREFIX}{owner}-{agent}"),
    }
}

/// A name the run line may take: our prefix, lower case letters, digits and dashes only.
pub fn is_volume_name(name: &str) -> bool {
    name.starts_with(VOLUME_PREFIX)
        && name.len() <= 120
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn words(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// The labels every sign-in volume carries: its kind, its agent and its owner.
fn labels(owner: u32, agent: &str) -> [String; 3] {
    [
        "yukioshi.managed=signin".to_owned(),
        format!("yukioshi.agent={agent}"),
        format!("yukioshi.owner={owner}"),
    ]
}

/// Lists the volumes whose name contains `name`; the caller keeps the exact match.
pub fn list_args(name: &str) -> Vec<String> {
    vec!["volume".into(), "ls".into(), format!("--filter=name={name}"), "--format={{.Name}}".into()]
}

/// The one volume as JSON, one object per line.
pub fn inspect_args(name: &str) -> Vec<String> {
    vec!["volume".into(), "inspect".into(), "--format={{json .}}".into(), name.into()]
}

/// The volume made by the sign-in: the local driver, no driver options, the three labels.
pub fn create_args(owner: u32, agent: &str, name: &str) -> Vec<String> {
    let mut args = vec!["volume".to_owned(), "create".into(), "--driver=local".into()];
    args.extend(labels(owner, agent).iter().map(|label| format!("--label={label}")));
    args.push(name.into());
    args
}

/// Removes the volume with exactly this name. Never forced: an engine refuses a volume in use.
pub fn remove_args(name: &str) -> Vec<String> {
    words(&["volume", "rm", name])
}

/// The containers, stopped or running, that use the volume.
pub fn users_args(name: &str) -> Vec<String> {
    vec![
        "ps".into(),
        "--all".into(),
        format!("--filter=volume={name}"),
        "--format={{.Names}}".into(),
    ]
}

/// The short-lived container that gives the empty volume to the job's user. It has no network,
/// no other mount and no capability except CHOWN where the job runs as root. It is removed after
/// it ends. Nothing is pulled: the image must be on this computer already.
pub fn chown_args(image: &str, name: &str, user: UserMap) -> Vec<String> {
    let mut args: Vec<String> = [
        "run",
        "--rm",
        "--pull=never",
        "--network=none",
        "--read-only",
        "--cap-drop=ALL",
        "--security-opt=no-new-privileges",
        "--entrypoint=chown",
    ]
    .iter()
    .map(|flag| (*flag).to_owned())
    .collect();
    let owner = match user {
        UserMap::KeepId { uid, gid } => {
            args.push(format!("--userns=keep-id:uid={uid},gid={gid}"));
            args.push(format!("--user={uid}:{gid}"));
            format!("{uid}:{gid}")
        }
        UserMap::Direct { uid, gid } => {
            args.push("--cap-add=CHOWN".into());
            args.push("--user=0:0".into());
            format!("{uid}:{gid}")
        }
        UserMap::RootlessRoot => {
            args.push("--user=0:0".into());
            "0:0".to_owned()
        }
    };
    args.push(format!("--mount=type=volume,source={name},target={SIGNIN_TARGET},volume-nocopy"));
    args.push(image.into());
    args.push(owner);
    args.push(SIGNIN_TARGET.into());
    args
}

/// The first JSON object of an `inspect` output. Engines print one object per volume.
pub fn parse_inspect(text: &str) -> Option<Value> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    match serde_json::from_str::<Value>(line).ok()? {
        Value::Array(items) => items.into_iter().next(),
        value => Some(value),
    }
}

/// Refuses a volume that is not the one this agent of this user made. A volume with driver
/// options is refused: with `type=none,o=bind,device=...` it would open a folder of this computer.
pub fn check_volume(json: &Value, name: &str, owner: u32, agent: &str) -> Result<(), VmError> {
    let refused = |why: &str| {
        Err(VmError::Refused(format!(
            "the sign-in volume {name} is refused: {why}; nothing is mounted or changed"
        )))
    };
    if json.get("Name").and_then(Value::as_str) != Some(name) {
        return refused("its name is not the one of this agent");
    }
    if json.get("Driver").and_then(Value::as_str) != Some("local") {
        return refused("its driver is not the local driver");
    }
    let options_empty = match json.get("Options") {
        None | Some(Value::Null) => true,
        Some(Value::Object(map)) => map.is_empty(),
        Some(_) => false,
    };
    if !options_empty {
        return refused("it has driver options, which can point it at a folder of this computer");
    }
    let owner = owner.to_string();
    let wanted = [
        ("yukioshi.managed", "signin"),
        ("yukioshi.agent", agent),
        ("yukioshi.owner", owner.as_str()),
    ];
    for (key, value) in wanted {
        let label = json.get("Labels").and_then(|labels| labels.get(key)).and_then(Value::as_str);
        if label != Some(value) {
            return refused(&format!("its label {key} is missing or wrong"));
        }
    }
    Ok(())
}

/// The volume with this name, or `None` when the engine does not have it.
pub async fn find(engine: &Path, name: &str) -> Result<Option<Value>, VmError> {
    let listed = output(engine, &list_args(name))
        .await
        .ok_or_else(|| VmError::Engine(format!("cannot list the volumes for {name}")))?;
    if !listed.lines().any(|line| line.trim() == name) {
        return Ok(None);
    }
    let text = output(engine, &inspect_args(name))
        .await
        .ok_or_else(|| VmError::Engine(format!("cannot read the volume {name}")))?;
    parse_inspect(&text)
        .map(Some)
        .ok_or_else(|| VmError::Refused(format!("the volume {name} cannot be read; refused")))
}

/// The names of the containers that use the volume, stopped or running.
pub async fn users(engine: &Path, name: &str) -> Result<Vec<String>, VmError> {
    let text = output(engine, &users_args(name))
        .await
        .ok_or_else(|| VmError::Engine(format!("cannot list the users of {name}")))?;
    Ok(text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect())
}

/// For a job of `agent`: the volume's name when the volume exists, passes the check and no
/// container uses it; `None` when there is no volume (the job runs without a sign-in).
pub async fn for_job(
    engine: &Path,
    name: &str,
    owner: u32,
    agent: &str,
) -> Result<Option<String>, VmError> {
    let Some(json) = find(engine, name).await? else {
        return Ok(None);
    };
    check_volume(&json, name, owner, agent)?;
    if !users(engine, name).await?.is_empty() {
        return Err(VmError::Refused(format!(
            "another container already uses the sign-in of {agent}; one job of an agent runs at a time"
        )));
    }
    Ok(Some(name.to_owned()))
}

/// Makes the sign-in volume of one agent and gives it to the user's ids. It is removed again when
/// the owner cannot be set. Refuses a name that exists already.
pub async fn create(
    engine: &Path,
    image: &str,
    name: &str,
    owner: u32,
    agent: &str,
    user: UserMap,
) -> Result<(), VmError> {
    if !is_volume_name(name) {
        return Err(VmError::Refused(format!("{name} is not a sign-in volume name")));
    }
    if find(engine, name).await?.is_some() {
        return Err(VmError::Refused(format!(
            "the volume {name} exists already; it is not made again"
        )));
    }
    output(engine, &create_args(owner, agent, name))
        .await
        .ok_or_else(|| VmError::Engine(format!("cannot create the volume {name}")))?;
    if output(engine, &chown_args(image, name, user)).await.is_none() {
        let _ = output(engine, &remove_args(name)).await;
        return Err(VmError::Engine(format!(
            "cannot give the volume {name} to the user; it was removed"
        )));
    }
    Ok(())
}

/// Removes the sign-in volume of one agent after the checks: it must pass the check and no
/// container may use it. Returns `false` when there is no such volume.
pub async fn remove(engine: &Path, name: &str, owner: u32, agent: &str) -> Result<bool, VmError> {
    let Some(json) = find(engine, name).await? else {
        return Ok(false);
    };
    check_volume(&json, name, owner, agent)?;
    if !users(engine, name).await?.is_empty() {
        return Err(VmError::Refused(format!(
            "the sign-in of {agent} is in use; it is not removed"
        )));
    }
    output(engine, &remove_args(name))
        .await
        .ok_or_else(|| VmError::Engine(format!("cannot remove the volume {name}")))?;
    Ok(true)
}

/// What is known about one sign-in volume. It never looks inside, so it cannot say "signed in".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub present: bool,
    pub passes_check: bool,
    pub in_use: bool,
}

pub async fn status(engine: &Path, name: &str, owner: u32, agent: &str) -> Result<Status, VmError> {
    let Some(json) = find(engine, name).await? else {
        return Ok(Status { present: false, passes_check: false, in_use: false });
    };
    let passes_check = check_volume(&json, name, owner, agent).is_ok();
    let in_use = !users(engine, name).await?.is_empty();
    Ok(Status { present: true, passes_check, in_use })
}

/// One job per agent at a time. Held from the start of a job until its container is removed.
#[derive(Default)]
pub(crate) struct Busy {
    agents: Mutex<HashSet<&'static str>>,
}

/// The hold of one job's agent. Dropping it frees the agent for the next job.
pub(crate) struct AgentHold {
    owner: Arc<Busy>,
    agent: &'static str,
}

impl Busy {
    pub(crate) fn take(self: &Arc<Self>, agent: &'static str) -> Result<AgentHold, VmError> {
        let mut agents = self.agents.lock().unwrap_or_else(PoisonError::into_inner);
        if !agents.insert(agent) {
            return Err(VmError::Refused(format!(
                "a job of {agent} is already running; one job of an agent runs at a time"
            )));
        }
        Ok(AgentHold { owner: self.clone(), agent })
    }
}

impl Drop for AgentHold {
    fn drop(&mut self) {
        let mut agents = self.owner.agents.lock().unwrap_or_else(PoisonError::into_inner);
        agents.remove(self.agent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn good(name: &str) -> Value {
        json!({
            "Name": name,
            "Driver": "local",
            "Options": null,
            "Labels": {
                "yukioshi.managed": "signin",
                "yukioshi.agent": "claude",
                "yukioshi.owner": "1000"
            }
        })
    }

    #[test]
    fn names_carry_the_owner_and_the_agent_and_test_names_cannot_collide() {
        assert_eq!(volume_name(1000, "claude", None), "yukioshi-signin-1000-claude");
        assert_eq!(volume_name(1000, "codex", Some("a1")), "yukioshi-signin-test-a1-codex");
        assert!(is_volume_name("yukioshi-signin-1000-claude"));
        assert!(!is_volume_name("yukioshi-agent-1-2-3"));
        assert!(!is_volume_name("yukioshi-signin-/x"));
        assert!(!is_volume_name("yukioshi-signin-A"));
    }

    #[test]
    fn the_good_volume_passes_and_each_wrong_part_is_refused() {
        let name = "yukioshi-signin-1000-claude";
        assert!(check_volume(&good(name), name, 1000, "claude").is_ok());
        assert!(check_volume(&good(name), name, 1001, "claude").is_err(), "owner");
        assert!(check_volume(&good(name), name, 1000, "codex").is_err(), "agent");
        assert!(check_volume(&good("yukioshi-signin-1000-codex"), name, 1000, "claude").is_err());

        let mut other_driver = good(name);
        other_driver["Driver"] = json!("nfs");
        assert!(check_volume(&other_driver, name, 1000, "claude").is_err(), "driver");

        let mut no_label = good(name);
        no_label["Labels"].as_object_mut().unwrap().remove("yukioshi.managed");
        assert!(check_volume(&no_label, name, 1000, "claude").is_err(), "missing label");

        let mut no_labels = good(name);
        no_labels["Labels"] = Value::Null;
        assert!(check_volume(&no_labels, name, 1000, "claude").is_err(), "no labels at all");
    }

    #[test]
    fn a_volume_with_driver_options_is_refused_even_when_all_else_matches() {
        let name = "yukioshi-signin-1000-claude";
        let mut bound = good(name);
        bound["Options"] = json!({"type": "none", "o": "bind", "device": "/home/ana"});
        assert!(check_volume(&bound, name, 1000, "claude").is_err());
        let mut empty = good(name);
        empty["Options"] = json!({});
        assert!(check_volume(&empty, name, 1000, "claude").is_ok());
    }

    #[test]
    fn the_volume_is_made_with_the_local_driver_and_no_options() {
        let args = create_args(1000, "claude", "yukioshi-signin-1000-claude");
        assert!(args.contains(&"--driver=local".to_owned()));
        assert!(args.iter().all(|arg| !arg.contains("--opt")));
        assert!(args.contains(&"--label=yukioshi.managed=signin".to_owned()));
        assert!(args.contains(&"--label=yukioshi.agent=claude".to_owned()));
        assert!(args.contains(&"--label=yukioshi.owner=1000".to_owned()));
    }

    #[test]
    fn removal_is_by_exact_name_and_never_forced() {
        assert_eq!(
            remove_args("yukioshi-signin-1000-claude"),
            ["volume", "rm", "yukioshi-signin-1000-claude"]
        );
        assert!(!remove_args("x").iter().any(|arg| arg.contains("force") || arg == "prune"));
    }

    #[test]
    fn the_chown_container_is_locked_down_and_mounts_only_the_volume() {
        let name = "yukioshi-signin-1000-claude";
        let args = chown_args("agents:1", name, UserMap::Direct { uid: 1000, gid: 1000 });
        for flag in
            ["--pull=never", "--network=none", "--read-only", "--cap-drop=ALL", "--cap-add=CHOWN"]
        {
            assert!(args.contains(&flag.to_owned()), "missing {flag}");
        }
        assert!(args.iter().all(|arg| !arg.starts_with("--mount=") || arg.contains(name)));
        assert!(args.iter().all(|arg| !arg.starts_with("--volume") && !arg.starts_with("-v")));
        assert!(args.contains(&"--mount=type=volume,source=yukioshi-signin-1000-claude,target=/yukioshi/signin,volume-nocopy".to_owned()));
        assert_eq!(args[args.len() - 2], "1000:1000");
        let rootless = chown_args("agents:1", name, UserMap::RootlessRoot);
        assert!(!rootless.contains(&"--cap-add=CHOWN".to_owned()));
        assert_eq!(rootless[rootless.len() - 2], "0:0");
    }

    #[test]
    fn busy_refuses_a_second_job_of_one_agent_until_the_first_is_gone() {
        let busy = Arc::new(Busy::default());
        let first = busy.take("claude").unwrap();
        assert!(busy.take("claude").is_err(), "second refused");
        let other = busy.take("codex").unwrap();
        drop(first);
        let again = busy.take("claude").unwrap();
        drop(again);
        drop(other);
    }
}
