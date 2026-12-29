//! Joins the application to the terminal and the service. The terminal is put
//! back however the program ends: a normal exit, an error, a panic or a signal.

use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::{cursor, queue};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use serde_json::{Value, json};

use super::client::{Client, ClientError};
use super::{Action, App};

/// How long one wait for terminal input lasts.
const TICK: Duration = Duration::from_millis(16);
/// How long one step of background layout may take.
const REFINE: Duration = Duration::from_millis(4);

/// Writes what undoes [`enter`]. Safe to call twice.
pub fn restore(out: &mut impl Write) -> io::Result<()> {
    queue!(
        out,
        PopKeyboardEnhancementFlags,
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        cursor::Show
    )?;
    out.flush()
}

fn enter(out: &mut impl Write) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let flags = KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
    queue!(
        out,
        EnterAlternateScreen,
        EnableMouseCapture,
        EnableBracketedPaste,
        PushKeyboardEnhancementFlags(flags)
    )?;
    out.flush()
}

fn leave() {
    // Nothing can be done about a terminal that does not take the reset.
    let _ = restore(&mut io::stdout());
    let _ = terminal::disable_raw_mode();
}

/// Restores the terminal when it goes out of scope.
struct Guard;

impl Drop for Guard {
    fn drop(&mut self) {
        leave();
    }
}

/// What the other threads send to the loop.
enum Incoming {
    Event(Value),
    Loaded(Vec<Value>),
    Titled(String),
    Failed(String),
}

/// Loads the session and then follows the event stream.
fn follow(client: Client, session: String, to: Sender<Incoming>) {
    thread::spawn(move || {
        let failed = |error: ClientError| Incoming::Failed(error.to_string());
        let loaded = client.messages(&session).map_or_else(failed, Incoming::Loaded);
        if to.send(loaded).is_err() {
            return;
        }
        if let Ok(Some(title)) = client.title(&session)
            && to.send(Incoming::Titled(title)).is_err()
        {
            return;
        }
        // Questions asked before this program started are still waiting.
        for request in client.permissions(&session).unwrap_or_default() {
            let asked = json!({ "type": "permission.asked", "data": request });
            if to.send(Incoming::Event(asked)).is_err() {
                return;
            }
        }
        let ended = client.events(&mut |event| to.send(Incoming::Event(event)).is_ok());
        let reason =
            ended.map_or_else(|error| error.to_string(), |()| "the event stream ended".to_owned());
        // The loop may be gone already.
        let _ = to.send(Incoming::Failed(reason));
    });
}

/// Sends a request without holding up the screen; only a failure comes back.
fn send(client: &Client, session: &str, action: Action, to: &Sender<Incoming>) {
    let (client, session, to) = (client.clone(), session.to_owned(), to.clone());
    thread::spawn(move || {
        let sent = match action {
            Action::Submit { text, files } => client.prompt(&session, &text, &files),
            Action::Interrupt => client.interrupt(&session),
            Action::Reply { request, decision } => client.reply(&session, &request, decision),
            Action::Quit => Ok(()),
        };
        if let Err(error) = sent {
            let _ = to.send(Incoming::Failed(error.to_string()));
        }
    });
}

/// Runs the application until the user quits or the process is asked to end.
pub fn run(mut app: App, client: &Client, session: &str) -> io::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&stop))?;
    }
    #[cfg(unix)]
    signal_hook::flag::register(signal_hook::consts::SIGHUP, Arc::clone(&stop))?;
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        // The message would be lost with the alternate screen, so leave it first.
        leave();
        report(panic);
    }));
    let _guard = Guard;
    enter(&mut io::stdout())?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let size = terminal.size()?;
    app.resize(size.width, size.height);
    let (to, from) = mpsc::channel();
    follow(client.clone(), session.to_owned(), to.clone());
    drive(&mut app, &mut terminal, &from, &stop, |action| send(client, session, action, &to))
}

fn drive(
    app: &mut App,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    from: &Receiver<Incoming>,
    stop: &AtomicBool,
    mut perform: impl FnMut(Action),
) -> io::Result<()> {
    let started = Instant::now();
    let mut draw = true;
    let mut pending = true;
    while !stop.load(Ordering::Relaxed) {
        while let Ok(incoming) = from.try_recv() {
            match incoming {
                Incoming::Event(event) => draw |= app.apply(&event),
                Incoming::Loaded(messages) => {
                    app.transcript.load(&messages, &mut app.view);
                    (draw, pending) = (true, true);
                }
                Incoming::Titled(title) => (app.title, draw) = (title, true),
                Incoming::Failed(reason) => (app.notice, draw) = (Some(reason), true),
            }
        }
        if draw {
            terminal.draw(|frame| app.draw(frame))?;
            draw = false;
        }
        let wait = if pending { Duration::ZERO } else { TICK };
        if event::poll(wait)? {
            let now = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            loop {
                for action in app.handle(&event::read()?, now) {
                    if action == Action::Quit {
                        return Ok(());
                    }
                    perform(action);
                }
                if !event::poll(Duration::ZERO)? {
                    break;
                }
            }
            (draw, pending) = (true, true);
        } else if pending {
            pending = app.idle(REFINE);
        }
    }
    Ok(())
}
