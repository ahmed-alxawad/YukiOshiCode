//! The application: the session view and the prompt, the keys that act on them
//! and the mouse. It holds no terminal and no connection, so it runs in tests
//! against a buffer; `run` joins it to both.

pub mod client;
mod draw;
pub mod events;
mod permission;
pub mod run;

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use serde_json::{Value, json};

use crate::editor::{self, Editor, History, HistoryNavigator, Prompt};
use crate::keys::{Keybinds, Matcher, Outcome};
use crate::view::{SessionView, ViewStyle};
use events::Transcript;
use permission::Permission;

/// Lines one step of the mouse wheel scrolls, as the TypeScript app.
const WHEEL_LINES: isize = 3;
/// The most rows of text the prompt box grows to.
const PROMPT_ROWS: usize = 6;
/// How long a first escape keeps the interrupt armed.
const INTERRUPT_ARM_MS: u64 = 5000;

/// What the caller has to do after an input.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Submit {
        text: String,
        files: Vec<Value>,
    },
    Interrupt,
    /// The answer to a permission question.
    Reply {
        request: String,
        decision: &'static str,
    },
    Quit,
}

/// Where the parts of the screen are, in rows and columns.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Areas {
    width: u16,
    /// Columns of the sidebar, beside the `width` of the page.
    sidebar: u16,
    height: u16,
    transcript: u16,
    prompt_rows: u16,
}

pub struct App {
    pub view: SessionView,
    pub editor: Editor,
    pub transcript: Transcript,
    /// A line for the user, shown under the prompt until the next key.
    pub notice: Option<String>,
    /// The session's title, shown in the sidebar.
    pub title: String,
    /// Shown under the prompt, or in the sidebar: the folder and its branch.
    pub location: String,
    /// The questions that wait for an answer, oldest first.
    permissions: Vec<Permission>,
    style: ViewStyle,
    keys: Keybinds,
    matcher: Matcher,
    history: Option<History>,
    navigator: HistoryNavigator,
    areas: Areas,
    scrollbar: bool,
    /// When the first escape of an interrupt was pressed.
    armed_ms: Option<u64>,
}

impl App {
    pub fn new(
        style: ViewStyle,
        keys: Keybinds,
        session: &str,
        history: Option<History>,
        (width, height): (u16, u16),
    ) -> Self {
        let mut app = Self {
            view: SessionView::new(style.clone(), page_width(width), height),
            editor: Editor::new(),
            transcript: Transcript::new(session),
            notice: None,
            title: String::new(),
            location: String::new(),
            permissions: Vec::new(),
            style,
            keys,
            matcher: Matcher::default(),
            history,
            navigator: HistoryNavigator::default(),
            areas: Areas::default(),
            scrollbar: false,
            armed_ms: None,
        };
        app.resize(width, height);
        app
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.areas.width = page_width(width);
        self.areas.sidebar = width - self.areas.width;
        self.editor.set_wrap_width(Some(draw::text_width(self.areas.width)));
        self.arrange(height);
    }

    fn height(&self) -> u16 {
        self.areas.height
    }

    /// Takes one event of the service. Returns whether the screen changes.
    pub fn apply(&mut self, event: &Value) -> bool {
        let height = self.height();
        let changed = match event["type"].as_str() {
            Some("permission.asked") => self.ask(&event["data"]),
            Some("permission.replied") => self.answered(&event["data"]),
            _ => {
                let changed = self.transcript.apply(event, &mut self.view);
                self.mark_awaiting();
                changed
            }
        };
        self.arrange(height);
        changed
    }

    /// Shares the rows between the transcript and the prompt, which grows with
    /// its text.
    fn arrange(&mut self, height: u16) {
        // A small screen keeps the whole box in view.
        let fits = usize::from(height.saturating_sub(draw::prompt_height(0))).max(1);
        let rows = self.editor.screen().0.len().clamp(1, PROMPT_ROWS.min(fits));
        let rows = u16::try_from(rows).unwrap_or(1);
        self.areas.prompt_rows = rows;
        self.areas.height = height;
        let below = match self.permissions.first() {
            Some(question) => self.permission_height(question),
            None => draw::prompt_height(rows),
        };
        self.areas.transcript = height.saturating_sub(below);
        self.editor.set_view_height(Some(usize::from(rows)));
        let width = self.areas.width.saturating_sub(u16::from(self.scrollbar));
        self.view.set_size(width, self.areas.transcript);
    }

    /// Lays out messages that were only estimated. Returns whether some are left.
    pub fn idle(&mut self, budget: Duration) -> bool {
        self.view.refine(budget)
    }

    /// Takes one terminal event at `now_ms`, a monotonic clock.
    pub fn handle(&mut self, event: &Event, now_ms: u64) -> Vec<Action> {
        let height = self.height();
        let actions = match event {
            Event::Key(key) => self.key(key, now_ms),
            Event::Mouse(mouse) => {
                self.mouse(mouse);
                Vec::new()
            }
            Event::Paste(text) if self.permissions.is_empty() => {
                self.editor.paste(&text.replace("\r\n", "\n").replace('\r', "\n"));
                Vec::new()
            }
            Event::Resize(width, height) => {
                self.resize(*width, *height);
                return Vec::new();
            }
            _ => Vec::new(),
        };
        self.arrange(height);
        actions
    }

    /// Which layer a command belongs to and whether it is on now. A higher
    /// number wins a key that two layers bind.
    fn rank(&self, command: &str) -> Option<u8> {
        let empty = self.editor.text().is_empty();
        match command {
            "prompt.clear" => (!empty).then_some(3),
            "session.interrupt" => self.transcript.running.then_some(2),
            // With an empty prompt control and d quits instead.
            "input.delete" => (!empty).then_some(2),
            "session.toggle.scrollbar" => Some(1),
            "app.exit" => Some(0),
            name if name.starts_with("session.page.")
                || name.starts_with("session.line.")
                || name.starts_with("session.half.")
                || name == "session.first"
                || name == "session.last" =>
            {
                Some(1)
            }
            name if editor::command_names().contains(&name) => Some(2),
            _ => None,
        }
    }

    fn key(&mut self, key: &KeyEvent, now_ms: u64) -> Vec<Action> {
        if key.kind != KeyEventKind::Release {
            self.notice = None;
        }
        if !self.permissions.is_empty() {
            let actions = self.permission_key(key);
            // The body under the buttons differs from one choice to the next.
            self.arrange(self.areas.height);
            return actions;
        }
        // The keys and the rank both read the app, so the matcher steps aside.
        let mut matcher = std::mem::take(&mut self.matcher);
        let command = match matcher.feed_where(&self.keys, key, now_ms, |name| self.rank(name)) {
            Outcome::Run(command) => Some(command.to_owned()),
            Outcome::Pending | Outcome::Consumed => Some(String::new()),
            Outcome::Passthrough => None,
        };
        self.matcher = matcher;
        match command {
            Some(command) => self.run_command(&command, now_ms),
            None => {
                self.type_key(key);
                Vec::new()
            }
        }
    }

    fn type_key(&mut self, key: &KeyEvent) {
        let held = KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER;
        if let KeyCode::Char(typed) = key.code
            && key.kind != KeyEventKind::Release
            && !key.modifiers.intersects(held)
        {
            self.editor.insert_char(typed.encode_utf8(&mut [0; 4]));
        }
    }

    fn run_command(&mut self, command: &str, now_ms: u64) -> Vec<Action> {
        let page = isize::from(self.areas.transcript.cast_signed());
        match command {
            "app.exit" => return vec![Action::Quit],
            "prompt.clear" => {
                self.editor.set_text("");
                self.navigator.reset();
            }
            "session.interrupt" => {
                let armed = self.armed_ms.take();
                if armed.is_some_and(|at| now_ms.saturating_sub(at) < INTERRUPT_ARM_MS) {
                    return vec![Action::Interrupt];
                }
                self.armed_ms = Some(now_ms);
                self.notice = Some("esc again to interrupt".to_owned());
            }
            "session.toggle.scrollbar" => self.scrollbar = !self.scrollbar,
            "session.page.up" => self.view.scroll_by(-(page / 2).max(1)),
            "session.page.down" => self.view.scroll_by((page / 2).max(1)),
            "session.half.page.up" => self.view.scroll_by(-(page / 4).max(1)),
            "session.half.page.down" => self.view.scroll_by((page / 4).max(1)),
            "session.line.up" => self.view.scroll_by(-1),
            "session.line.down" => self.view.scroll_by(1),
            "session.first" => self.view.to_top(),
            "session.last" => self.view.to_bottom(),
            name => return self.edit(name),
        }
        Vec::new()
    }

    fn edit(&mut self, name: &str) -> Vec<Action> {
        if name.is_empty() {
            return Vec::new();
        }
        match self.editor.command(name) {
            Ok(editor::Outcome::Submit) => return self.submit(),
            Ok(editor::Outcome::HistoryPrevious) => self.recall(-1),
            Ok(editor::Outcome::HistoryNext) => self.recall(1),
            Ok(_) => {}
            Err(error) => self.notice = Some(error.to_string()),
        }
        Vec::new()
    }

    fn submit(&mut self) -> Vec<Action> {
        let text = self.editor.expanded_text();
        let files = self.editor.files();
        if text.trim().is_empty() && files.is_empty() {
            return Vec::new();
        }
        if matches!(text.trim(), "exit" | "quit" | ":q") {
            return vec![Action::Quit];
        }
        if let Some(history) = self.history.as_mut()
            && let Err(error) = history.append(Prompt::from_editor(&self.editor, None))
        {
            self.notice = Some(error.to_string());
        }
        self.navigator.reset();
        self.editor.set_text("");
        self.view.to_bottom();
        let files = files.iter().map(|file| json!(file)).collect();
        vec![Action::Submit { text, files }]
    }

    fn recall(&mut self, direction: isize) {
        let Some(history) = self.history.as_ref() else { return };
        let input = self.editor.text().to_owned();
        let editor = &self.editor;
        let found = self
            .navigator
            .move_by(history.entries(), direction, &input, || Prompt::from_editor(editor, None));
        if let Some(prompt) = found {
            self.editor.set_text(&prompt.text);
        }
    }

    fn mouse(&mut self, mouse: &MouseEvent) {
        match mouse.kind {
            MouseEventKind::ScrollUp => self.view.scroll_by(-WHEEL_LINES),
            MouseEventKind::ScrollDown => self.view.scroll_by(WHEEL_LINES),
            MouseEventKind::Up(MouseButton::Left) if mouse.row < self.areas.transcript => {
                self.view.toggle_at(usize::from(mouse.row));
            }
            MouseEventKind::Down(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left)
                if self.scrollbar
                    && mouse.column + 1 == self.areas.width
                    && mouse.row < self.areas.transcript =>
            {
                self.jump(mouse.row);
            }
            _ => {}
        }
    }

    /// Puts the part of the transcript under the pointer on screen.
    fn jump(&mut self, row: u16) {
        let height = usize::from(self.areas.transcript);
        let total = self.view.total_lines();
        let target = if usize::from(row) + 1 >= height {
            total
        } else {
            total.saturating_sub(height) * usize::from(row) / height.saturating_sub(1).max(1)
        };
        let delta = target.cast_signed() - self.view.top().cast_signed();
        self.view.scroll_by(delta);
    }
}

/// The sidebar shows beside a wide enough screen.
const SIDEBAR_WIDTH: u16 = 42;
const SIDEBAR_FROM: u16 = 121;

fn page_width(width: u16) -> u16 {
    if width >= SIDEBAR_FROM { width - SIDEBAR_WIDTH } else { width }
}
