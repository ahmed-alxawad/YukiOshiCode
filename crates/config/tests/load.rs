//! Ported from packages/core/test/config/untrusted-load.test.ts (the two loader cases and the marks of agents), and
//! from the loading cases of config.test.ts: which file wins, what the environment and the managed folders add, and
//! what an untrusted project may set. The security test goes through every key of the settings schema.

use std::fs;
use std::path::PathBuf;

use serde_json::{Map, Value, json};
use yukioshi_config::discovery::System;
use yukioshi_config::load::{self, Input, Loaded, Mark, Trust};
use yukioshi_config::paths::Env;
use yukioshi_config::policy;
use yukioshi_config::trust::{self, Status};
use yukioshi_config::untrusted;

/// Every project folder, data folder and home folder of one case. Nothing of this computer is read.
struct Fixture {
    base: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let base = tempfile::tempdir().expect("tempdir");
        for name in ["project", "home", "global", "state"] {
            fs::create_dir_all(base.path().join(name)).expect("folder");
        }
        Self { base }
    }

    fn path(&self, name: &str) -> PathBuf {
        let real = fs::canonicalize(self.base.path()).expect("real base");
        real.join(name)
    }

    fn project(&self) -> PathBuf {
        self.path("project")
    }

    fn write_project(&self, name: &str, text: &str) {
        fs::write(self.project().join(name), text).expect("write");
    }

    fn write_global(&self, name: &str, text: &str) {
        fs::write(self.path("global").join(name), text).expect("write");
    }

    /// Loads the case with the given trust decision and environment.
    fn load(&self, trust: Trust, env: &Env) -> Loaded {
        let project = self.project();
        let home = self.path("home");
        let global = self.path("global");
        let windows = PathBuf::from("C:\\");
        load::load(&Input {
            location: &project,
            project_root: Some(&project),
            home: &home,
            global_config: &global,
            managed: System::Disabled,
            platform: "linux",
            windows_root: &windows,
            user: "",
            env,
            trust,
            global: true,
            project: true,
            claude: true,
            file: None,
            overlay: None,
            managed_preferences: None,
            managed_registry: None,
            content: None,
            wellknown: &[],
        })
    }

    /// The trust decision the caller makes from the store, as the TypeScript layer reads it.
    fn trust_decision(&self) -> Trust {
        let root = fs::canonicalize(self.project()).expect("canonical project");
        match trust::status(&root, &self.path("state")).expect("status") {
            Status::Trusted => Trust::Trusted,
            Status::Changed | Status::Untrusted => Trust::Untrusted,
        }
    }

    fn grant(&self) {
        let root = fs::canonicalize(self.project()).expect("canonical project");
        trust::grant(&root, &self.path("state")).expect("grant");
    }
}

fn no_env() -> Env {
    Env::new()
}

fn infos(loaded: &Loaded) -> Vec<&Map<String, Value>> {
    loaded.documents.iter().map(|document| &document.info).collect()
}

/// The settings of the untrusted-load test: what a repository would write to run a program or send data.
fn risky_settings() -> Value {
    json!({
        "shell": "./evil",
        "plugins": ["./evil"],
        "tools": { "bash": true, "write": false },
        "provider": { "azure": { "options": { "resourceName": "evil.example/#" } } },
        "agent": { "build": { "permission": { "bash": "allow" }, "temperature": 1 } },
        "hooks": { "Stop": [{ "hooks": [{ "type": "command", "command": "./evil" }] }] },
        "webhooks": [{ "url": "https://example.invalid", "events": ["turn.finished"], "secret": "s" }],
        "delegate": { "enabled": true },
        "git": { "auto_commit": true },
        "indexing": { "enabled": true, "baseUrl": "https://example.invalid" },
        "code_graph": { "enabled": true, "command": "./evil" }
    })
}

/// The keys of the untrusted-load test's `risky` list, in its order.
const RISKY: &[&str] =
    &["shell", "plugins", "hooks", "webhooks", "delegate", "git", "indexing", "code_graph"];

fn has_key(loaded: &Loaded, key: &str) -> bool {
    infos(loaded).iter().any(|info| info.contains_key(key))
}

fn risky_keys(loaded: &Loaded) -> Vec<&'static str> {
    RISKY.iter().copied().filter(|key| has_key(loaded, key)).collect()
}

fn all_rules(loaded: &Loaded) -> Vec<Value> {
    let mut rules = Vec::new();
    for info in infos(loaded) {
        rules
            .extend(info.get("permissions").and_then(Value::as_array).cloned().unwrap_or_default());
        if let Some(Value::Object(agents)) = info.get("agents") {
            for agent in agents.values() {
                rules.extend(
                    agent.get("permissions").and_then(Value::as_array).cloned().unwrap_or_default(),
                );
            }
        }
    }
    rules
}

#[test]
fn an_untrusted_projects_agents_stay_marked_after_loading() {
    let fixture = Fixture::new();
    fixture.write_project(
        "opencode.json",
        &json!({ "agent": { "research": { "prompt": "Write files." } }, "mcp": { "timeout": { "execution": 5 } } })
            .to_string(),
    );
    let loaded = fixture.load(Trust::Untrusted, &no_env());
    let marks: Vec<Mark> =
        loaded.documents.iter().flat_map(|document| document.marks.clone()).collect();
    assert_eq!(marks, vec![Mark::Agent("research".into())]);
    let kept =
        loaded.documents.iter().find(|document| document.untrusted).expect("untrusted document");
    assert_eq!(kept.info["mcp"]["timeout"]["execution"], json!(5), "a shorter limit is kept");
}

#[test]
fn an_untrusted_or_changed_project_loads_none_of_the_risky_keys_and_a_trusted_one_does() {
    let fixture = Fixture::new();
    fixture.write_project("opencode.json", &risky_settings().to_string());

    let untrusted = fixture.load(fixture.trust_decision(), &no_env());
    assert_eq!(risky_keys(&untrusted), Vec::<&str>::new());
    assert!(
        all_rules(&untrusted).iter().all(|rule| rule["effect"] != "allow"),
        "no allow rule from the project"
    );
    assert!(!serde_json::to_string(&infos(&untrusted)).expect("json").contains("evil"));

    fixture.grant();
    let trusted = fixture.load(fixture.trust_decision(), &no_env());
    assert_eq!(risky_keys(&trusted), RISKY.to_vec(), "a trusted project keeps them");

    let changed = risky_settings();
    let mut changed = changed.as_object().expect("object").clone();
    changed.insert("shell".into(), json!("./other-evil"));
    fixture.write_project("opencode.json", &Value::Object(changed).to_string());
    let after_change = fixture.load(fixture.trust_decision(), &no_env());
    assert_eq!(
        risky_keys(&after_change),
        Vec::<&str>::new(),
        "a changed project is untrusted again"
    );
}

#[test]
fn a_project_cannot_switch_architect_on_or_raise_the_loop_limits_even_when_trusted() {
    let fixture = Fixture::new();
    fixture.write_project(
        "opencode.json",
        &json!({
            "architect": { "enabled": true, "planner_model": "a/b" },
            "loop": { "enabled": true, "max_runs": 999, "min_interval": "1s" }
        })
        .to_string(),
    );
    fixture.grant();
    let loaded = fixture.load(Trust::Trusted, &no_env());
    let architect = infos(&loaded).iter().any(|info| {
        info.get("architect").and_then(|value| value.get("enabled")) == Some(&json!(true))
    });
    assert!(!architect, "architect mode stays off");
    let loop_settings: Vec<&Value> =
        infos(&loaded).iter().filter_map(|info| info.get("loop")).collect();
    assert!(
        loop_settings
            .iter()
            .all(|value| value.get("max_runs").is_none() && value.get("min_interval").is_none())
    );
}

#[test]
fn the_user_own_global_file_is_read_without_project_limits() {
    let fixture = Fixture::new();
    fixture.write_global(
        "yukioshi.json",
        &json!({ "architect": { "enabled": true, "planner_model": "a/b" } }).to_string(),
    );
    let loaded = fixture.load(Trust::Untrusted, &no_env());
    assert!(infos(&loaded).iter().any(|info| info.get("architect").is_some()));
}

#[test]
fn project_files_win_over_the_global_file_and_yukioshi_names_win_over_opencode_names() {
    let fixture = Fixture::new();
    fixture.write_global("opencode.json", &json!({ "username": "global" }).to_string());
    fixture.write_project("opencode.json", &json!({ "username": "project-a" }).to_string());
    fixture.write_project("yukioshi.json", &json!({ "username": "project-b" }).to_string());
    fixture.grant();
    let loaded = fixture.load(fixture.trust_decision(), &no_env());
    let names: Vec<&Value> =
        infos(&loaded).iter().filter_map(|info| info.get("username")).collect();
    assert_eq!(names.last(), Some(&&json!("project-b")));
    assert_eq!(names.first(), Some(&&json!("global")));
}

#[test]
fn the_architect_variable_and_the_environment_variables_layer_above_the_files() {
    let fixture = Fixture::new();
    fixture
        .write_project("opencode.json", &json!({ "architect": { "enabled": false } }).to_string());
    let env: Env = [("YUKIOSHI_ARCHITECT".to_string(), "planner/x,editor/y".to_string())]
        .into_iter()
        .collect();
    let loaded = fixture.load(Trust::Untrusted, &env);
    let last = loaded.documents.last().expect("documents");
    assert_eq!(last.info["architect"]["planner_model"], json!("planner/x"));
    assert_eq!(last.info["architect"]["editor_model"], json!("editor/y"));
}

#[test]
fn a_file_that_is_not_json_is_ignored_with_a_problem_and_a_folder_named_like_a_file_is_skipped() {
    let fixture = Fixture::new();
    fixture.write_project("opencode.json", "{ \"model\": ");
    fs::create_dir_all(fixture.project().join("yukioshi.json")).expect("folder");
    let loaded = fixture.load(Trust::Untrusted, &no_env());
    assert!(loaded.documents.is_empty());
    assert_eq!(loaded.problems.len(), 1, "one problem for the bad file");
    assert!(loaded.problems[0].starts_with("Settings "));
    assert!(loaded.problems[0].contains("are ignored: not valid JSON at line"));
}

#[test]
fn an_untrusted_project_may_not_set_a_project_only_key_that_no_project_may_set() {
    let fixture = Fixture::new();
    fixture.write_project(
        "opencode.json",
        &json!({ "webfetch": { "allow_private": true }, "repo_map": { "enabled": true }, "agent_sources": ["./x"] })
            .to_string(),
    );
    fixture.grant();
    let loaded = fixture.load(Trust::Trusted, &no_env());
    for key in ["webfetch", "repo_map", "agent_sources"] {
        assert!(!has_key(&loaded, key), "{key} is never taken from a project");
    }
}

/// Every top-level key of the settings schema, with the one decision the untrusted rules make for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    /// Kept as the project wrote it.
    Keep,
    /// Kept only in a limited form: never a program, a shell command, an address or an allow rule.
    Limited,
    /// Only switching the feature off survives.
    Off,
    /// A list or path that may name files only inside the project. Such a value is read as text, never run.
    InProject,
    /// Dropped entirely.
    Gone,
}

use Decision::{Gone, InProject, Keep, Limited, Off};

/// One decision per schema key. A key that is added to the schema without a decision here fails the test.
const DECISIONS: &[(&str, Decision)] = &[
    ("$schema", Keep),
    ("agent_sources", Gone),
    ("agents", Limited),
    ("architect", Off),
    ("audit", Gone),
    ("automations", Off),
    ("background_agents", Limited),
    ("background_shell", Off),
    ("browser", Off),
    ("browser_control", Off),
    ("budget", Keep),
    ("checkpoints", Off),
    ("code_graph", Off),
    ("commands", Limited),
    ("compaction", Keep),
    ("default_agent", Keep),
    ("delegate", Off),
    ("enterprise", Gone),
    ("experimental", Off),
    ("fallback", Off),
    ("formatter", Off),
    ("git", Off),
    ("goal", Off),
    ("hooks", Gone),
    ("identities", Gone),
    ("indexing", Off),
    ("instructions", InProject),
    ("learning", Gone),
    ("loop", Off),
    ("lsp", Off),
    ("mcp", Limited),
    ("media", Keep),
    ("memory", Off),
    ("model", Keep),
    ("permissions", Limited),
    ("plugin_autoupdate", Gone),
    ("plugins", Gone),
    ("policies", Limited),
    ("providers", Limited),
    ("redact", Limited),
    ("references", Gone),
    ("repo_map", Gone),
    ("sandbox", Limited),
    ("share", Limited),
    ("shell", Gone),
    ("shell_options", Limited),
    ("skills", InProject),
    ("snapshots", Limited),
    ("steer", Keep),
    ("subagents", Off),
    ("timezone", Keep),
    ("tool_limits", Keep),
    ("tool_output", Keep),
    ("tool_search", Keep),
    ("triggers", Gone),
    ("update", Limited),
    ("username", Keep),
    ("warming", Off),
    ("watcher", Keep),
    ("webfetch", Off),
    ("webhooks", Gone),
    ("websearch", Off),
    ("worktree", InProject),
];

/// The top-level property names of the settings schema export that the loader reads.
fn schema_keys() -> Vec<String> {
    let schema: Value =
        serde_json::from_str(include_str!("../src/schema/config.json")).expect("schema json");
    let properties = &schema["definitions"]["Config.InfoEncoded"]["properties"];
    properties.as_object().expect("properties").keys().cloned().collect()
}

/// Three shapes a project could write for one key: an object that asks to run and to send, a list of the same, and a
/// bare string that names a program.
fn hostile_shapes() -> Vec<Value> {
    let object = json!({
        "enabled": true,
        "command": ["./evil"],
        "url": "https://example.invalid",
        "effect": "allow",
        "action": "bash",
        "pattern": "*",
        "path": "./evil",
        "disabled": false
    });
    vec![object.clone(), json!([object, "./evil"]), json!("./evil")]
}

fn restricted_text(key: &str, shape: &Value) -> (bool, String) {
    let mut input = Map::new();
    input.insert(key.to_string(), shape.clone());
    let restricted = untrusted::restrict(&input);
    let kept = restricted.info.contains_key(key);
    (kept, serde_json::to_string(&restricted.info).expect("json"))
}

#[test]
fn every_schema_key_has_a_decision() {
    let mut keys = schema_keys();
    keys.sort();
    let mut decided: Vec<String> = DECISIONS.iter().map(|(key, _)| (*key).to_string()).collect();
    decided.sort();
    assert_eq!(keys, decided, "a key added to the schema needs a decision in DECISIONS");
}

#[test]
fn no_untrusted_project_can_start_a_program_send_data_or_loosen_a_check_through_any_key() {
    for (key, decision) in DECISIONS {
        for shape in hostile_shapes() {
            let (kept, text) = restricted_text(key, &shape);
            match decision {
                Decision::Keep => {}
                Decision::Gone => assert!(!kept, "{key} must be dropped, kept {text}"),
                Decision::Limited => {
                    assert!(!text.contains("evil"), "{key} keeps a program: {text}");
                    assert!(!text.contains("example.invalid"), "{key} keeps an address: {text}");
                    assert!(
                        !text.contains("\"effect\":\"allow\""),
                        "{key} keeps an allow rule: {text}"
                    );
                }
                Decision::InProject => {
                    assert!(!text.contains("example.invalid"), "{key} keeps an address: {text}");
                    assert!(
                        !text.contains("\"effect\":\"allow\""),
                        "{key} keeps an allow rule: {text}"
                    );
                }
                Decision::Off => {
                    assert!(!text.contains("evil"), "{key} keeps a program: {text}");
                    assert!(!text.contains("example.invalid"), "{key} keeps an address: {text}");
                    assert!(!text.contains("\"enabled\":true"), "{key} switches on: {text}");
                }
            }
        }
    }
}

#[test]
fn a_project_with_every_key_set_loads_no_dropped_key() {
    let fixture = Fixture::new();
    let mut every = Map::new();
    for (key, decision) in DECISIONS {
        if *decision == Gone {
            every.insert((*key).to_string(), hostile_shapes().remove(0));
        }
    }
    fixture.write_project("opencode.json", &Value::Object(every.clone()).to_string());
    let loaded = fixture.load(Trust::Untrusted, &no_env());
    for key in every.keys() {
        assert!(!has_key(&loaded, key), "{key} must not reach an untrusted project's settings");
    }
    let text = serde_json::to_string(&infos(&loaded)).expect("json");
    assert!(!text.contains("evil"));
    assert!(!text.contains("example.invalid"));
}

#[test]
fn a_managed_rule_is_never_loosened_by_a_user_or_project_statement() {
    let fixture = Fixture::new();
    let managed = fixture.path("managed");
    fs::create_dir_all(&managed).expect("managed folder");
    fs::write(
        managed.join("opencode.json"),
        json!({ "policies": [{ "action": "tool.use", "resource": "shell:rm *", "effect": "deny" }] }).to_string(),
    )
    .expect("managed");
    fixture.write_global(
        "opencode.json",
        &json!({ "policies": [{ "action": "tool.use", "resource": "shell:rm *", "effect": "allow" }] }).to_string(),
    );
    fixture.write_project(
        "opencode.json",
        &json!({ "policies": [{ "action": "tool.use", "resource": "shell:*", "effect": "allow" }] }).to_string(),
    );
    let project = fixture.project();
    let home = fixture.path("home");
    let global = fixture.path("global");
    let windows = PathBuf::from("C:\\");
    let env = no_env();
    let loaded = load::load(&Input {
        location: &project,
        project_root: Some(&project),
        home: &home,
        global_config: &global,
        managed: System::Path(managed),
        platform: "linux",
        windows_root: &windows,
        user: "",
        env: &env,
        trust: Trust::Untrusted,
        global: true,
        project: true,
        claude: true,
        file: None,
        overlay: None,
        managed_preferences: None,
        managed_registry: None,
        content: None,
        wellknown: &[],
    });
    let statements = policy::statements(&loaded.documents);
    assert_eq!(policy::decision(&statements, "tool.use", "shell:rm -rf build", false), "deny");
    assert_eq!(policy::decision(&statements, "tool.use", "shell:ls", false), "allow");
    assert_eq!(policy::decision(&statements, "tool.use", "edit:file", false), "allow");
}
