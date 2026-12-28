//! The browser tools as a program: MCP over stdin and stdout, one browser for the life of the process.
//!
//! Usage: `yukioshi-browser --state <folder> [--browser <program>] [--headed] [--held] [--local-only] [--grant <host>:<port>]...`
//!
//! - `--browser` is the Brave, Chrome, Chromium or Edge program to start. Without it the installed one is searched for.
//!
//! - `--state` is the folder for this session's browser (the profile, downloads and screenshots go
//!   below it). The supervisor's sweep runs on it at start, so one folder serves one browser at a time.
//! - `--grant` lets the browser reach one local address. The owner (TypeScript) passes it only after
//!   the user has approved `open:<host>:<port>`. It is a start argument, not a tool argument, so the
//!   model cannot send one.
//! - `--time-zone <name>`, `--language <tag>` and `--viewport <WIDTH>x<HEIGHT>` give every page the user's
//!   own time zone and language and a window size. The owner passes them from the user's machine, never
//!   from a project, a page or a tool call. Without a time zone or language the browser keeps its own.
//! - `--headed` shows a window. Without it the browser runs headless.
//! - `--held` is set by the owner when the user already holds the browser (after a restart during a handoff):
//!   the program starts shown and refuses the model's calls until a handoff request gives it back.
//! - `--local-only` refuses public addresses (used by tests).
//! - `--idle-seconds <n>` ends the browser after no request for n seconds (default 600). The next request
//!   starts a new browser with the same grants.
//!
//! The browser starts before the first request is read. It ends when stdin ends, and its folder is removed.
//! Log lines go to stderr only: stdout carries the protocol.

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, BufReader, stdin, stdout};
use yukioshi_agent_browser::contract::{
    Environment, GRANT_FLAG, LANGUAGE_FLAG, TIME_ZONE_FLAG, VIEWPORT_FLAG, parse_grant,
    parse_language, parse_time_zone, parse_viewport,
};
use yukioshi_agent_browser::mcp::{self, Served};
use yukioshi_agent_browser::session::{Browser, DEFAULT_MAX_DOWNLOAD_BYTES, Options};
use yukioshi_agent_supervisor::Supervisor;

/// The browser is ended after this long without a request.
const DEFAULT_IDLE: Duration = Duration::from_secs(600);

#[derive(Debug, PartialEq, Eq)]
struct Args {
    state: PathBuf,
    headed: bool,
    held: bool,
    local_only: bool,
    browser: Option<PathBuf>,
    grants: Vec<(String, u16)>,
    idle: Duration,
    environment: Environment,
}

impl Args {
    fn parse(mut input: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut args = Self {
            state: PathBuf::new(),
            headed: false,
            held: false,
            local_only: false,
            browser: None,
            grants: Vec::new(),
            idle: DEFAULT_IDLE,
            environment: Environment::default(),
        };
        let mut has_state = false;
        while let Some(flag) = input.next() {
            match flag.as_str() {
                "--state" => {
                    args.state = PathBuf::from(input.next().ok_or("--state needs a folder")?);
                    has_state = true;
                }
                "--headed" => args.headed = true,
                // The user holds the browser since before this start (the client sends it after a restart).
                "--held" => args.held = true,
                "--local-only" => args.local_only = true,
                "--browser" => {
                    args.browser =
                        Some(PathBuf::from(input.next().ok_or("--browser needs a program")?));
                }
                "--idle-seconds" => {
                    let text = input.next().ok_or("--idle-seconds needs a number")?;
                    let seconds: u64 = text
                        .parse()
                        .ok()
                        .filter(|seconds| *seconds > 0)
                        .ok_or("--idle-seconds needs a whole number above 0")?;
                    args.idle = Duration::from_secs(seconds);
                }
                GRANT_FLAG => {
                    let text = input.next().ok_or("--grant needs host:port")?;
                    args.grants.push(parse_grant(&text).map_err(|e| e.to_string())?);
                }
                TIME_ZONE_FLAG => {
                    let text = input.next().ok_or("--time-zone needs a time zone name")?;
                    args.environment.time_zone =
                        Some(parse_time_zone(&text).map_err(|e| e.to_string())?);
                }
                LANGUAGE_FLAG => {
                    let text = input.next().ok_or("--language needs a language tag")?;
                    args.environment.language =
                        Some(parse_language(&text).map_err(|e| e.to_string())?);
                }
                VIEWPORT_FLAG => {
                    let text = input.next().ok_or("--viewport needs WIDTHxHEIGHT")?;
                    (args.environment.width, args.environment.height) =
                        parse_viewport(&text).map_err(|e| e.to_string())?;
                }
                other => return Err(format!("unknown argument '{other}'")),
            }
        }
        if !has_state {
            return Err("--state <folder> is required".to_string());
        }
        Ok(args)
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("yukioshi-browser: {message}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let args = Args::parse(std::env::args().skip(1))?;
    let supervisor = Supervisor::start_for_pipes(args.state.clone()).map_err(|e| e.to_string())?;
    let mut input = BufReader::new(stdin());
    let mut output = stdout();
    // True when the browser that runs now replaces a lost one.
    let mut replacement = false;
    // True while the user holds the browser (a handoff): it is shown, and the model's calls are refused.
    let mut held = args.held;
    // After a handoff: the folder (profile) and the grants of the browser that ended.
    let mut kept: Option<Kept> = None;
    loop {
        // Held, the browser is shown; given back, it is as the start arguments say.
        let mut browser =
            start_browser(&supervisor, &args, args.headed || held, kept.take()).await?;
        // The loop ends at the end of stdin, or after the idle limit, or when a call finds the browser
        // lost, or when the user takes or gives back the browser. The browser is ended after it, even
        // when the loop failed. A handoff keeps the folder for the browser that starts next.
        let served =
            mcp::serve_session(&mut input, &mut output, &mut browser, Some(args.idle), held).await;
        let (closed, next) = match served {
            Ok(Served::Handoff { .. }) => {
                let grants = browser.granted_addresses();
                match browser.stop_keeping_folder().await {
                    Ok(folder) => (Ok(()), Some((folder, grants))),
                    Err(error) => (Err(error), None),
                }
            }
            _ => (browser.close().await, None),
        };
        kept = next;
        let served = served.map_err(|e| e.to_string())?;
        closed.map_err(|e| e.to_string())?;
        match served {
            Served::Ended => return Ok(()),
            Served::Idle => replacement = false,
            // The next browser starts at once, with no wait for a request: the user sees the change.
            Served::Handoff { hold } => {
                held = hold;
                replacement = false;
                continue;
            }
            // One restart per loss. A replacement that is lost again before it answered anything is
            // not started again: the program ends instead of looping, and the client may start it once.
            Served::Lost { answered } => {
                if replacement && !answered {
                    return Err(
                        "the browser was lost again before it answered; not starting it again"
                            .to_string(),
                    );
                }
                replacement = true;
            }
        }
        // The browser is not started here: the next request starts it, with the same grants and
        // environment as the start arguments. The input ending while waiting ends the program.
        if input.fill_buf().await.map_err(|e| e.to_string())?.is_empty() {
            return Ok(());
        }
    }
}

/// The folder and the grants of a browser that a handoff ends and the next one continues.
type Kept = (PathBuf, Vec<(String, u16)>);

/// The options of a browser: the start arguments, with or without a window.
fn browser_options(args: &Args, headed: bool) -> Options {
    Options {
        program: args.browser.clone(),
        headless: !headed,
        public_web: !args.local_only,
        max_download_bytes: DEFAULT_MAX_DOWNLOAD_BYTES,
        environment: args.environment.clone(),
    }
}

/// Starts a browser with the grants of the arguments. After a handoff it starts in the kept folder,
/// so the profile stays, with the grants the browser had.
async fn start_browser(
    supervisor: &Supervisor,
    args: &Args,
    headed: bool,
    kept: Option<Kept>,
) -> Result<Browser, String> {
    let options = browser_options(args, headed);
    let (browser, grants) = match kept {
        Some((folder, grants)) => {
            (Browser::start_in_folder(supervisor, folder, options).await, grants)
        }
        None => (Browser::start(supervisor, &args.state, options).await, args.grants.clone()),
    };
    let browser = browser.map_err(|e| e.to_string())?;
    for (host, port) in &grants {
        if let Err(error) = browser.grant_local(host, *port) {
            // The browser is ended and its folder removed now, not when it is dropped on the way out.
            let _ = browser.close().await;
            return Err(error.to_string());
        }
    }
    Ok(browser)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(items: &[&str]) -> Result<Args, String> {
        Args::parse(items.iter().map(|s| s.to_string()))
    }

    #[test]
    fn state_folder_is_required() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["--headed"]).is_err());
    }

    #[test]
    fn held_is_read_and_is_off_by_default() {
        assert!(parse(&["--state", "/tmp/x", "--held"]).unwrap().held);
        assert!(!parse(&["--state", "/tmp/x"]).unwrap().held);
    }

    #[test]
    fn headless_is_the_default_and_grants_are_read() {
        let args =
            parse(&["--state", "/tmp/x", "--grant", "127.0.0.1:8080", "--grant", "localhost:3000"])
                .unwrap();
        assert!(!args.headed);
        assert!(!args.local_only);
        assert_eq!(
            args.grants,
            vec![("127.0.0.1".to_string(), 8080), ("localhost".to_string(), 3000)]
        );
    }

    #[test]
    fn browser_program_is_read_and_needs_a_path() {
        let args = parse(&["--state", "/tmp/x", "--browser", "/usr/bin/brave"]).unwrap();
        assert_eq!(args.browser, Some(PathBuf::from("/usr/bin/brave")));
        assert_eq!(parse(&["--state", "/tmp/x"]).unwrap().browser, None);
        assert!(parse(&["--state", "/tmp/x", "--browser"]).is_err());
    }

    #[test]
    fn unknown_flags_and_bad_grants_are_refused() {
        assert!(parse(&["--state", "/tmp/x", "--url", "https://example.com"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--grant", "localhost"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--grant"]).is_err());
    }

    #[test]
    fn time_zone_language_and_viewport_are_read_and_checked() {
        let args = parse(&[
            "--state",
            "/tmp/x",
            "--time-zone",
            "Europe/Berlin",
            "--language",
            "de-DE",
            "--viewport",
            "1024x768",
        ])
        .unwrap();
        assert_eq!(args.environment.time_zone.as_deref(), Some("Europe/Berlin"));
        assert_eq!(args.environment.language.as_deref(), Some("de-DE"));
        assert_eq!((args.environment.width, args.environment.height), (1024, 768));
        // Without the flags the browser keeps its own zone and language, and the fixed window.
        let defaults = parse(&["--state", "/tmp/x"]).unwrap();
        assert_eq!(defaults.environment, Environment::default());
        // A value that is not a name, tag or size is refused, not passed on to the browser.
        assert!(parse(&["--state", "/tmp/x", "--time-zone", "../etc"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--language", "en US"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--viewport", "100x100"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--viewport", "1280"]).is_err());
        assert!(parse(&["--state", "/tmp/x", "--time-zone"]).is_err());
    }

    #[test]
    fn a_held_browser_has_a_window_and_a_given_back_one_does_not() {
        let args = parse(&["--state", "/tmp/x", "--time-zone", "Europe/Berlin"]).unwrap();
        // Held by the user: the browser is shown, with the same environment and public setting.
        let held = browser_options(&args, true);
        assert!(!held.headless);
        assert_eq!(held.environment, args.environment);
        assert_eq!(held.public_web, !args.local_only);
        // The launch arguments of the shown browser have no headless switch.
        let launched = yukioshi_agent_browser::launch::start_arguments(
            std::path::Path::new("/tmp/x/profile"),
            "http://127.0.0.1:9",
            held.headless,
        );
        assert!(!launched.iter().any(|arg| arg.starts_with("--headless")));
        // Given back: headless again, as the start arguments say.
        assert!(browser_options(&args, false).headless);
        // A program started with --headed keeps its window when the user gives the browser back.
        let shown = parse(&["--state", "/tmp/x", "--headed"]).unwrap();
        assert!(!browser_options(&shown, shown.headed).headless);
    }
}
