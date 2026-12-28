//! Hard safety blocks. They run before any configured rule, saved approval or mode, and no rule can override them.
//!
//! They stop a handful of unconditionally dangerous actions: reads and writes of secrets, of the global config and of
//! shell startup files, and destructive shell commands. The shell matcher recognizes only narrow, overtly destructive
//! forms: a false negative is accepted over a false positive. It is a backstop, not the main review.
//!
//! A path that cannot be read as one of the known forms is not a match here: the check only refuses what it can see.
//! The caller still asks about everything else.

use std::sync::LazyLock;

use regex::Regex;

use crate::js;

/// The reason a request is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub reason: String,
}

/// Runs the hard blocks on a request. `None` when no block applies.
pub fn check(action: &str, resources: &[&str]) -> Option<Verdict> {
    if PATH_ACTIONS.contains(&action) {
        for resource in resources {
            if is_protected_path(resource) {
                return Some(Verdict {
                    reason: format!("refusing to access protected path: {resource}"),
                });
            }
        }
    }
    if action == "bash" || action == "shell" {
        for resource in resources {
            if is_destructive_command(resource) {
                return Some(Verdict {
                    reason: format!("refusing to run a destructive command: {resource}"),
                });
            }
        }
    }
    None
}

const PATH_ACTIONS: [&str; 4] = ["read", "edit", "write", "apply_patch"];

// Path segments that hold repository or key material, in canonical form.
const PROTECTED_PATH_SEGMENTS: [&str; 5] = [".git", ".ssh", ".gnupg", ".aws", ".kube"];

const SHELL_STARTUP_FILE_NAMES: [&str; 9] = [
    ".bashrc",
    ".bash_profile",
    ".bash_login",
    ".profile",
    ".zshrc",
    ".zprofile",
    ".zshenv",
    ".zlogin",
    "microsoft.powershell_profile.ps1",
];

static PROTECTED_FILE_NAMES: LazyLock<Vec<Option<Regex>>> = LazyLock::new(|| {
    [
        r"^\.npmrc$",
        r"^\.netrc$",
        r"^\.pgpass$",
        r"^credentials(\.json)?$",
        r"^application_default_credentials\.json$",
        r"^id_rsa(\.pub)?$",
        r"^id_ed25519(\.pub)?$",
        r"^id_ecdsa(\.pub)?$",
        r"\.pem$",
        r"\.p12$",
        r"\.pfx$",
        r"\.keychain(-db)?$",
        r"^shadow$",
    ]
    .iter()
    .map(|pattern| Regex::new(pattern).ok())
    .collect()
});

static ENV_FILE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^\.env(?:\.{}+)?$", js::DOT)).ok());
static ENV_TEMPLATE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\.(?:example|sample|template|dist)$").ok());
static GCLOUD_DATABASE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:credentials|access_tokens)\.db$").ok());
static SERVICE_REGISTRATION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^service(?:-{}*)?\.json$", js::DOT)).ok());

fn is(pattern: &LazyLock<Option<Regex>>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|regex| regex.is_match(text))
}

// A path outside the project: absolute, a UNC path, a drive path, or a relative path that climbs out of it.
fn is_outside_project(resource: &str) -> bool {
    let normalized = resource.replace('\\', "/");
    let relative = strip_dot_slashes(&normalized);
    normalized.starts_with('/')
        || normalized.starts_with("//")
        || is_drive_path(&normalized)
        || relative == ".."
        || relative.starts_with("../")
}

// `[a-z]:/` with the ASCII letters of the `i` flag: a drive letter, a colon and a slash.
fn is_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

// `^(?:\./)+` removed from the front of a path.
fn strip_dot_slashes(text: &str) -> &str {
    let mut rest = text;
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    rest
}

fn is_shell_startup_path(normalized: &str, segments: &[String]) -> bool {
    if !is_outside_project(normalized) {
        return false;
    }
    let base = segments.last().map_or(normalized, String::as_str).to_lowercase();
    if SHELL_STARTUP_FILE_NAMES.contains(&base.as_str()) {
        return true;
    }
    normalized.to_lowercase().ends_with("/fish/config.fish")
}

// Google Cloud CLI sign-ins keep refresh tokens for the whole Google Cloud account in these files.
fn is_gcloud_credential_path(segments: &[String]) -> bool {
    let Some(index) = segments.iter().position(|segment| segment.to_lowercase() == "gcloud") else {
        return false;
    };
    let rest = &segments[index + 1..];
    if rest.first().map(String::as_str) == Some("legacy_credentials") {
        return true;
    }
    rest.len() == 1 && is(&GCLOUD_DATABASE, &rest[0])
}

// The config and trust store of YukiOshi, and the registration of its local server, decide what runs unasked. Global
// skills stay readable: a loaded skill points the agent at the files beside it.
fn is_own_config_path(segments: &[String]) -> bool {
    let config = segments.iter().enumerate().position(|(index, segment)| {
        segment == "yukioshi" && index > 0 && segments[index - 1] == ".config"
    });
    if let Some(config) = config {
        let next = segments.get(config + 1).map_or("", String::as_str);
        return !matches!(next, "skill" | "skills");
    }
    let Some(base) = segments.last() else {
        return false;
    };
    if segments.len() < 2 || segments[segments.len() - 2] != "yukioshi" {
        return false;
    }
    let state_folder = segments.len() >= 3 && segments[segments.len() - 3] == "state";
    if state_folder && is(&SERVICE_REGISTRATION, base) {
        return true;
    }
    base == "project-trust.json" || base == "auth.json"
}

// Windows and macOS resolve names without case, and Windows drops trailing dots and spaces (`.ssh.` and `.SSH ` are
// `.ssh`), so a segment is compared in a canonical form. A segment of only dots is kept as it is.
fn canonical_segment(segment: &str) -> String {
    if !segment.is_empty() && segment.bytes().all(|b| b == b'.') {
        return segment.to_string();
    }
    segment.trim_end_matches(['.', ' ']).to_lowercase()
}

fn is_protected_path(resource: &str) -> bool {
    let normalized = resource.replace('\\', "/");
    let segments: Vec<String> = normalized
        .split('/')
        .map(canonical_segment)
        .filter(|segment| !segment.is_empty())
        .collect();
    if segments.iter().any(|segment| PROTECTED_PATH_SEGMENTS.contains(&segment.as_str())) {
        return true;
    }
    let base = segments.last().map_or(normalized.as_str(), String::as_str);
    if is(&ENV_FILE, base) {
        return !is(&ENV_TEMPLATE, base);
    }
    if PROTECTED_FILE_NAMES
        .iter()
        .any(|pattern| pattern.as_ref().is_some_and(|regex| regex.is_match(base)))
    {
        return true;
    }
    if is_gcloud_credential_path(&segments) || is_own_config_path(&segments) {
        return true;
    }
    is_shell_startup_path(&normalized, &segments)
}

// ---- shell commands ----

/// A word of a command line, as the destructive-command matcher reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct GuardWord {
    value: String,
    /// No quote, escape or substitution was part of the word, so the value is what the shell passes.
    plain: bool,
    /// Part of the word was single-quoted, so `$` inside it does not expand.
    single_quoted: bool,
}

#[derive(Debug)]
struct ParsedCommand {
    words: Vec<GuardWord>,
    /// The separator that ends the command: `|`, `||`, `;`, `&&`, `&`, or a newline. `None` at the end of the text.
    separator: Option<String>,
}

#[derive(Debug, Default)]
struct WordBuild {
    value: String,
    plain: bool,
    single_quoted: bool,
    started: bool,
}

impl WordBuild {
    fn new() -> Self {
        Self { plain: true, ..Self::default() }
    }

    fn take_into(&mut self, words: &mut Vec<GuardWord>) {
        if !self.started {
            return;
        }
        let finished = std::mem::replace(self, Self::new());
        words.push(GuardWord {
            value: finished.value,
            plain: finished.plain,
            single_quoted: finished.single_quoted,
        });
    }
}

struct Scanner {
    chars: Vec<char>,
    commands: Vec<ParsedCommand>,
}

impl Scanner {
    fn at(&self, index: usize) -> Option<char> {
        self.chars.get(index).copied()
    }

    fn finish_command(
        &mut self,
        words: &mut Vec<GuardWord>,
        word: &mut WordBuild,
        separator: Option<String>,
    ) {
        word.take_into(words);
        if !words.is_empty() {
            self.commands.push(ParsedCommand { words: std::mem::take(words), separator });
        }
    }

    // Reads commands until `terminator` (a `)` or a backtick inside a substitution) or the end of the text, and returns
    // the position after it. A substitution is read as its own command list.
    fn parse(&mut self, start: usize, terminator: Option<char>) -> usize {
        let mut index = start;
        let mut words: Vec<GuardWord> = Vec::new();
        let mut word = WordBuild::new();
        let mut quote: Option<char> = None;
        while index < self.chars.len() {
            let ch = self.chars[index];
            if quote == Some('\'') {
                if ch == '\'' {
                    quote = None;
                } else {
                    word.value.push(ch);
                }
                index += 1;
                continue;
            }
            if quote == Some('"') {
                index = self.double_quoted_char(index, &mut word, &mut quote);
                continue;
            }
            if terminator == Some(ch) {
                self.finish_command(&mut words, &mut word, None);
                return index + 1;
            }
            index = self.unquoted_char(index, ch, &mut words, &mut word, &mut quote);
        }
        self.finish_command(&mut words, &mut word, None);
        index
    }

    fn double_quoted_char(
        &mut self,
        index: usize,
        word: &mut WordBuild,
        quote: &mut Option<char>,
    ) -> usize {
        let ch = self.chars[index];
        if ch == '"' {
            *quote = None;
            return index + 1;
        }
        if ch == '\\' {
            if let Some(escaped) = self.at(index + 1) {
                word.value.push(escaped);
            }
            word.plain = false;
            word.started = true;
            return index + 2;
        }
        if ch == '$' && self.at(index + 1) == Some('(') {
            word.plain = false;
            word.started = true;
            return self.parse(index + 2, Some(')'));
        }
        if ch == '`' {
            word.plain = false;
            word.started = true;
            return self.parse(index + 1, Some('`'));
        }
        word.value.push(ch);
        word.plain = false;
        word.started = true;
        index + 1
    }

    fn unquoted_char(
        &mut self,
        index: usize,
        ch: char,
        words: &mut Vec<GuardWord>,
        word: &mut WordBuild,
        quote: &mut Option<char>,
    ) -> usize {
        if ch == '\'' || ch == '"' {
            *quote = Some(ch);
            if ch == '\'' {
                word.single_quoted = true;
            }
            word.plain = false;
            word.started = true;
            return index + 1;
        }
        if ch == '\\' {
            if let Some(escaped) = self.at(index + 1) {
                word.value.push(escaped);
            }
            word.plain = false;
            word.started = true;
            return index + 2;
        }
        if ch == '$' && self.at(index + 1) == Some('(') {
            word.plain = false;
            word.started = true;
            return self.parse(index + 2, Some(')'));
        }
        if ch == '`' {
            word.plain = false;
            word.started = true;
            return self.parse(index + 1, Some('`'));
        }
        if ch == '\n' {
            self.finish_command(words, word, Some("\n".to_string()));
            return index + 1;
        }
        if js::is_space(ch) {
            word.take_into(words);
            return index + 1;
        }
        if ch == ';' || ch == '|' || ch == '&' {
            let doubled = self.at(index + 1) == Some(ch);
            let separator: String =
                if doubled { [ch, ch].iter().collect() } else { ch.to_string() };
            self.finish_command(words, word, Some(separator));
            return index + if doubled { 2 } else { 1 };
        }
        word.value.push(ch);
        word.started = true;
        index + 1
    }
}

// The commands of a command line, in order. Substitutions are read as commands of their own.
fn parsed_shell_commands(source: &str) -> Vec<ParsedCommand> {
    let mut scanner = Scanner { chars: source.chars().collect(), commands: Vec::new() };
    scanner.parse(0, None);
    scanner.commands
}

const SUDO_OPTIONS_WITH_ARGUMENT: [&str; 21] = [
    "-C",
    "-D",
    "-R",
    "-T",
    "-g",
    "-h",
    "-p",
    "-r",
    "-t",
    "-u",
    "-U",
    "--chdir",
    "--close-from",
    "--command-timeout",
    "--group",
    "--host",
    "--other-user",
    "--prompt",
    "--role",
    "--type",
    "--user",
];
const SUDO_SHORT_OPTIONS_WITH_ARGUMENT: [char; 11] =
    ['C', 'D', 'R', 'T', 'g', 'h', 'p', 'r', 't', 'u', 'U'];

// The index, within the words after `sudo`, of the program it runs, or `None` when the options hide it.
fn sudo_command_index(words: &[GuardWord]) -> Option<usize> {
    let mut index = 1;
    while index < words.len() {
        let option = words[index].value.as_str();
        if option == "--" {
            return (index + 1 < words.len()).then_some(index + 1);
        }
        if !option.starts_with('-') || option == "-" {
            return Some(index);
        }
        let name = option_name(option);
        if SUDO_OPTIONS_WITH_ARGUMENT.contains(&name) && !option.contains('=') {
            index += 2;
            continue;
        }
        if !option.starts_with("--") && short_options_take_argument_last(option) {
            index += 2;
            continue;
        }
        index += 1;
    }
    None
}

// True when a group of short options ends in one that takes an argument, so the next word is that argument. The
// position is a count of characters, while the length is counted in UTF-16 units, as the TypeScript compares them.
fn short_options_take_argument_last(option: &str) -> bool {
    let flags = &option[1..];
    let argument_at =
        flags.chars().position(|flag| SUDO_SHORT_OPTIONS_WITH_ARGUMENT.contains(&flag));
    match argument_at {
        Some(at) => at + 1 == js::utf16_len(flags),
        None => false,
    }
}

// The option name before any `=`.
fn option_name(option: &str) -> &str {
    match option.find('=') {
        Some(at) => &option[..at],
        None => option,
    }
}

fn program_name(word: &GuardWord) -> String {
    let normalized = word.value.replace('\\', "/");
    let last = normalized.rsplit('/').next().unwrap_or("");
    last.to_lowercase()
}

fn is_assignment(text: &str) -> bool {
    static PATTERN: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new("^[A-Za-z_][A-Za-z0-9_]*=").ok());
    is(&PATTERN, text)
}

// Wrappers that run the next word as a program without changing what it does.
const TRANSPARENT_WRAPPERS: [&str; 8] =
    ["env", "command", "nohup", "time", "exec", "nice", "timeout", "busybox"];
const TIMEOUT_OPTIONS_WITH_ARGUMENT: [&str; 4] = ["-k", "-s", "--kill-after", "--signal"];

/// The program a simple command runs, and its index in the command. `None` when the words do not name one.
fn executable(command: &[GuardWord]) -> Option<(String, usize)> {
    let mut index = 0;
    // Assignments, transparent wrappers and sudo come before the program. The count is bounded like the TypeScript's.
    for _ in 0..16 {
        let Some(word) = command.get(index) else {
            break;
        };
        if is_assignment(&word.value) {
            index += 1;
            continue;
        }
        let wrapper = program_name(word);
        if wrapper == "sudo" || wrapper == "doas" {
            index += sudo_command_index(&command[index..])?;
            continue;
        }
        if TRANSPARENT_WRAPPERS.contains(&wrapper.as_str()) {
            index += 1;
            if wrapper == "timeout" {
                index = skip_timeout_options(command, index);
            } else {
                while command
                    .get(index)
                    .is_some_and(|next| next.value.starts_with('-') || is_assignment(&next.value))
                {
                    index += 1;
                }
            }
            continue;
        }
        break;
    }
    let name = program_name(command.get(index)?);
    // An empty name is no program, as the TypeScript's truthiness test treats it.
    (!name.is_empty()).then_some((name, index))
}

// Skips the options and the duration that `timeout` takes before the command it runs.
fn skip_timeout_options(command: &[GuardWord], mut index: usize) -> usize {
    while let Some(word) = command.get(index) {
        let option = word.value.as_str();
        if is_assignment(option) {
            index += 1;
            continue;
        }
        if !option.starts_with('-') {
            return index + 1;
        }
        let takes_argument =
            TIMEOUT_OPTIONS_WITH_ARGUMENT.contains(&option_name(option)) && !option.contains('=');
        index += 1;
        if takes_argument && index < command.len() {
            index += 1;
        }
    }
    index
}

const SHELLS: [&str; 5] = ["sh", "bash", "zsh", "dash", "ksh"];
const POWER_COMMANDS: [&str; 4] = ["shutdown", "reboot", "halt", "poweroff"];
const DANGEROUS_RM_LITERAL_TARGETS: [&str; 7] = ["/", ".", "./", "..", "../", "../..", "../../"];
const DANGEROUS_RM_EXPANDING_TARGETS: [&str; 12] =
    ["/*", "~", "~/", "~/*", "~/.*", "$HOME", "${HOME}", "$HOME/", "*", "./*", "../*", ".*"];
// `$HOME` still expands inside double quotes, unlike `~` and globs.
const DANGEROUS_RM_HOME_TARGETS: [&str; 6] =
    ["$HOME", "${HOME}", "$HOME/", "${HOME}/", "$HOME/*", "${HOME}/*"];

static ROOT_SPELLING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^/(?:\./|/)*\.?$").ok());
static UNGUARDED_VARIABLE_GLOB: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"^\$(?:[A-Za-z_][A-Za-z0-9_]*|\{[A-Za-z_][A-Za-z0-9_]*\})/\*$").ok()
});

// `//`, `/.` and `/./` all name the filesystem root.
fn catastrophic_target(target: &GuardWord) -> bool {
    let value = if is(&ROOT_SPELLING, &target.value) { "/" } else { target.value.as_str() };
    DANGEROUS_RM_LITERAL_TARGETS.contains(&value)
        || (target.plain && DANGEROUS_RM_EXPANDING_TARGETS.contains(&value))
        || (!target.single_quoted && DANGEROUS_RM_HOME_TARGETS.contains(&value))
        || (!target.single_quoted && is(&UNGUARDED_VARIABLE_GLOB, value))
}

// `^-[^-]`: a short option, as in `-rf`.
fn is_short_option(value: &str) -> bool {
    value.starts_with('-') && value.chars().nth(1).is_some_and(|c| c != '-')
}

fn is_dangerous_rm(command: &[GuardWord], program_index: usize) -> bool {
    let mut destructive_flag = false;
    let mut parse_options = true;
    let mut targets: Vec<&GuardWord> = Vec::new();
    for word in &command[program_index + 1..] {
        let value = word.value.as_str();
        if parse_options && value == "--" {
            parse_options = false;
            continue;
        }
        if parse_options && value.starts_with("--") {
            if value == "--recursive" || value == "--force" {
                destructive_flag = true;
            }
            continue;
        }
        if parse_options && is_short_option(value) {
            if value.chars().skip(1).any(|c| matches!(c, 'r' | 'R' | 'f')) {
                destructive_flag = true;
            }
            continue;
        }
        targets.push(word);
    }
    destructive_flag && targets.into_iter().any(catastrophic_target)
}

static PROTECTED_BRANCH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?:^|[:/])(?:main|master|trunk)$").ok());
static FORCE_FLAG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^--force(?:-with-lease)?(?:=|$)").ok());
static FORCE_SHORT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^-[a-zA-Z]*f[a-zA-Z]*$").ok());

// `main`, `master` or `trunk` as the whole name or after a `:` or `/`, without case.
fn is_protected_branch(value: &str) -> bool {
    is(&PROTECTED_BRANCH, &js::ascii_lower(value))
}

fn is_destructive_git(command: &[GuardWord], program_index: usize) -> bool {
    let mut args: Vec<&str> =
        command[program_index + 1..].iter().map(|word| word.value.as_str()).collect();
    // Skip git's global options (`git -C dir push ...`, `git -c k=v push ...`).
    while args.first().is_some_and(|arg| arg.starts_with('-')) {
        let takes_value =
            matches!(args[0], "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace");
        let count = if takes_value { 2 } else { 1 };
        args.drain(..count.min(args.len()));
    }
    match args.first().copied() {
        Some("push") => is_destructive_push(&args),
        Some("branch") => args.contains(&"-D") && args.iter().any(|arg| is_protected_branch(arg)),
        _ => false,
    }
}

fn is_destructive_push(args: &[&str]) -> bool {
    let forced = args.iter().any(|arg| is(&FORCE_FLAG, arg) || is(&FORCE_SHORT, arg));
    if args.iter().any(|arg| arg.starts_with('+') && is_protected_branch(&arg[1..])) {
        return true;
    }
    if let Some(delete_index) = args.iter().position(|arg| *arg == "--delete") {
        // `git push --delete <remote> <ref>...` names the remote after the flag, while `git push <remote> --delete <ref>...`
        // puts it before the flag.
        let before = args.get(1..delete_index).unwrap_or(&[]);
        let remote_before = before.iter().any(|arg| !arg.starts_with('-'));
        let targets: Vec<&str> =
            args[delete_index + 1..].iter().copied().filter(|arg| !arg.starts_with('-')).collect();
        let named =
            if remote_before { targets.as_slice() } else { targets.get(1..).unwrap_or(&[]) };
        if named.iter().any(|arg| is_protected_branch(arg)) {
            return true;
        }
    }
    if args.iter().any(|arg| arg.starts_with(':') && is_protected_branch(&arg[1..])) {
        return true;
    }
    forced && args.iter().any(|arg| is_protected_branch(arg))
}

fn is_destructive_chmod(command: &[GuardWord], program_index: usize) -> bool {
    static RECURSIVE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^--recursive(?:=|$)").ok());
    let mut recursive = false;
    let mut parse_options = true;
    let mut operands: Vec<&GuardWord> = Vec::new();
    for word in &command[program_index + 1..] {
        let value = word.value.as_str();
        if parse_options && value == "--" {
            parse_options = false;
            continue;
        }
        if parse_options && is(&RECURSIVE, value) {
            recursive = true;
            continue;
        }
        if parse_options && is_short_option(value) {
            if value.chars().skip(1).any(|c| c == 'R') {
                recursive = true;
            }
            continue;
        }
        operands.push(word);
    }
    if !recursive {
        return false;
    }
    let targets = if operands.len() > 1 { &operands[1..] } else { &operands[..] };
    targets.iter().any(|target| catastrophic_target(target))
}

fn is_destructive_find(command: &[GuardWord], program_index: usize) -> bool {
    let args = &command[program_index + 1..];
    for index in 0..args.len() {
        let value = args[index].value.as_str();
        if value != "-exec" && value != "-execdir" {
            continue;
        }
        let end = args
            .iter()
            .enumerate()
            .position(|(offset, word)| offset > index && (word.value == ";" || word.value == "+"))
            .unwrap_or(args.len());
        let exec_args = &args[index + 1..end];
        if executable(exec_args).is_some_and(|(name, _)| name == "rm") {
            return true;
        }
    }
    args.iter().any(|word| word.value == "-delete")
}

const XARGS_OPTIONS_WITH_ARGUMENT: [&str; 16] = [
    "-E",
    "-I",
    "-L",
    "-P",
    "-a",
    "-d",
    "-n",
    "-s",
    "--arg-file",
    "--delimiter",
    "--eof",
    "--max-args",
    "--max-chars",
    "--max-lines",
    "--max-procs",
    "--replace",
];

fn is_destructive_xargs(command: &[GuardWord], program_index: usize) -> bool {
    let args = &command[program_index + 1..];
    let mut index = 0;
    while index < args.len() && args[index].value.starts_with('-') {
        let option = args[index].value.as_str();
        let takes_argument =
            XARGS_OPTIONS_WITH_ARGUMENT.contains(&option_name(option)) && !option.contains('=');
        index += 1;
        if takes_argument && index < args.len() {
            index += 1;
        }
    }
    executable(&args[index..]).is_some_and(|(name, _)| name == "rm")
}

// The text of a shell line with its quoted parts and escapes blanked out, so only the unquoted syntax is left.
fn unquoted_shell_text(source: &str) -> String {
    let mut quote: Option<char> = None;
    let mut result = String::new();
    let chars: Vec<char> = source.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(open) = quote {
            if ch == open {
                quote = None;
            }
            result.push(' ');
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
            result.push(' ');
        } else if ch == '\\' {
            result.push(' ');
            if index + 1 < chars.len() {
                result.push(' ');
                index += 1;
            }
        } else {
            result.push(ch);
        }
        index += 1;
    }
    result
}

// A download piped straight into a shell, as `curl ... | sh`.
fn pipes_download_into_shell(parsed: &[ParsedCommand], index: usize) -> bool {
    let Some((name, _)) = executable(&parsed[index].words) else {
        return false;
    };
    if name != "curl" && name != "wget" {
        return false;
    }
    let mut next = index + 1;
    while next < parsed.len() && parsed[next - 1].separator.as_deref() == Some("|") {
        if executable(&parsed[next].words)
            .is_some_and(|(right, _)| SHELLS.contains(&right.as_str()))
        {
            return true;
        }
        next += 1;
    }
    false
}

fn is_destructive_command(command: &str) -> bool {
    let parsed = parsed_shell_commands(command);
    (0..parsed.len()).any(|index| pipes_download_into_shell(&parsed, index))
        || parsed.iter().any(|item| is_destructive_simple_command(&item.words))
        || is_destructive_syntax(command)
}

// Whether one simple command is destructive. A shell, `eval` or `su` runs its argument as a command line, so that line
// is checked too.
fn is_destructive_simple_command(words: &[GuardWord]) -> bool {
    let Some((name, index)) = executable(words) else {
        return false;
    };
    if POWER_COMMANDS.contains(&name.as_str()) {
        return true;
    }
    let rest: Vec<&str> = words[index + 1..].iter().map(|word| word.value.as_str()).collect();
    if SHELLS.contains(&name.as_str()) && shell_script_is_destructive(&rest) {
        return true;
    }
    if name == "eval" && !rest.is_empty() && is_destructive_command(&rest.join(" ")) {
        return true;
    }
    if name == "su" && su_command_is_destructive(&rest) {
        return true;
    }
    if name == "rm" && is_dangerous_rm(words, index) {
        return true;
    }
    if name == "find" && is_destructive_find(words, index) {
        return true;
    }
    if name == "xargs" && is_destructive_xargs(words, index) {
        return true;
    }
    if name.starts_with("mkfs") && (name.len() == 4 || name.as_bytes()[4] == b'.') {
        return true;
    }
    if name == "dd"
        && words[index + 1..].iter().any(|word| is(&DISK_WRITE, &js::ascii_lower(&word.value)))
    {
        return true;
    }
    if name == "git" && is_destructive_git(words, index) {
        return true;
    }
    name == "chmod" && is_destructive_chmod(words, index)
}

static DISK_WRITE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new("^of=/dev/(?:disk|[shv]d|xvd|nvme|mmcblk)").ok());
static REDIRECT_TO_DISK: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(">{}*/dev/(?:disk|[shv]d|xvd|nvme|mmcblk)", js::SPACE)).ok()
});

// `sh -c 'cmd'`, `bash -c -- 'cmd'`: the script after the option that names a command.
fn shell_script_is_destructive(rest: &[&str]) -> bool {
    static COMMAND_FLAG: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^-[a-zA-Z]*c[a-zA-Z]*$").ok());
    let Some(flag) = rest.iter().position(|arg| is(&COMMAND_FLAG, arg)) else {
        return false;
    };
    let script =
        if rest.get(flag + 1) == Some(&"--") { rest.get(flag + 2) } else { rest.get(flag + 1) };
    script.is_some_and(|script| is_destructive_command(script))
}

// `su -c 'cmd'` and `su --command 'cmd'`.
fn su_command_is_destructive(rest: &[&str]) -> bool {
    let Some(flag) = rest.iter().position(|arg| *arg == "-c" || *arg == "--command") else {
        return false;
    };
    rest.get(flag + 1).is_some_and(|line| is_destructive_command(line))
}

// The name of a fork bomb: `:` or an identifier, that is followed by `(){name|name&};name` once spaces are removed.
fn is_fork_bomb(compact: &[char]) -> bool {
    let len = compact.len();
    for start in 0..len {
        let name_len = if compact[start] == ':' {
            1
        } else if compact[start].is_ascii_alphabetic() || compact[start] == '_' {
            compact[start..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '_').count()
        } else {
            continue;
        };
        let name = &compact[start..start + name_len];
        if fork_bomb_at(compact, start + name_len, name) {
            return true;
        }
    }
    false
}

// The body of a fork bomb after its name: `(){name|name&};name`.
fn fork_bomb_at(compact: &[char], at: usize, name: &[char]) -> bool {
    let mut expected: Vec<char> = "(){".chars().collect();
    expected.extend_from_slice(name);
    expected.push('|');
    expected.extend_from_slice(name);
    expected.extend("&};".chars());
    expected.extend_from_slice(name);
    compact.len() >= at + expected.len() && compact[at..at + expected.len()] == expected[..]
}

// The unquoted syntax of a command line: a write to a disk device, or a fork bomb once spaces are removed.
fn is_destructive_syntax(command: &str) -> bool {
    let syntax = unquoted_shell_text(command);
    let compact: Vec<char> = syntax.chars().filter(|c| !js::is_space(*c)).collect();
    is(&REDIRECT_TO_DISK, &js::ascii_lower(&syntax)) || is_fork_bomb(&compact)
}

#[cfg(test)]
mod pattern_tests {
    use super::*;

    #[test]
    fn every_fixed_pattern_compiles() {
        let statics: [&LazyLock<Option<Regex>>; 11] = [
            &ENV_FILE,
            &ENV_TEMPLATE,
            &GCLOUD_DATABASE,
            &SERVICE_REGISTRATION,
            &ROOT_SPELLING,
            &UNGUARDED_VARIABLE_GLOB,
            &PROTECTED_BRANCH,
            &FORCE_FLAG,
            &FORCE_SHORT,
            &DISK_WRITE,
            &REDIRECT_TO_DISK,
        ];
        for pattern in statics {
            assert!(pattern.is_some());
        }
        assert_eq!(PROTECTED_FILE_NAMES.iter().filter(|p| p.is_none()).count(), 0);
    }
}
