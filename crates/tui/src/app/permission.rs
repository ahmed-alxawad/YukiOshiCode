//! The permission question, which takes the prompt's place while the service
//! waits for an answer.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::{Action, App};
use crate::color::Rgba;
use crate::view::{SYMBOLS, diff_preview};

/// One question of the service.
#[derive(Debug, Clone)]
pub(super) struct Permission {
    id: String,
    action: String,
    resources: Vec<String>,
    /// The patch of the edit that asks.
    patch: Option<String>,
    path: String,
    /// The message and call that ask.
    source: (String, String),
    /// The patterns a remembered answer would cover; empty when it cannot be.
    save: Vec<String>,
    choice: usize,
}

impl Permission {
    fn choices(&self) -> &'static [(&'static str, &'static str)] {
        const ALL: [(&str, &str); 3] =
            [("Allow once", "once"), ("Always allow", "always"), ("Reject", "reject")];
        const PLAIN: [(&str, &str); 2] = [("Allow once", "once"), ("Reject", "reject")];
        if self.save.is_empty() { &PLAIN } else { &ALL }
    }
}

impl App {
    pub(super) fn permissions_waiting(&self) -> bool {
        !self.permissions.is_empty()
    }

    /// Queues a question. The tool it names gives the patch of an edit.
    pub(super) fn ask(&mut self, data: &Value) -> bool {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let id = text(&data["id"]);
        if id.is_empty() || self.permissions.iter().any(|known| known.id == id) {
            return false;
        }
        let resources: Vec<String> = data["resources"]
            .as_array()
            .map(|items| items.iter().map(text).collect())
            .unwrap_or_default();
        let source = &data["source"];
        let file = self.transcript.tool_file(&text(&source["messageID"]), &text(&source["id"]));
        let asked = &data["metadata"]["files"][0];
        let (path, patch) = match (asked["patch"].as_str(), file) {
            (Some(patch), _) => (text(&asked["file"]), Some(patch.to_owned())),
            (None, Some(found)) => found,
            (None, None) => (resources.first().cloned().unwrap_or_default(), None),
        };
        self.permissions.push(Permission {
            id,
            action: text(&data["action"]),
            resources,
            patch,
            path,
            source: (text(&source["messageID"]), text(&source["id"])),
            save: data["save"]
                .as_array()
                .map(|items| items.iter().map(text).collect())
                .unwrap_or_default(),
            choice: 0,
        });
        self.mark_awaiting();
        true
    }

    /// The call that the shown question is about is drawn as a warning.
    pub(super) fn mark_awaiting(&mut self) {
        let place = self.permissions.first().and_then(|question| {
            let (message, call) = &question.source;
            self.transcript.tool_place(message, call)
        });
        self.view.set_awaiting(place);
    }

    pub(super) fn answered(&mut self, data: &Value) -> bool {
        let id = data["requestID"].as_str().unwrap_or_default();
        let before = self.permissions.len();
        self.permissions.retain(|question| question.id != id);
        self.mark_awaiting();
        before != self.permissions.len()
    }

    pub(super) fn permission_key(&mut self, key: &KeyEvent) -> Vec<Action> {
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let Some(question) = self.permissions.first_mut() else { return Vec::new() };
        let count = question.choices().len();
        let decision = match key.code {
            KeyCode::Left | KeyCode::Char('h') => {
                question.choice = (question.choice + count - 1) % count;
                return Vec::new();
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab => {
                question.choice = (question.choice + 1) % count;
                return Vec::new();
            }
            KeyCode::Enter => question.choices()[question.choice].1,
            KeyCode::Esc => "reject",
            _ => return Vec::new(),
        };
        let request = question.id.clone();
        self.permissions.remove(0);
        self.mark_awaiting();
        vec![Action::Reply { request, decision }]
    }

    /// The lines between the title and the buttons.
    fn permission_body(&self, question: &Permission) -> Vec<Line<'static>> {
        let style = &self.style;
        let text = Style::new().fg(style.text.to_color());
        let muted = Style::new().fg(style.muted.to_color());
        if question.choices()[question.choice].1 == "always" {
            return always_lines(question, text, muted);
        }
        let width = usize::from(self.areas.width.saturating_sub(9));
        if question.action == "edit" {
            let title = Line::from(vec![
                Span::raw("  "),
                Span::styled(SYMBOLS.reading, muted),
                Span::styled(format!(" Edit {}", question.path), text),
            ]);
            let mut lines = vec![title, Line::default()];
            if let Some(patch) = &question.patch {
                // The diff starts one column left of the text.
                lines.extend(diff_preview(&question.path, patch, width, style));
            }
            lines.extend([Line::default(), Line::default()]);
            return lines;
        }
        let shell = question.action == "shell";
        let lead = if shell { SYMBOLS.shell_prompt } else { "" };
        let resources = question.resources.iter();
        let shown = resources.map(|resource| Line::styled(format!("{lead}{resource}"), text));
        [Line::default()].into_iter().chain(shown).collect()
    }

    /// Rows the question takes: the title, the body with a blank row around it,
    /// three rows of buttons and the empty last row.
    pub(super) fn permission_height(&self, question: &Permission) -> u16 {
        let body = self.permission_body(question).len();
        u16::try_from(body).unwrap_or(u16::MAX).saturating_add(8)
    }

    pub(super) fn draw_permission(&self, frame: &mut Frame<'_>, area: Rect) {
        let Some(question) = self.permissions.first() else { return };
        let style = &self.style;
        let top = self.areas.transcript.saturating_add(1);
        let height = self.permission_height(question).saturating_sub(2);
        let width = area.width.saturating_sub(4);
        let fill = |frame: &mut Frame<'_>, row: u16, background: Rgba| {
            let y = top + row;
            if y >= area.height {
                return;
            }
            let bar = Style::new().fg(style.focused.to_color()).bg(style.raised.to_color());
            frame.buffer_mut().set_stringn(area.x + 2, y, SYMBOLS.bar, 1, bar);
            let rest = Rect { x: area.x + 3, y, width: width.saturating_sub(1), height: 1 };
            frame.buffer_mut().set_style(rest, Style::new().bg(background.to_color()));
        };
        let body = self.permission_body(question);
        let diff_width = usize::from(self.areas.width.saturating_sub(9));
        let buttons = height.saturating_sub(3);
        for row in 0..height {
            let background = if row >= buttons { style.raised_high } else { style.raised };
            fill(frame, row, background);
        }
        let put = |frame: &mut Frame<'_>, row: u16, column: u16, line: &Line<'_>| {
            let y = top + row;
            if y < area.height {
                let room = width.saturating_sub(column);
                frame.buffer_mut().set_line(area.x + 2 + column, y, line, room);
            }
        };
        let title = Line::from(vec![
            Span::styled("△ ", Style::new().fg(style.warning.to_color())),
            Span::styled("Permission required", Style::new().fg(style.text.to_color())),
        ]);
        put(frame, 1, 3, &title);
        for (row, line) in (2..).zip(&body) {
            // Rows of a diff are filled to their width and start one column left.
            let column = if line.width() == diff_width { 2 } else { 3 };
            put(frame, row, column, line);
        }
        let mut spans = Vec::new();
        for (index, (label, _)) in question.choices().iter().enumerate() {
            let chosen = Style::new().fg(style.on_focused.to_color()).bg(style.focused.to_color());
            let other = Style::new().fg(style.text.to_color());
            let look = if index == question.choice { chosen } else { other };
            if index > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(format!(" {label} "), look));
        }
        put(frame, buttons + 1, 3, &Line::from(spans));
        let key = Style::new().fg(style.text.to_color());
        let word = Style::new().fg(style.muted.to_color());
        let mut hints = vec![
            Span::styled("ctrl+f ", key),
            Span::styled("fullscreen", word),
            Span::styled("  ⇆ ", key),
            Span::styled("select", word),
            Span::styled("  enter ", key),
            Span::styled("confirm", word),
        ];
        if width < 60 {
            hints.drain(..2);
        }
        let hints = Line::from(hints);
        let used = u16::try_from(hints.width()).unwrap_or(width);
        put(frame, buttons + 1, width.saturating_sub(used + 3), &hints);
    }
}

/// What a remembered answer would allow, shown while that button is chosen.
fn always_lines(question: &Permission, text: Style, muted: Style) -> Vec<Line<'static>> {
    let all = question.save.len() == 1 && question.save[0] == "*";
    let first = if all {
        format!(" This will always allow {} for this project.", question.action)
    } else {
        " This will always allow the following patterns for this project.".to_owned()
    };
    let mut lines = vec![Line::default(), Line::styled(first, muted)];
    for pattern in question.save.iter().filter(|_| !all) {
        lines.push(Line::default());
        lines.push(Line::styled(format!(" - {pattern}"), text));
    }
    lines
}
