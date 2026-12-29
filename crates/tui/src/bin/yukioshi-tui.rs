//! `yukioshi-tui --url http://127.0.0.1:4096 --session ses_...`, with the
//! service's password in `YUKIOSHI_SERVER_PASSWORD`.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

use serde_json::Map;
use yukioshi_tui::app::{App, client::Client, run};
use yukioshi_tui::editor::History;
use yukioshi_tui::keys::Keybinds;
use yukioshi_tui::theme::{Mode, ThemeRegistry};
use yukioshi_tui::view::ViewStyle;

const USAGE: &str = "usage: yukioshi-tui --url http://host:port --session <id> [--history <file>]";

fn main() -> ExitCode {
    match start() {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}

fn start() -> Result<(), Box<dyn std::error::Error>> {
    let mut url = None;
    let mut session = None;
    let mut history = None;
    let mut arguments = std::env::args().skip(1);
    while let Some(name) = arguments.next() {
        match name.as_str() {
            "--url" => url = arguments.next(),
            "--session" => session = arguments.next(),
            "--history" => history = arguments.next(),
            _ => return Err(USAGE.into()),
        }
    }
    let (Some(url), Some(session)) = (url, session) else { return Err(USAGE.into()) };
    // The id becomes part of a request line.
    if !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err(USAGE.into());
    }
    let password = std::env::var("YUKIOSHI_SERVER_PASSWORD").ok();
    let client = Client::new(&url, password.as_deref())?;
    let theme = ThemeRegistry::new()?.load("yukioshi", Mode::Dark, false)?.theme;
    let keys = Keybinds::resolve(&Map::new(), cfg!(unix))?;
    let style = ViewStyle::from_theme(&theme);
    let history = history.map(|path| History::load(Path::new(&path)));
    let app = App::new(style, keys, &session, history, (80, 24));
    run::run(app, &client, &session)?;
    Ok(())
}
