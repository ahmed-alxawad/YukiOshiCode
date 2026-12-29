//! The screen: the transcript with its scrollbar, the prompt box and the line
//! under it.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::App;
use crate::view::SYMBOLS;

/// Columns left and right of the prompt box, and between its bar and its text.
const MARGIN: u16 = 2;
const PADDING: u16 = 2;

/// Rows the prompt takes for `rows` rows of text: a blank row, the box with
/// three rows around the text, its lower edge, the folder line and a blank row.
pub(super) fn prompt_height(rows: u16) -> u16 {
    rows + 7
}

/// The columns the prompt's text has.
pub(super) fn text_width(width: u16) -> usize {
    usize::from(width.saturating_sub(2 * MARGIN + 1 + 2 * PADDING)).max(1)
}

impl App {
    pub fn draw(&mut self, frame: &mut Frame<'_>) {
        let area = frame.area();
        let style = Style::new().bg(self.style.background.to_color());
        frame.buffer_mut().set_style(area, style);
        if self.areas.sidebar > 0 {
            self.draw_sidebar(frame, area);
        }
        let area = Rect { width: self.areas.width.min(area.width), ..area };
        let transcript = Rect {
            height: self.areas.transcript.min(area.height),
            width: area.width.saturating_sub(u16::from(self.scrollbar)),
            ..area
        };
        self.view.render(transcript, frame.buffer_mut());
        if self.scrollbar {
            self.draw_scrollbar(frame, transcript);
        }
        if !self.view.is_sticky() {
            self.draw_jump_hint(frame, transcript);
        }
        if self.permissions_waiting() {
            self.draw_permission(frame, area);
        } else {
            self.draw_prompt(frame, area);
        }
    }

    fn draw_sidebar(&self, frame: &mut Frame<'_>, area: Rect) {
        let panel = Rect {
            x: area.x + self.areas.width,
            width: self.areas.sidebar.min(area.width.saturating_sub(self.areas.width)),
            ..area
        };
        let raised = Style::new().bg(self.style.raised.to_color());
        frame.buffer_mut().set_style(panel, raised);
        let room = usize::from(panel.width.saturating_sub(4));
        let title = Style::new().fg(self.style.text.to_color()).add_modifier(Modifier::BOLD);
        let muted = Style::new().fg(self.style.muted.to_color());
        if area.height > 2 {
            let buffer = frame.buffer_mut();
            buffer.set_stringn(panel.x + 2, area.y + 1, &self.title, room, title);
            let bottom = area.y + area.height - 2;
            buffer.set_stringn(panel.x + 2, bottom, &self.location, room, muted);
        }
    }

    fn draw_scrollbar(&self, frame: &mut Frame<'_>, beside: Rect) {
        let height = usize::from(beside.height);
        let total = self.view.total_lines().max(1);
        let thumb = (height * height / total).clamp(1, height.max(1));
        let room = total.saturating_sub(height).max(1);
        let at = (height - thumb) * self.view.top().min(room) / room;
        let track = Style::new().bg(self.style.raised.to_color());
        let bar = Style::new().bg(self.style.muted.to_color());
        for row in 0..beside.height {
            let inside = (at..at + thumb).contains(&usize::from(row));
            let position = (beside.right(), beside.y + row);
            if let Some(cell) = frame.buffer_mut().cell_mut(position) {
                cell.set_symbol(" ").set_style(if inside { bar } else { track });
            }
        }
    }

    fn draw_jump_hint(&self, frame: &mut Frame<'_>, transcript: Rect) {
        const HINT: &str = "Jump to latest ↓";
        let width = 16;
        let x = transcript.right().saturating_sub(width + 2);
        let y = self.areas.transcript;
        if y < frame.area().height {
            let style = Style::new().fg(self.style.muted.to_color());
            frame.buffer_mut().set_stringn(x, y, HINT, usize::from(width), style);
        }
    }

    /// The box: a blank row, the text, two more rows, its lower edge, the line
    /// with the folder and a blank row.
    fn draw_prompt(&mut self, frame: &mut Frame<'_>, area: Rect) {
        let rows = self.areas.prompt_rows;
        let top = self.areas.transcript.saturating_add(1);
        let width = area.width.saturating_sub(2 * MARGIN);
        let raised = Style::new().bg(self.style.raised_high.to_color());
        let edge = if self.editor.text().is_empty() {
            self.style.border
        } else {
            self.style.agent_color(0)
        };
        let bar = Style::new().fg(edge.to_color()).bg(self.style.background.to_color());
        let text = raised.fg(self.style.text.to_color());
        let (found, (cursor_row, cursor_column)) = self.editor.screen();
        let first = self.editor.scroll_top();
        for row in 0..rows + 3 {
            let y = top + row;
            if y >= area.height {
                return;
            }
            let inside = Rect { x: area.x + MARGIN + 1, y, width: width - 1, height: 1 };
            frame.buffer_mut().set_style(inside, raised);
            frame.buffer_mut().set_stringn(area.x + MARGIN, y, SYMBOLS.bar, 1, bar);
            let shown = (row >= 1 && row <= rows).then(|| first + usize::from(row) - 1);
            if let Some(range) = shown.and_then(|index| found.get(index))
                && let Some(words) = self.editor.text().get(range.clone())
            {
                let line = Line::from(Span::styled(words.replace('\t', "  "), text));
                let x = inside.x + PADDING;
                frame.buffer_mut().set_line(x, y, &line, inside.width.saturating_sub(PADDING));
            }
        }
        let cursor = cursor_row.checked_sub(first).and_then(|row| u16::try_from(row).ok());
        if let Some(row) = cursor.filter(|row| *row < rows) {
            let column = u16::try_from(cursor_column).unwrap_or(0);
            frame.set_cursor_position(Position {
                x: area.x + MARGIN + 1 + PADDING + column,
                y: top + 1 + row,
            });
        }
        self.draw_prompt_foot(frame, area, top + rows + 3, width);
    }

    fn draw_prompt_foot(&self, frame: &mut Frame<'_>, area: Rect, y: u16, width: u16) {
        if y >= area.height {
            return;
        }
        let edge = if self.editor.text().is_empty() {
            self.style.border
        } else {
            self.style.agent_color(0)
        };
        let background = self.style.background.to_color();
        let bar = Style::new().fg(edge.to_color()).bg(background);
        let lower = Style::new().fg(self.style.raised_high.to_color()).bg(background);
        frame.buffer_mut().set_stringn(area.x + MARGIN, y, "╹", 1, bar);
        let line = "▀".repeat(usize::from(width - 1));
        frame.buffer_mut().set_stringn(area.x + MARGIN + 1, y, &line, line.len(), lower);
        let y = y + 1;
        if y >= area.height {
            return;
        }
        let key = Style::new().fg(self.style.text.to_color());
        let muted = Style::new().fg(self.style.muted.to_color());
        let words = match &self.notice {
            Some(notice) => notice.clone(),
            None if self.transcript.running => "working, esc to interrupt".to_owned(),
            None => self.location.clone(),
        };
        let hints = Line::from(vec![
            Span::styled("shift+tab ", key),
            Span::styled("agents", muted),
            Span::styled("  ctrl+p ", key),
            Span::styled("commands", muted),
        ]);
        let used = u16::try_from(hints.width()).unwrap_or(width);
        let room = width.saturating_sub(used + 1);
        let x = area.x + MARGIN;
        frame.buffer_mut().set_stringn(x, y, &words, usize::from(room), muted);
        if width > used {
            frame.buffer_mut().set_line(x + width - used, y, &hints, used);
        }
    }
}
