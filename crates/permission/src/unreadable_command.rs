//! Commands that hide what they run from the person who reads them.
//!
//! A heredoc or here-string fed to an interpreter, an ANSI-C `$'...'` word that names the program, or a file downloaded
//! and then run in the same line. These are asked about, never allowed. An ordinary `cat <<EOF > file` is not one of
//! them, and neither is a program that reads a downloaded data file.

use std::sync::OnceLock;

use regex::Regex;

use crate::js;
use crate::shell_words::{self, Redirect, Variables, Word};

/// The metadata key the shell check sets when it cannot read all of what a command runs.
pub const METADATA_KEY: &str = "unknown_script";

const DOWNLOADERS: [&str; 2] = ["curl", "wget"];

/// True when a metadata map carries the unreadable-command mark. Such an ask needs a person.
pub fn is_unreadable_command_ask(
    metadata: Option<&serde_json::Map<String, serde_json::Value>>,
) -> bool {
    metadata.and_then(|map| map.get(METADATA_KEY)).and_then(serde_json::Value::as_bool)
        == Some(true)
}

fn runner_pattern() -> Option<&'static Regex> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| {
            Regex::new("^(?:sh|bash|zsh|dash|ksh|python(?:[0-9]+(?:\\.[0-9]+)?)?|perl|ruby|node|php|lua|source|\\.)$").ok()
        })
        .as_ref()
}

/// Programs that run what they read: a file or here-string on their input is code the command line hides.
fn is_runner(program: &str) -> bool {
    runner_pattern().is_some_and(|pattern| pattern.is_match(program))
}

/// The file name of a path or URL, in lower case, without its query or fragment.
fn base_name(value: &str) -> String {
    static QUERY: OnceLock<Option<Regex>> = OnceLock::new();
    let pattern = QUERY.get_or_init(|| Regex::new(&format!("[?#]{}*$", js::DOT)).ok()).as_ref();
    let without_query = match pattern.and_then(|regex| regex.find(value)) {
        Some(found) => &value[..found.start()],
        None => value,
    };
    let normalized = without_query.replace('\\', "/");
    let last = normalized.rsplit('/').next().unwrap_or("");
    last.to_lowercase()
}

fn is_assignment(word: &str) -> bool {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| Regex::new("^[A-Za-z_][A-Za-z0-9_]*=").ok())
        .as_ref()
        .is_some_and(|regex| regex.is_match(word))
}

fn is_count(word: &str) -> bool {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| Regex::new("^[0-9][0-9.]*[smhd]?$").ok())
        .as_ref()
        .is_some_and(|regex| regex.is_match(word))
}

// Wrappers that run the command after them (`sudo bash x.sh`).
const WRAPPERS: [&str; 12] = [
    "sudo", "doas", "env", "nohup", "timeout", "nice", "ionice", "time", "xargs", "exec",
    "command", "stdbuf",
];
const WRAPPERS_EXTRA: [&str; 2] = ["setsid", "unbuffer"];

fn is_wrapper(name: &str) -> bool {
    WRAPPERS.contains(&name) || WRAPPERS_EXTRA.contains(&name)
}

/// The index of the program a simple command runs: past assignments, wrappers and the options before it.
fn program_index(words: &[Word]) -> usize {
    let mut index = 0;
    while let Some(word) = words.get(index) {
        let skippable = is_assignment(&word.value)
            || word.value.starts_with('-')
            || is_wrapper(&base_name(&word.value))
            || is_count(&word.value);
        if !skippable {
            break;
        }
        index += 1;
    }
    index
}

/// True when a command line hides what it runs from the person reading it: a heredoc or here-string fed to an
/// interpreter, an ANSI-C `$'...'` word that names the program, or a file downloaded and then run in the same line.
pub fn hidden_command(command: &str) -> bool {
    let parsed = shell_words::parse(command, Variables { home: "~", cwd: "." });
    let mut downloads: Vec<String> = Vec::new();
    for shell_words::Command { words, redirects, stdin } in parsed {
        let start = program_index(&words);
        let Some(first) = words.get(start) else {
            continue;
        };
        if first.source.starts_with("$'") {
            return true;
        }
        let program = base_name(&first.value);
        let args: Vec<&str> = words[start + 1..].iter().map(|word| word.value.as_str()).collect();
        if stdin && is_runner(&program) {
            return true;
        }
        if !downloads.is_empty() && runs_download(&program, &args, &downloads) {
            return true;
        }
        downloads.extend(downloaded_files(&program, &args, &redirects));
    }
    false
}

// A runner executes its first operand that is not an option (`bash -x x.sh` runs x.sh). Later operands are its
// arguments, so `python3 parse.py data.json` reads data.json and does not run it.
fn runs_download(program: &str, args: &[&str], downloads: &[String]) -> bool {
    if downloads.iter().any(|file| file == program) {
        return true;
    }
    let script = args.iter().find(|arg| !arg.starts_with('-'));
    is_runner(program) && script.is_some_and(|script| downloads.contains(&base_name(script)))
}

/// The output files a download writes: `-o`/`--output` for curl, `-O`/`--output-document` for wget, a `>` redirect, or
/// the remote name.
fn downloaded_files(program: &str, args: &[&str], redirects: &[Redirect]) -> Vec<String> {
    if !DOWNLOADERS.contains(&program) {
        return Vec::new();
    }
    let is_curl = program == "curl";
    let mut files: Vec<String> = redirects
        .iter()
        .filter(|redirect| !redirect.input)
        .map(|redirect| redirect.target.value.clone())
        .collect();
    let url = args.iter().copied().find(|arg| is_url(arg));
    // curl's -o is the output and -O the remote name; wget's -O is the output and its -o is a log file.
    let output_flag = if is_curl { flag_pattern("o") } else { flag_pattern("O") };
    let output_long = if is_curl { "--output" } else { "--output-document" };
    let mut named = false;
    let mut remote = false;
    let mut index = 0;
    while index < args.len() {
        let arg = args[index];
        let attached = if is_curl { attached_output(arg) } else { None };
        if output_flag.as_ref().is_some_and(|pattern| pattern.is_match(arg)) || arg == output_long {
            named = true;
            if index + 1 < args.len() {
                index += 1;
                files.push(args[index].to_string());
            }
        } else if let Some(file) = arg.strip_prefix(&format!("{output_long}=")) {
            named = true;
            files.push(file.to_string());
        } else if let Some(file) = attached {
            // curl also takes the file joined to its flag: `-oa.sh`.
            named = true;
            files.push(file.to_string());
        } else if is_curl && is_remote_name_flag(arg) {
            remote = true;
        }
        index += 1;
    }
    // wget saves under the URL's own name unless told otherwise; curl prints to stdout without -O.
    if let Some(url) = url.filter(|_| remote || (!is_curl && !named)) {
        files.push(url.to_string());
    }
    files.into_iter().filter(|file| file != "-").map(|file| base_name(&file)).collect()
}

/// `^-[A-Za-z]*<letter>$`: a short option group that ends in the letter, as curl's `-o` or wget's `-O`.
fn flag_pattern(letter: &str) -> Option<Regex> {
    Regex::new(&format!("^-[A-Za-z]*{letter}$")).ok()
}

fn is_url(text: &str) -> bool {
    // `^[a-z][a-z0-9+.-]*:\/\/` without case folding, on the ASCII letters of the text.
    let bytes = text.as_bytes();
    let Some(first) = bytes.first() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    let scheme_end =
        bytes.iter().position(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')));
    match scheme_end {
        Some(end) => {
            bytes.get(end) == Some(&b':') && bytes.get(end + 1..end + 3) == Some(b"//".as_slice())
        }
        None => false,
    }
}

// `-oa.sh` as curl writes it: a short option group that ends in `o`, followed by the file name.
fn attached_output(arg: &str) -> Option<&str> {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    let pattern = PATTERN
        .get_or_init(|| Regex::new(&format!("^-[A-Za-z]*o({}+)$", js::DOT)).ok())
        .as_ref()?;
    let captures = pattern.captures(arg)?;
    captures.get(1).map(|found| found.as_str())
}

fn is_remote_name_flag(arg: &str) -> bool {
    static PATTERN: OnceLock<Option<Regex>> = OnceLock::new();
    PATTERN
        .get_or_init(|| Regex::new("^(?:-[A-Za-z]*O|--remote-name(?:-all)?)$").ok())
        .as_ref()
        .is_some_and(|regex| regex.is_match(arg))
}
