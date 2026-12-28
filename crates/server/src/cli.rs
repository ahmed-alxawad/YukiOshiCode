//! Command-line options of the binary. The password is never an option: it comes from the environment.

use std::fmt;
use std::path::PathBuf;

use crate::config::{DEFAULT_USERNAME, Secret};

pub const PASSWORD_VARS: [&str; 2] = ["YUKIOSHI_PASSWORD", "YUKIOSHI_SERVER_PASSWORD"];
pub const USERNAME_VAR: &str = "YUKIOSHI_SERVER_USERNAME";

/// The parsed options.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub stdio: bool,
    pub service: Option<PathBuf>,
    pub port: Option<u16>,
    pub upstream: Option<String>,
    pub cors: Vec<String>,
    pub machines: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

pub const USAGE: &str = "usage: yukioshi-server --upstream http://127.0.0.1:<port> \
[--stdio] [--service <file>] [--port <n>] [--cors <origin>]... [--machines] [--version <text>]\n\
The password is read from YUKIOSHI_PASSWORD or YUKIOSHI_SERVER_PASSWORD.";

/// Parses the arguments after the program name.
pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Result<Options, UsageError> {
    let mut options = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--stdio" => options.stdio = true,
            "--machines" => options.machines = true,
            "--service" => options.service = Some(PathBuf::from(value(&mut args, &arg)?)),
            "--port" => options.port = Some(port(&value(&mut args, &arg)?)?),
            "--upstream" => options.upstream = Some(value(&mut args, &arg)?),
            "--cors" => options.cors.push(value(&mut args, &arg)?),
            "--version" => options.version = Some(value(&mut args, &arg)?),
            "--help" | "-h" => return Err(UsageError(USAGE.to_owned())),
            other => {
                return Err(UsageError(format!("unknown option: {}\n{USAGE}", option_name(other))));
            }
        }
    }
    if options.upstream.is_none() {
        return Err(UsageError(format!("--upstream is required\n{USAGE}")));
    }
    Ok(options)
}

/// Names an unknown argument without echoing a value, in case a secret was typed where an option belongs.
fn option_name(arg: &str) -> &str {
    if arg.starts_with('-') { arg.split('=').next().unwrap_or(arg) } else { "<value>" }
}

fn value<I: Iterator<Item = String>>(args: &mut I, option: &str) -> Result<String, UsageError> {
    args.next().ok_or_else(|| UsageError(format!("{option} needs a value")))
}

fn port(text: &str) -> Result<u16, UsageError> {
    match text.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(UsageError("--port must be between 1 and 65535".to_owned())),
    }
}

/// The password from the first of the two variables that is set. An empty or unreadable value is no password.
pub fn password_from_env(lookup: impl Fn(&str) -> Option<String>) -> Option<Secret> {
    PASSWORD_VARS
        .iter()
        .find_map(|name| lookup(name))
        .filter(|value| !value.is_empty())
        .map(Secret::new)
}

/// The username from the environment, or the default.
pub fn username_from_env(lookup: impl Fn(&str) -> Option<String>) -> String {
    lookup(USERNAME_VAR)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_USERNAME.to_owned())
}
