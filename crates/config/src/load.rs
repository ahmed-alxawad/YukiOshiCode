//! Loads every settings source of one session into one ordered list of documents. Port of `layer()` in
//! `packages/core/src/config.ts`, without the watchers, the integrations, the well-known sources and the inline
//! content, which belong to the caller.
//!
//! Sources, lowest priority first. Later documents win for every key they set:
//!
//! 1. Managed policies: the `policies` part of every managed document, in reverse order. They are evaluated first,
//!    so only the managed documents below can change what they decide.
//! 2. The global config folder (`opencode.*`, `yukioshi.*`), read without the project limits.
//! 3. The explicit file of the command line, then the files found from the project folder upwards, then the user's
//!    own `~/.opencode` and `~/.yukioshi` folders. A file outside the project's trust root is never restricted by
//!    the project's trust, so it is loaded as the user's own.
//! 4. The project folders, deepest last. Project folders rank above the global folder and the files above them.
//! 5. The overlay folder, when the caller turns it on. It is the user's own and is read without limits.
//! 6. The inline `YUKIOSHI_ARCHITECT` value, then the documented environment variables (`YUKIOSHI_*`).
//! 7. Managed settings: the system folder, then the macOS managed preferences, then the Windows registry. They
//!    load last, so they override everything.
//!
//! Each key merges by its own rule:
//! - Scalars and objects: the last document that sets the key wins. Settings nested in a key are not merged here
//!   unless the rule below says so.
//! - `experimental`: laid over the value of the earlier documents when the document is restricted, so a restricted
//!   file that switches one feature off does not reset the ones the user switched off before.
//! - `subagents` from the environment: the environment's switches are added to the subagent options the files set,
//!   and win only on the keys they name.
//! - `mcp.timeout.execution` of a restricted document may only be lowered, to the value set by the last unrestricted
//!   document that sets one, or to the default ceiling.
//! - Lists and rule sets (permissions, commands, providers, plugins) are read by their consumers from every
//!   document, in this order; this loader keeps the documents in order and does not join them.
//!
//! An untrusted project (`Trust::Untrusted`) may not set what runs a program, sends data somewhere, or weakens a
//! check. Its files go through `untrusted::restrict`: every setting without a rule is dropped. Its `{env:}` reads are
//! blank and its `{file:}` reads must stay inside the project folder. A trusted project goes through
//! `untrusted::project_always`, which still removes the settings that no project may set. Every project file, trusted
//! or not, loses the architect switch-on and the loop run limits (`withoutProjectCosts`).
//!
//! Output marks: an untrusted document keeps the list of agents and "ask" rules that came from it, so the
//! permission layer can tell them apart from the user's own.
//!
//! Reading a file that is missing or cannot be read adds nothing: the file sets no key and no problem is reported.
//! A file that is not JSON, or is rejected by the normalizer, is ignored with a problem for the user.
//!
//! The loader reads no environment variable itself: every value it needs comes in `Input`. The macOS managed
//! preferences (`plutil`) and the Windows registry are read by the caller, which passes their JSON text.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::discovery::{self, Options, Sources, System};
use crate::environment;
use crate::error::ConfigError;
use crate::jsonc;
use crate::normalize::{self, Kind, Normalized};
use crate::paths::{self, Env};
use crate::substitute::{self, Origin, ProjectScope};
use crate::untrusted::{self, Restricted};

/// Whether the project folder may set what only the user may. Decided by the caller, from `trust::status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    Untrusted,
}

/// Everything the loader needs from the outside. Nothing is read from the environment or the process.
#[derive(Debug, Clone)]
pub struct Input<'a> {
    /// The folder the session runs in.
    pub location: &'a Path,
    /// The repository root of the project, or `None` for the global project (its trust root is `location`).
    pub project_root: Option<&'a Path>,
    /// The user's home folder.
    pub home: &'a Path,
    /// The global config folder.
    pub global_config: &'a Path,
    /// Where the system config folder is, or that there is none.
    pub managed: System,
    /// The platform as Node names it: `linux`, `darwin` or `win32`.
    pub platform: &'a str,
    /// The drive Windows runs from, used for the system folder on Windows only.
    pub windows_root: &'a Path,
    /// The user's name, used for the per-user macOS managed preferences.
    pub user: &'a str,
    /// The environment variables, as the process had them.
    pub env: &'a Env,
    pub trust: Trust,
    /// Read the user's global sources and the home folders.
    pub global: bool,
    /// Read the project's folders and files.
    pub project: bool,
    /// Read the `.claude` folders.
    pub claude: bool,
    /// A settings file given on the command line.
    pub file: Option<&'a Path>,
    /// The overlay folder, when the caller turned the project overlay on.
    pub overlay: Option<&'a Path>,
    /// The macOS managed preference file that exists, and its content as JSON with the preference metadata removed.
    pub managed_preferences: Option<(&'a Path, &'a str)>,
    /// The Windows Group Policy registry value as JSON, when the caller read it.
    pub managed_registry: Option<&'a str>,
    /// Inline settings as JSON or JSONC text (`YUKIOSHI_CONFIG_CONTENT`), read by the caller.
    pub content: Option<&'a str>,
    /// Settings that well-known sources supplied. The caller fetched them and decided whether they may apply.
    pub wellknown: &'a [WellKnownSource<'a>],
}

/// The settings one well-known source supplied, as the caller fetched them.
#[derive(Debug, Clone, Copy)]
pub struct WellKnownSource<'a> {
    /// The origin the settings came from; it names them in problems.
    pub origin: &'a str,
    /// Whether the managed policies let this integration supply anything. When not, only its policies remain.
    pub allowed: bool,
    /// The configs of this source, each already a JSON value.
    pub configs: &'a [Value],
    /// The variables of the source's sign-in, which its `{env:}` references read.
    pub variables: &'a Env,
}

/// What a restricted document still carries from the untrusted project: an agent by name, or an "ask" rule.
#[derive(Debug, Clone, PartialEq)]
pub enum Mark {
    Agent(String),
    Question(Value),
}

/// One settings document, with the path it came from when it came from a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub path: Option<PathBuf>,
    pub info: Map<String, Value>,
    /// Whether the document came from an untrusted project and went through the restrictions.
    pub untrusted: bool,
    /// What the restrictions removed, with the value the project asked for.
    pub removed: Map<String, Value>,
    pub marks: Vec<Mark>,
}

/// A warning for the log, never for the user. It names the source and the setting, never a value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub source: String,
    pub path: String,
    pub kind: Kind,
    pub action: String,
}

/// The result of one load.
#[derive(Debug, Default)]
pub struct Loaded {
    /// Lowest priority first, as `Config.entries` returns them.
    pub documents: Vec<Document>,
    /// The folders and files that were looked at, with the overlay folder added when it was read.
    pub sources: Sources,
    /// What is wrong with a settings file, for the user. Each message names the file, never its contents.
    pub problems: Vec<String>,
    pub notes: Vec<Note>,
}

/// How a file of the project is loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// No project rule applies: the user's own files, the system folder, the overlay and the global folder.
    Plain,
    /// Inline settings of an untrusted project: restricted like its files, but its providers are its own.
    Inline,
    /// One of the user's own `~/.opencode` or `~/.yukioshi` files.
    Own,
    /// A file of a trusted project, inside its trust root.
    Trusted,
    /// A file of an untrusted project, or outside its trust root.
    Restricted,
}

/// The project a session belongs to, as the gates and the variable scopes see it.
struct Project {
    root: PathBuf,
    trusted: bool,
    own: Vec<PathBuf>,
    config_dir: PathBuf,
}

impl Project {
    fn new(input: &Input<'_>) -> Self {
        let root = trust_root(input.location, input.project_root);
        Self {
            root: paths::real_path(&root),
            trusted: input.trust == Trust::Trusted,
            own: [".opencode", ".yukioshi"]
                .iter()
                .map(|name| paths::real_path(&input.home.join(name)))
                .collect(),
            config_dir: paths::real_path(input.global_config),
        }
    }

    fn is_own(&self, resolved: &Path) -> bool {
        self.own.iter().any(|dir| paths::contains(dir, resolved))
    }

    fn inside(&self, resolved: &Path) -> bool {
        paths::contains(&self.root, resolved)
    }

    /// The gate of one file. Anything that is not the user's own and not inside a trusted root is restricted.
    fn gate(&self, file: &Path) -> Gate {
        let resolved = paths::real_path(file);
        if self.is_own(&resolved) {
            Gate::Own
        } else if self.trusted && self.inside(&resolved) {
            Gate::Trusted
        } else {
            Gate::Restricted
        }
    }

    /// The project scope of a file's variables. The user's own files and the global folder have none.
    fn scope(&self, file: &Path) -> Option<ProjectScope> {
        let resolved = paths::real_path(file);
        if self.is_own(&resolved)
            || paths::contains(&self.config_dir, &resolved)
            || !self.inside(&resolved)
        {
            return None;
        }
        Some(ProjectScope { root: self.root.clone(), trusted: self.trusted })
    }
}

/// The folder whose trust covers a project: the repository root when there is one, otherwise the folder itself.
/// The file system root is never a repository.
pub fn trust_root(directory: &Path, repository: Option<&Path>) -> PathBuf {
    match repository {
        Some(repo) if repo.parent().is_some() => repo.to_path_buf(),
        _ => directory.to_path_buf(),
    }
}

/// Loads every source of one session. Reading and parsing never fail: a source that cannot be used is reported
/// in `problems` or `notes` and contributes nothing.
pub fn load(input: &Input<'_>) -> Loaded {
    let sources = discovery::discover(&discovery_options(input));
    let mut loader =
        Loader { input, project: Project::new(input), problems: Vec::new(), notes: Vec::new() };
    loader.run(sources)
}

fn discovery_options(input: &Input<'_>) -> Options {
    Options {
        start: input.location.to_path_buf(),
        home: input.home.to_path_buf(),
        global_config: input.global_config.to_path_buf(),
        system: input.managed.clone(),
        platform: input.platform.to_string(),
        windows_root: input.windows_root.to_path_buf(),
        global: input.global,
        project: input.project,
        claude: input.claude,
        file: input.file.map(Path::to_path_buf),
        user: input.user.to_string(),
    }
}

/// The state of one load: the input, the project and the problems found so far.
struct Loader<'a, 'b> {
    input: &'b Input<'a>,
    project: Project,
    problems: Vec<String>,
    notes: Vec<Note>,
}

impl Loader<'_, '_> {
    /// The documents in priority order, then the restrictions that depend on the whole list.
    /// The files are read in the order of the TypeScript loader, so the problems come out in the same order.
    fn run(&mut self, mut sources: Sources) -> Loaded {
        let direct = self.direct(&sources);
        let explicit = self.explicit(&sources);
        let content = self.inline_content();
        let architect = self.architect_flag();
        let (policies, managed_settings) = self.managed(&sources);
        let global = self.global(&sources);
        let project = self.project_folders(&sources);
        let wellknown = self.wellknown();
        let mut below = policies;
        below.extend(wellknown);
        below.extend(global);
        below.extend(explicit);
        below.extend(direct);
        below.extend(project);
        let environment = self.environment_document(&below, &architect);
        let overlay = self.overlay(&mut sources);
        let mut documents = below;
        documents.extend(overlay);
        documents.extend(content);
        documents.extend(architect);
        documents.extend(environment);
        documents.extend(managed_settings);
        apply_user_limits(&mut documents);
        Loaded {
            documents,
            sources,
            problems: std::mem::take(&mut self.problems),
            notes: std::mem::take(&mut self.notes),
        }
    }

    /// Managed settings, split into their policies (first, reversed) and the settings (last).
    fn managed(&mut self, sources: &Sources) -> (Vec<Document>, Vec<Document>) {
        let mut documents = Vec::new();
        if let Some(system) = sources.system.as_ref().filter(|entry| entry.present) {
            documents.extend(self.directory(&system.path, Gate::Plain));
        }
        if let (true, Some((plist, text))) =
            (sources.preferences.is_some(), self.input.managed_preferences)
        {
            let dir = plist.parent().unwrap_or(plist);
            documents.extend(self.virtual_document(text, &plist.display().to_string(), dir));
        }
        if let (true, Some(text)) = (sources.registry, self.input.managed_registry) {
            let dir = discovery::system_directory(self.input.platform, self.input.windows_root);
            documents.extend(self.virtual_document(text, discovery::REGISTRY_KEY, &dir));
        }
        let policies = documents
            .iter()
            .filter(|document| document.info.contains_key("policies"))
            .map(|document| Document {
                path: document.path.clone(),
                info: Map::from_iter([("policies".to_string(), document.info["policies"].clone())]),
                untrusted: false,
                removed: Map::new(),
                marks: Vec::new(),
            })
            .rev()
            .collect();
        let settings = documents
            .into_iter()
            .map(|mut document| {
                document.info.remove("policies");
                document
            })
            .collect();
        (policies, settings)
    }

    fn global(&mut self, sources: &Sources) -> Vec<Document> {
        match &sources.global {
            Some(global) => self.directory(global, Gate::Plain),
            None => Vec::new(),
        }
    }

    fn explicit(&mut self, sources: &Sources) -> Vec<Document> {
        let Some(file) = &sources.explicit else { return Vec::new() };
        let gate = if self.project.inside(&paths::real_path(file)) {
            self.project.gate(file)
        } else {
            Gate::Plain
        };
        self.load_file(file, gate).into_iter().collect()
    }

    /// Each direct file has its own gate; a project's own file may not lose its architect or loop settings.
    fn direct(&mut self, sources: &Sources) -> Vec<Document> {
        let mut documents = Vec::new();
        for file in &sources.direct {
            let gate = self.project.gate(file);
            if let Some(mut document) = self.load_file(file, gate) {
                if gate != Gate::Own {
                    without_project_costs(&mut document);
                }
                documents.push(document);
            }
        }
        documents
    }

    fn project_folders(&mut self, sources: &Sources) -> Vec<Document> {
        let mut documents = Vec::new();
        for root in sources.project.iter().filter(|entry| entry.present) {
            let gate = self.project.gate(&root.path.join("opencode.json"));
            for mut document in self.directory(&root.path, gate) {
                if gate != Gate::Own {
                    without_project_costs(&mut document);
                }
                documents.push(document);
            }
        }
        documents
    }

    /// Adds the overlay folder, when the caller turned it on and it exists, and lists it in the sources.
    fn overlay(&mut self, sources: &mut Sources) -> Vec<Document> {
        let Some(overlay) = self.input.overlay else { return Vec::new() };
        let present = paths::is_dir(overlay);
        sources.project.push(discovery::Entry { path: overlay.to_path_buf(), present });
        if present { self.directory(overlay, Gate::Plain) } else { Vec::new() }
    }

    /// The inline settings. A trusted project's inline settings are read as the user's own; otherwise they are restricted.
    fn inline_content(&mut self) -> Vec<Document> {
        let Some(text) = self.input.content else { return Vec::new() };
        let gate = if self.project.trusted { Gate::Plain } else { Gate::Inline };
        let location = self.input.location;
        self.virtual_document_with(text, "YUKIOSHI_CONFIG_CONTENT", location, self.input.env, gate)
    }

    /// The settings each well-known source supplied. A source the managed policies do not allow keeps its policies only.
    fn wellknown(&mut self) -> Vec<Document> {
        let mut documents = Vec::new();
        for source in self.input.wellknown {
            for config in source.configs {
                let text = config.to_string();
                for mut document in self.virtual_document_with(
                    &text,
                    source.origin,
                    Path::new(source.origin),
                    source.variables,
                    Gate::Plain,
                ) {
                    if !source.allowed {
                        document.info.retain(|key, _| key == "policies");
                    }
                    documents.push(document);
                }
            }
        }
        documents
    }

    /// The `--architect` value: `<planner>[,<editor>]`, read as the user's own command line.
    fn architect_flag(&mut self) -> Vec<Document> {
        let Some(value) =
            self.input.env.get("YUKIOSHI_ARCHITECT").filter(|value| !value.is_empty())
        else {
            return Vec::new();
        };
        let text = serde_json::json!({ "architect": architect_from_flag(value) }).to_string();
        self.virtual_document(&text, "YUKIOSHI_ARCHITECT", self.input.location)
    }

    /// The documented environment variables as one document, with the subagent switches laid over the files'.
    fn environment_document(
        &mut self,
        below: &[Document],
        architect: &[Document],
    ) -> Vec<Document> {
        let settings = environment::from_environment(self.input.env);
        for message in settings.errors {
            self.notes.push(Note {
                source: "environment".into(),
                path: "$".into(),
                kind: Kind::Invalid,
                action: message,
            });
        }
        if settings.config.is_empty() {
            return Vec::new();
        }
        let mut config = settings.config;
        if let Some(Value::Object(switches)) = config.get("subagents").cloned() {
            let mut merged = latest_object(below.iter().chain(architect), "subagents");
            merged.extend(switches);
            config.insert("subagents".into(), Value::Object(merged));
        }
        let text = Value::Object(config).to_string();
        self.virtual_document(&text, "environment", self.input.location)
    }

    /// The files of one folder, in the order of `discovery::NAMES`, each with the same gate.
    fn directory(&mut self, directory: &Path, gate: Gate) -> Vec<Document> {
        let mut documents = Vec::new();
        for name in discovery::NAMES {
            if let Some(document) = self.load_file(&directory.join(name), gate) {
                documents.push(document);
            }
        }
        documents
    }

    /// Reads one file, substitutes its variables under the project scope, then parses and gates it.
    fn load_file(&mut self, file: &Path, gate: Gate) -> Option<Document> {
        let text = paths::read_text(file).ok()?;
        let scope = self.project.scope(file);
        let reference = substitute::Input {
            text: &text,
            origin: Origin::File(file),
            env: self.input.env,
            project: scope.as_ref(),
            home: Some(self.input.home),
        };
        let source = file.display().to_string();
        for target in substitute::missing_files(&reference) {
            self.problems.push(format!(
                "Settings {source} name a file that is missing or unreadable: {}. That value is empty.",
                target.display()
            ));
        }
        let substituted = substitute::substitute(reference);
        self.parse(&substituted, &source, Some(file.to_path_buf()), gate)
    }

    /// Text that has no file: managed preferences, the registry, the environment and the `--architect` value.
    fn virtual_document(&mut self, text: &str, source: &str, dir: &Path) -> Vec<Document> {
        let env = self.input.env;
        self.virtual_document_with(text, source, dir, env, Gate::Plain)
    }

    /// Like `virtual_document`, with the variables and the gate given.
    fn virtual_document_with(
        &mut self,
        text: &str,
        source: &str,
        dir: &Path,
        env: &Env,
        gate: Gate,
    ) -> Vec<Document> {
        let substituted = substitute::substitute(substitute::Input {
            text,
            origin: Origin::Virtual { source, dir },
            env,
            project: None,
            home: Some(self.input.home),
        });
        self.parse(&substituted, source, None, gate).into_iter().collect()
    }

    /// Parses and normalizes one text, then applies its gate and marks what an untrusted project still carries.
    fn parse(
        &mut self,
        text: &str,
        source: &str,
        path: Option<PathBuf>,
        gate: Gate,
    ) -> Option<Document> {
        let value = match jsonc::parse(text) {
            Ok(value) => value,
            Err(ConfigError::Jsonc { line, column }) => {
                self.problems.push(format!(
                    "Settings {source} are ignored: not valid JSON at line {line}, column {column}."
                ));
                self.note(source, "$", Kind::Invalid, "rejected malformed JSON or JSONC document");
                return None;
            }
            Err(_) => {
                self.note(source, "$", Kind::Invalid, "rejected malformed JSON or JSONC document");
                return None;
            }
        };
        let encoded = match normalize::normalize(&value) {
            Normalized::Rejected { diagnostics } => {
                self.report(source, &diagnostics);
                return None;
            }
            Normalized::Normalized { mut encoded, diagnostics } => {
                self.report(source, &diagnostics);
                encoded.retain(|key, _| is_setting(key));
                encoded
            }
        };
        let (info, removed, untrusted) = apply_gate(gate, encoded);
        if !removed.is_empty() {
            self.note(
                source,
                "$",
                Kind::Removed,
                "project settings are disabled until this project is trusted",
            );
        }
        let marks = if untrusted { marks_of(&info) } else { Vec::new() };
        Some(Document { path, info, untrusted, removed, marks })
    }

    fn report(&mut self, source: &str, diagnostics: &[normalize::Diagnostic]) {
        for diagnostic in diagnostics {
            let path = match diagnostic.path.first().map(String::as_str) {
                Some("$") | None => "$".to_string(),
                Some(_) => format!("$.{}", diagnostic.path.join(".")),
            };
            self.note(source, &path, diagnostic.kind, &diagnostic.message);
        }
        let architect_invalid = diagnostics.iter().any(|item| {
            item.kind == Kind::Invalid && item.path.first().map(String::as_str) == Some("architect")
        });
        if architect_invalid {
            self.problems.push(format!(
                "The architect settings in {source} are ignored: check that planner_model and editor_model look like \"provider/model\". Architect mode does not use this file."
            ));
        }
    }

    fn note(&mut self, source: &str, path: &str, kind: Kind, action: &str) {
        self.notes.push(Note {
            source: source.to_string(),
            path: path.to_string(),
            kind,
            action: action.to_string(),
        });
    }
}

/// Whether a top-level key is a setting of the schema. The TypeScript loader decodes each document with the schema,
/// which drops any other key without a word, so a document keeps only these.
fn is_setting(key: &str) -> bool {
    static KEYS: std::sync::OnceLock<std::collections::BTreeSet<String>> =
        std::sync::OnceLock::new();
    KEYS.get_or_init(|| {
        let schema: Value =
            serde_json::from_str(include_str!("schema/config.json")).unwrap_or(Value::Null);
        schema["definitions"]["Config.InfoEncoded"]["properties"]
            .as_object()
            .map(|properties| properties.keys().cloned().collect())
            .unwrap_or_default()
    })
    .contains(key)
}

/// Splits `<planner>[,<editor>]` the way the TypeScript loader does: the editor is left out when it is empty.
fn architect_from_flag(value: &str) -> Value {
    let mut parts = value.split(',');
    let planner = parts.next().unwrap_or_default();
    let editor = parts.next().unwrap_or_default();
    let mut architect = Map::new();
    architect.insert("enabled".into(), Value::Bool(true));
    architect.insert("planner_model".into(), Value::String(planner.to_string()));
    if !editor.is_empty() {
        architect.insert("editor_model".into(), Value::String(editor.to_string()));
    }
    Value::Object(architect)
}

/// The gate's effect on one normalized document: what it keeps, what it removed, and whether it is restricted.
fn apply_gate(
    gate: Gate,
    encoded: Map<String, Value>,
) -> (Map<String, Value>, Map<String, Value>, bool) {
    match gate {
        Gate::Plain | Gate::Own => (encoded, Map::new(), false),
        Gate::Inline => {
            let providers = encoded.get("providers").cloned();
            let Restricted { mut info, mut removed } = untrusted::restrict(&encoded);
            removed.remove("providers");
            if let Some(providers) = providers {
                info.insert("providers".into(), providers);
            }
            (info, removed, true)
        }
        Gate::Trusted => (untrusted::project_always(&encoded), Map::new(), false),
        Gate::Restricted => {
            let Restricted { info, removed } = untrusted::restrict(&encoded);
            (info, removed, true)
        }
    }
}

/// A project file may not switch the architect mode on, and may not raise the loop's run limit or shorten its
/// interval. Switching the architect mode off is allowed.
fn without_project_costs(document: &mut Document) {
    if let Some(architect) = document.info.get("architect").cloned() {
        if architect.get("enabled") == Some(&Value::Bool(false)) {
            document.info.insert("architect".into(), serde_json::json!({ "enabled": false }));
        } else {
            document.info.remove("architect");
        }
    }
    if let Some(Value::Object(loop_settings)) = document.info.get_mut("loop") {
        loop_settings.remove("max_runs");
        loop_settings.remove("min_interval");
    }
}

/// The user's own limit on a tool call's execution time: the last document that is not restricted and sets one.
fn user_execution_ceiling(documents: &[Document]) -> Option<f64> {
    documents
        .iter()
        .rev()
        .filter(|document| !is_restricted_file(document))
        .find_map(|document| execution_of(document))
        .and_then(|value| value.as_f64())
}

/// A restricted file. TypeScript limits the tool call time by file path only, so inline settings, which have no path,
/// count as the user's own for that limit even though they are restricted for the experimental switches.
fn is_restricted_file(document: &Document) -> bool {
    document.untrusted && document.path.is_some()
}

fn execution_of(document: &Document) -> Option<&Value> {
    document.info.get("mcp")?.get("timeout")?.get("execution")
}

/// A restricted document may only lower its tool call limit compared with the user's own documents.
fn apply_user_limits(documents: &mut [Document]) {
    let ceiling = user_execution_ceiling(documents);
    for document in documents.iter_mut().filter(|document| is_restricted_file(document)) {
        let info = std::mem::take(&mut document.info);
        document.info = untrusted::lower_execution(info, ceiling);
    }
    layer_experimental(documents);
}

/// `experimental` of a restricted document is laid over the value of the earlier documents.
fn layer_experimental(documents: &mut [Document]) {
    let mut earlier: Map<String, Value> = Map::new();
    for document in documents.iter_mut() {
        let Some(Value::Object(own)) = document.info.get("experimental").cloned() else { continue };
        let next = if document.untrusted {
            let mut merged = earlier.clone();
            merged.extend(own);
            merged
        } else {
            own
        };
        document.info.insert("experimental".into(), Value::Object(next.clone()));
        earlier = next;
    }
}

/// The last object that the documents set for a key, as the environment's subagent switches see it.
fn latest_object<'a>(
    documents: impl DoubleEndedIterator<Item = &'a Document>,
    key: &str,
) -> Map<String, Value> {
    documents
        .rev()
        .find_map(|document| match document.info.get(key) {
            Some(Value::Object(object)) => Some(object.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The agents and "ask" rules of a restricted document, which the permission layer reads as questions.
fn marks_of(info: &Map<String, Value>) -> Vec<Mark> {
    let mut marks = Vec::new();
    let agents = match info.get("agents") {
        Some(Value::Object(agents)) => agents,
        _ => return marks,
    };
    for name in agents.keys() {
        marks.push(Mark::Agent(name.clone()));
    }
    let mut rulesets: Vec<&Value> = info.get("permissions").into_iter().collect();
    rulesets.extend(agents.values().filter_map(|agent| agent.get("permissions")));
    for ruleset in rulesets {
        for rule in ruleset.as_array().into_iter().flatten() {
            if rule.get("effect").and_then(Value::as_str) == Some("ask") {
                marks.push(Mark::Question(rule.clone()));
            }
        }
    }
    marks
}
