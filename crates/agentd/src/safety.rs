//! The user's safety settings while the backend runs. `hello` reports them and `settings.apply`
//! changes them. Each one is a shared handle of the part it reaches: the sandbox switch and the
//! extra hosts (the sandbox), the kept names (the supervisor), the programs (the installed agents)
//! and the job limit (the engine). A change reaches the next start at once. The engine closes the
//! running sessions when the change is stricter.

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
};

use serde_json::{Map, Value};
use yukioshi_agent_protocol::{AgentKind, Safety, SafetyControl, Switch};
use yukioshi_agent_sandbox::{Sandbox, Setting};
use yukioshi_agent_supervisor::KeptEnv;
use yukioshi_agent_vm::EngineKind;

use crate::{installed::ProgramSlot, options, vm::VmChoice};

pub struct Live {
    sandbox: Sandbox,
    kept_env: KeptEnv,
    programs: BTreeMap<AgentKind, ProgramSlot>,
    limit: Arc<AtomicUsize>,
    keep_running: bool,
    /// What `hello` says about the start options that stay as they are.
    start_facts: Map<String, Value>,
    /// Goes up on every accepted change. Starts at 1.
    revision: AtomicU64,
    /// One change at a time, so that the check and the change see the same settings.
    change: Mutex<()>,
}

impl Live {
    pub fn new(
        sandbox: Sandbox,
        kept_env: KeptEnv,
        programs: BTreeMap<AgentKind, ProgramSlot>,
        limit: Arc<AtomicUsize>,
        keep_running: bool,
    ) -> Self {
        Self {
            sandbox,
            kept_env,
            programs,
            limit,
            keep_running,
            start_facts: facts_of(None),
            revision: AtomicU64::new(1),
            change: Mutex::new(()),
        }
    }
}

impl Live {
    /// The container the jobs of this backend run in, as it was started with it.
    pub fn with_vm(mut self, choice: Option<&VmChoice>) -> Self {
        self.start_facts = facts_of(choice);
        self
    }

    /// The settings as they are now. The caller holds `change`, so that no change is half in force.
    fn snapshot(&self) -> Safety {
        let programs = self
            .programs
            .iter()
            .filter_map(|(agent, slot)| {
                let program = slot.lock().unwrap_or_else(PoisonError::into_inner).clone();
                program.map(|program| (*agent, program))
            })
            .collect();
        Safety {
            require_agent_sandbox: self.sandbox.requires_agent_sandbox(),
            agent_sandbox: match self.sandbox.setting() {
                Setting::On => Switch::On,
                Setting::Off => Switch::Off,
            },
            allow_hosts: self.sandbox.allowed_hosts(),
            env_keep: self.kept_env.read().unwrap_or_else(PoisonError::into_inner).clone(),
            programs,
            max_running: self.limit.load(Ordering::SeqCst),
            revision: Some(self.revision.load(Ordering::SeqCst)),
        }
    }
}

impl SafetyControl for Live {
    fn current(&self) -> Safety {
        let _change = self.change.lock().unwrap_or_else(PoisonError::into_inner);
        self.snapshot()
    }

    fn keep_running(&self) -> bool {
        self.keep_running
    }

    fn start_facts(&self) -> Map<String, Value> {
        self.start_facts.clone()
    }

    fn apply(&self, next: &Safety) -> Result<bool, String> {
        let _change = self.change.lock().unwrap_or_else(PoisonError::into_inner);
        // Checked as a whole first: a change with one bad value changes nothing at all.
        let next = checked(next)?;
        // Fail closed: the sandbox cannot hide the home folder's secrets if the home is unknown.
        if next.agent_sandbox == Switch::On && !self.sandbox.has_home() {
            return Err("HOME is not set, so the agent sandbox cannot be turned on: set HOME and start again".into());
        }
        let stricter = next.is_stricter_than(&self.snapshot());
        let setting = match next.agent_sandbox {
            Switch::On => Setting::On,
            Switch::Off => Setting::Off,
        };
        self.sandbox.set_setting(setting);
        self.sandbox.set_require_agent_sandbox(next.require_agent_sandbox);
        self.sandbox.set_allowed_hosts(next.allow_hosts);
        *self.kept_env.write().unwrap_or_else(PoisonError::into_inner) = next.env_keep;
        for (agent, slot) in &self.programs {
            *slot.lock().unwrap_or_else(PoisonError::into_inner) =
                next.programs.get(agent).cloned();
        }
        self.limit.store(next.max_running, Ordering::SeqCst);
        self.revision.fetch_add(1, Ordering::SeqCst);
        Ok(stricter)
    }
}

/// `agent_vm` is always said (`off`, `docker` or `podman`), `vm_image` only with an engine.
fn facts_of(vm: Option<&VmChoice>) -> Map<String, Value> {
    let mut facts = Map::new();
    let engine = match vm.map(|choice| choice.engine) {
        None => "off",
        Some(EngineKind::Docker) => "docker",
        Some(EngineKind::Podman) => "podman",
    };
    facts.insert("agent_vm".into(), engine.into());
    if let Some(choice) = vm {
        facts.insert("vm_image".into(), choice.image.clone().into());
    }
    facts
}

/// The settings as the start options would have read them: hosts in the same form, names without
/// `=`, programs that are a name or a full path, and at least one job at once.
fn checked(next: &Safety) -> Result<Safety, String> {
    if next.max_running < 1 {
        return Err("max_running takes a whole number of 1 or more".into());
    }
    let allow_hosts = next
        .allow_hosts
        .iter()
        .map(|word| options::host_of(word))
        .collect::<Result<Vec<_>, _>>()?;
    let mut env_keep = BTreeMap::new();
    for (agent, names) in &next.env_keep {
        if let Some(name) = names.iter().find(|name| name.is_empty() || name.contains('=')) {
            return Err(format!("env_keep needs a variable name, not {name:?}"));
        }
        env_keep.insert(*agent, names.clone());
    }
    let mut programs = BTreeMap::new();
    for (agent, program) in &next.programs {
        let has_folder = program.contains(['/', '\\']);
        if program.is_empty() || (has_folder && !Path::new(program).is_absolute()) {
            return Err(format!(
                "the program of {agent:?} must be a name or a full path: {program}"
            ));
        }
        programs.insert(*agent, program.clone());
    }
    Ok(Safety {
        agent_sandbox: next.agent_sandbox,
        require_agent_sandbox: next.require_agent_sandbox,
        allow_hosts,
        env_keep,
        programs,
        max_running: next.max_running,
        revision: next.revision,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live(dir: &Path) -> (Live, Sandbox, KeptEnv, Arc<AtomicUsize>, ProgramSlot) {
        use yukioshi_agent_sandbox::Layout;
        use yukioshi_agent_supervisor::Supervisor;
        let layout = Layout {
            home: dir.join("home"),
            backend: dir.join("backend"),
            job_tools: dir.join("jobs"),
        };
        let sandbox = Sandbox::new(Setting::On, layout).with_relay_options(
            yukioshi_agent_sandbox::RelayOptions {
                hosts: vec!["kept.example.com".into()],
                ..Default::default()
            },
        );
        let supervisor = Supervisor::start(dir.join("state"), sandbox.clone()).expect("starts");
        let kept_env = supervisor.kept_env_handle();
        let limit = Arc::new(AtomicUsize::new(4));
        let slot: ProgramSlot = Arc::new(Mutex::new(None));
        let programs = BTreeMap::from([(AgentKind::Codex, slot.clone())]);
        let control = Live::new(sandbox.clone(), kept_env.clone(), programs, limit.clone(), true);
        (control, sandbox, kept_env, limit, slot)
    }

    fn settings(live: &Live) -> Safety {
        live.current()
    }

    #[test]
    fn a_refused_change_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (control, sandbox, _, limit, _) = live(dir.path());
        let before = settings(&control);
        let mut bad = before.clone();
        bad.max_running = 1;
        bad.allow_hosts = vec!["not a host".into()];
        assert!(control.apply(&bad).is_err());
        assert_eq!(settings(&control), before, "one bad value refuses the whole change");
        assert_eq!(limit.load(Ordering::SeqCst), 4);
        assert_eq!(sandbox.allowed_hosts(), ["kept.example.com"]);
    }

    /// A change that takes away is stricter; a change that adds is not. The new values are in force
    /// for the next start, in every part, at once.
    #[test]
    fn the_new_values_are_in_force_for_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let codex_full = std::env::temp_dir().join("codex-cli").display().to_string();
        let (control, sandbox, kept_env, limit, slot) = live(dir.path());
        let mut looser = settings(&control);
        looser.agent_sandbox = Switch::Off;
        looser.allow_hosts.push("new.example.net".into());
        looser.env_keep.insert(AgentKind::Claude, vec!["AWS_PROFILE".into()]);
        looser.max_running = 2;
        looser.programs.insert(AgentKind::Codex, codex_full.clone());
        assert_eq!(control.apply(&looser), Ok(false), "adding and turning off are looser");
        assert_eq!(sandbox.setting(), Setting::Off);
        assert_eq!(sandbox.allowed_hosts(), ["kept.example.com", "new.example.net"]);
        assert_eq!(kept_env.read().unwrap()[&AgentKind::Claude], ["AWS_PROFILE"]);
        assert_eq!(limit.load(Ordering::SeqCst), 2);
        assert_eq!(slot.lock().unwrap().as_deref(), Some(codex_full.as_str()));
        looser.revision = looser.revision.map(|revision| revision + 1);
        assert_eq!(control.current(), looser);
    }

    #[test]
    fn dropping_a_host_or_turning_the_sandbox_on_is_reported_as_stricter() {
        let dir = tempfile::tempdir().unwrap();
        let (control, sandbox, kept_env, _, _) = live(dir.path());
        sandbox.set_setting(Setting::Off);
        let mut stricter = settings(&control);
        stricter.agent_sandbox = Switch::On;
        stricter.allow_hosts.clear();
        stricter.env_keep.insert(AgentKind::Claude, vec!["AWS_PROFILE".into()]);
        assert_eq!(control.apply(&stricter), Ok(true));
        assert_eq!(sandbox.setting(), Setting::On);
        assert!(sandbox.allowed_hosts().is_empty());
        assert_eq!(kept_env.read().unwrap()[&AgentKind::Claude], ["AWS_PROFILE"]);
    }

    /// A reader that runs while a change is applied sees one of the two whole settings, never the
    /// sandbox of one and the job limit of the other.
    #[test]
    fn a_reader_never_sees_half_of_a_change() {
        let dir = tempfile::tempdir().unwrap();
        let (control, _, _, _, _) = live(dir.path());
        let mut on = settings(&control);
        on.agent_sandbox = Switch::On;
        on.max_running = 1;
        let mut off = on.clone();
        off.agent_sandbox = Switch::Off;
        off.max_running = 2;
        // The first state is in force before any reader starts: only the two states may be seen.
        control.apply(&on).expect("applies");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for round in 0..5000 {
                    control.apply(if round % 2 == 0 { &on } else { &off }).expect("applies");
                }
            });
            for _ in 0..5000 {
                let seen = control.current();
                let pair = (seen.agent_sandbox, seen.max_running);
                assert!(
                    pair == (Switch::On, 1) || pair == (Switch::Off, 2),
                    "a torn snapshot: {pair:?}"
                );
            }
        });
    }

    /// A backend started with the sandbox off and no HOME must refuse the sandbox, not run with an
    /// empty home folder that hides nothing.
    #[test]
    fn the_sandbox_is_not_turned_on_without_a_home() {
        use yukioshi_agent_sandbox::Layout;
        use yukioshi_agent_supervisor::Supervisor;
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout {
            home: std::path::PathBuf::new(),
            backend: dir.path().join("backend"),
            job_tools: dir.path().join("jobs"),
        };
        let sandbox = Sandbox::new(Setting::Off, layout);
        let supervisor =
            Supervisor::start(dir.path().join("state"), sandbox.clone()).expect("starts");
        let control = Live::new(
            sandbox.clone(),
            supervisor.kept_env_handle(),
            BTreeMap::new(),
            Arc::new(AtomicUsize::new(4)),
            true,
        );
        let mut on = control.current();
        on.agent_sandbox = Switch::On;
        assert!(control.apply(&on).is_err(), "no home, no sandbox");
        assert_eq!(sandbox.setting(), Setting::Off, "a refused change changes nothing");
    }

    #[test]
    fn the_host_names_are_kept_in_the_form_the_start_options_use() {
        let dir = tempfile::tempdir().unwrap();
        let (control, sandbox, _, _, _) = live(dir.path());
        let mut next = settings(&control);
        next.allow_hosts = vec!["  Api.Example.COM ".into()];
        control.apply(&next).expect("applies");
        assert_eq!(sandbox.allowed_hosts(), ["api.example.com"]);
    }

    #[test]
    fn hello_says_which_container_the_backend_was_started_with() {
        assert_eq!(facts_of(None).get("agent_vm"), Some(&Value::from("off")));
        assert_eq!(facts_of(None).get("vm_image"), None);
        let choice = VmChoice { engine: EngineKind::Podman, image: "redis:7".into() };
        let facts = facts_of(Some(&choice));
        assert_eq!(facts.get("agent_vm"), Some(&Value::from("podman")));
        assert_eq!(facts.get("vm_image"), Some(&Value::from("redis:7")));
    }
}
