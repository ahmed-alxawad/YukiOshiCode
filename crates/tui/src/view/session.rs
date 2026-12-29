//! The scrollable session: messages laid out per width when they are needed,
//! a height for each message, and a viewport that draws only the lines on screen.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Line;

use super::layout::{self, with_leading_blank};
use super::model::{Assistant, Message, Part, Tool, ToolKind};
use super::style::{SPACING, ViewStyle};
use super::tools;
use crate::text::stream::MarkdownStream;

/// Below this width the transcript pads by one cell instead of two.
const NARROW_WIDTH: usize = 44;

/// One row of a message: its lines, and for text parts the stream that made them.
struct Row {
    lines: Vec<Line<'static>>,
    stream: Option<MarkdownStream>,
}

/// A message laid out at the current content width.
struct Laid {
    rows: Vec<Row>,
}

/// The transcript and its viewport. A message is laid out when it is first
/// shown, or by `refine` while the program is idle; until then its height is an
/// estimate. A scrolled-up view is anchored to a message and a line in it, so a
/// corrected estimate above never moves the text on screen.
pub struct SessionView {
    style: ViewStyle,
    width: usize,
    height: usize,
    /// The width of the content box: the terminal less the transcript's side padding.
    content: usize,
    /// The cells left of the content box.
    left: u16,
    messages: Vec<Message>,
    /// `None` until the message is laid out at the current width.
    laid: Vec<Option<Laid>>,
    /// Exact for laid-out messages, estimated for the others.
    heights: Vec<usize>,
    /// The sum of `heights`.
    total: usize,
    /// How many messages are not laid out yet.
    pending: usize,
    /// Every message at or after this index is laid out.
    unrefined_end: usize,
    /// The first visible line while the view does not follow the newest text.
    anchor: Anchor,
    sticky: bool,
    /// The shell calls whose whole output is shown, by message and part.
    expanded: HashSet<(usize, usize)>,
    /// The call that waits for a permission, by message and part.
    awaiting: Option<(usize, usize)>,
}

/// A line of the transcript, named so that it survives height corrections.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Anchor {
    message: usize,
    line: usize,
}

impl SessionView {
    pub fn new(style: ViewStyle, width: u16, height: u16) -> Self {
        let width = usize::from(width);
        let (content, left) = content_box(width);
        Self {
            style,
            width,
            height: usize::from(height),
            content,
            left,
            messages: Vec::new(),
            laid: Vec::new(),
            heights: Vec::new(),
            total: 0,
            pending: 0,
            unrefined_end: 0,
            anchor: Anchor::default(),
            sticky: true,
            expanded: HashSet::new(),
            awaiting: None,
        }
    }

    pub fn message_count(&self) -> usize {
        self.messages.len()
    }

    /// Every line of the transcript. An estimate while `pending_layout` is not zero.
    pub fn total_lines(&self) -> usize {
        self.total
    }

    /// The first visible line, counted like `total_lines`.
    pub fn top(&self) -> usize {
        if self.sticky {
            return self.total.saturating_sub(self.height);
        }
        let above: usize = self.heights[..self.anchor.message].iter().sum();
        above + self.anchor.line
    }

    /// Whether the view follows the newest text.
    pub fn is_sticky(&self) -> bool {
        self.sticky
    }

    /// How many messages still have an estimated height.
    pub fn pending_layout(&self) -> usize {
        self.pending
    }

    /// Lays out estimated messages, newest first, until `budget` is used up.
    /// Returns true while some are left. The text on screen does not move.
    pub fn refine(&mut self, budget: Duration) -> bool {
        let start = Instant::now();
        while self.pending > 0 && self.unrefined_end > 0 {
            self.unrefined_end -= 1;
            if self.laid[self.unrefined_end].is_none() {
                self.ensure(self.unrefined_end);
                if start.elapsed() >= budget {
                    break;
                }
            }
        }
        self.pending > 0
    }

    /// Adds a message at the end.
    pub fn push(&mut self, message: Message) {
        let height = estimated_height(&message, self.content);
        self.messages.push(message);
        self.laid.push(None);
        self.heights.push(height);
        self.total += height;
        self.pending += 1;
        self.unrefined_end = self.messages.len();
    }

    /// The message at `index`, as last given.
    pub fn message(&self, index: usize) -> Option<&Message> {
        self.messages.get(index)
    }

    /// Puts a changed message in place of the one at `index`; only that message
    /// is laid out again.
    pub fn replace(&mut self, index: usize, message: Message) {
        let (Some(slot), Some(laid)) = (self.messages.get_mut(index), self.laid.get_mut(index))
        else {
            return;
        };
        let height = estimated_height(&message, self.content);
        *slot = message;
        if laid.take().is_some() {
            self.pending += 1;
        }
        self.unrefined_end = self.unrefined_end.max(index + 1);
        self.set_height(index, height);
    }

    /// Opens or closes the collapsed shell output under screen row `row`.
    /// Returns whether something changed.
    pub fn toggle_at(&mut self, row: usize) -> bool {
        let start = self.visible_start();
        let at = self.lines_below(start, row);
        let (Some(Message::Assistant(assistant)), Some(Some(laid))) =
            (self.messages.get(at.message), self.laid.get(at.message))
        else {
            return false;
        };
        let mut line = at.line;
        let found = laid.rows.iter().position(|part| {
            let inside = line < part.lines.len();
            if !inside {
                line -= part.lines.len();
            }
            inside
        });
        let Some(part) = found else { return false };
        let Some(Part::Tool(Tool { kind: ToolKind::Shell { .. }, .. })) = assistant.parts.get(part)
        else {
            return false;
        };
        let key = (at.message, part);
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
        self.laid[at.message] = None;
        self.pending += 1;
        self.ensure(at.message);
        true
    }

    /// Appends text to a text part of an assistant message. Only the unfinished
    /// block of that part is parsed again.
    pub fn append_text(&mut self, message: usize, part: usize, piece: &str) {
        let Some(Message::Assistant(assistant)) = self.messages.get_mut(message) else {
            return;
        };
        let Some(Part::Text(text)) = assistant.parts.get_mut(part) else {
            return;
        };
        text.push_str(piece);
        let Some(laid) = self.laid[message].as_mut() else {
            let height = estimated_height(&self.messages[message], self.content);
            self.set_height(message, height);
            return;
        };
        let Some(row) = laid.rows.get_mut(part) else {
            return;
        };
        let Some(stream) = row.stream.as_mut() else {
            return;
        };
        stream.push(piece);
        row.lines = text_row(stream);
        let height = laid.rows.iter().map(|row| row.lines.len()).sum();
        self.set_height(message, height);
    }

    /// Changes the viewport. A new width makes every height an estimate again;
    /// a scrolled-up view keeps its first message.
    pub fn set_size(&mut self, width: u16, height: u16) {
        let width = usize::from(width);
        self.height = usize::from(height);
        if width == self.width {
            return;
        }
        self.width = width;
        (self.content, self.left) = content_box(width);
        self.total = 0;
        for index in 0..self.messages.len() {
            self.laid[index] = None;
            self.heights[index] = estimated_height(&self.messages[index], self.content);
            self.total += self.heights[index];
        }
        self.pending = self.messages.len();
        self.unrefined_end = self.messages.len();
    }

    /// Moves the view by `delta` lines. Moving up stops following the newest text;
    /// reaching the bottom starts following it again.
    pub fn scroll_by(&mut self, delta: isize) {
        let mut at = if self.sticky { self.bottom_anchor() } else { self.settled_anchor() };
        if delta < 0 {
            self.sticky = false;
            at = self.lines_above(at, delta.unsigned_abs());
        } else {
            at = self.lines_below(at, delta.unsigned_abs());
        }
        let bottom = self.bottom_anchor();
        if at >= bottom {
            at = bottom;
            self.sticky = true;
        }
        self.anchor = at;
    }

    pub fn page_up(&mut self) {
        self.scroll_by(-(self.page() as isize));
    }

    pub fn page_down(&mut self) {
        self.scroll_by(self.page() as isize);
    }

    pub fn to_top(&mut self) {
        self.sticky = false;
        self.anchor = Anchor::default();
    }

    pub fn to_bottom(&mut self) {
        self.sticky = true;
    }

    /// Draws the viewport into `area`. The view takes the area's size first.
    pub fn render(&mut self, area: Rect, buf: &mut Buffer) {
        self.set_size(area.width, area.height);
        buf.set_style(area, Style::new().bg(self.style.background.to_color()));
        let content_area = Rect { x: area.x + self.left, width: self.content as u16, ..area };
        let start = self.visible_start();
        let mut skip = start.line;
        let mut drawn = 0;
        for index in start.message..self.messages.len() {
            if drawn >= self.height {
                break;
            }
            self.ensure(index);
            drawn = self.draw_message(index, skip, drawn, content_area, buf);
            skip = 0;
        }
    }

    /// The first line to draw: the anchor, but never past the last full screen.
    fn visible_start(&mut self) -> Anchor {
        let bottom = self.bottom_anchor();
        if self.sticky {
            return bottom;
        }
        self.anchor = self.settled_anchor().min(bottom);
        self.anchor
    }

    /// Draws the lines of one message from line `skip` on, below the `drawn`
    /// lines already on screen. Returns the new count.
    fn draw_message(
        &self,
        index: usize,
        skip: usize,
        mut drawn: usize,
        area: Rect,
        buf: &mut Buffer,
    ) -> usize {
        let Some(laid) = self.laid[index].as_ref() else {
            return drawn;
        };
        for line in laid.rows.iter().flat_map(|row| &row.lines).skip(skip) {
            if drawn >= self.height {
                break;
            }
            buf.set_line(area.x, area.y + drawn as u16, line, area.width);
            drawn += 1;
        }
        drawn
    }

    /// The anchor of a view that follows the newest text.
    fn bottom_anchor(&mut self) -> Anchor {
        let mut filled = 0;
        for message in (0..self.messages.len()).rev() {
            self.ensure(message);
            filled += self.heights[message];
            if filled >= self.height {
                return Anchor { message, line: filled - self.height };
            }
        }
        Anchor::default()
    }

    /// The anchor, with its line inside its message at the current width.
    fn settled_anchor(&mut self) -> Anchor {
        let mut at = self.anchor;
        if at.message >= self.messages.len() {
            return Anchor::default();
        }
        self.ensure(at.message);
        at.line = at.line.min(self.heights[at.message].saturating_sub(1));
        at
    }

    fn lines_above(&mut self, mut at: Anchor, mut count: usize) -> Anchor {
        while count > at.line {
            if at.message == 0 {
                return Anchor::default();
            }
            count -= at.line;
            at.message -= 1;
            self.ensure(at.message);
            at.line = self.heights[at.message];
        }
        at.line -= count;
        at
    }

    fn lines_below(&mut self, mut at: Anchor, count: usize) -> Anchor {
        at.line = at.line.saturating_add(count);
        while at.message + 1 < self.messages.len() {
            self.ensure(at.message);
            let height = self.heights[at.message];
            if at.line < height {
                break;
            }
            at.line -= height;
            at.message += 1;
        }
        at
    }

    /// Lays a message out if that was not done yet, and corrects its height.
    fn ensure(&mut self, index: usize) {
        if self.laid[index].is_some() {
            return;
        }
        let mut laid = self.lay_out(&self.messages[index]);
        self.open_expanded(index, &mut laid);
        self.warn_awaiting(index, &mut laid);
        let height = laid.rows.iter().map(|row| row.lines.len()).sum();
        self.laid[index] = Some(laid);
        self.pending -= 1;
        self.set_height(index, height);
    }

    fn open_expanded(&self, index: usize, laid: &mut Laid) {
        let Some(Message::Assistant(assistant)) = self.messages.get(index) else { return };
        for &(_, part) in self.expanded.iter().filter(|(message, _)| *message == index) {
            if let (Some(Part::Tool(tool)), Some(row)) =
                (assistant.parts.get(part), laid.rows.get_mut(part))
            {
                let lines = tools::open_tool_lines(tool, self.content, &self.style);
                row.lines = with_leading_blank(lines);
            }
        }
    }

    /// Names the call that waits for a permission; it is drawn in the warning colour.
    pub fn set_awaiting(&mut self, call: Option<(usize, usize)>) {
        let before = std::mem::replace(&mut self.awaiting, call);
        if before == call {
            return;
        }
        for (message, _) in [before, call].into_iter().flatten() {
            if self.laid.get(message).is_some_and(Option::is_some) {
                self.laid[message] = None;
                self.pending += 1;
                self.ensure(message);
            }
        }
    }

    fn warn_awaiting(&self, index: usize, laid: &mut Laid) {
        let Some((message, part)) = self.awaiting else { return };
        if message != index {
            return;
        }
        let Some(Message::Assistant(assistant)) = self.messages.get(index) else { return };
        if let (Some(Part::Tool(tool)), Some(row)) =
            (assistant.parts.get(part), laid.rows.get_mut(part))
        {
            tools::warn(tool, &mut row.lines, &self.style);
        }
    }

    fn set_height(&mut self, index: usize, height: usize) {
        self.total = self.total - self.heights[index] + height;
        self.heights[index] = height;
    }

    fn lay_out(&self, message: &Message) -> Laid {
        Laid { rows: self.build_rows(message) }
    }

    fn build_rows(&self, message: &Message) -> Vec<Row> {
        match message {
            Message::User { .. } => layout::message_rows(message, self.content, &self.style)
                .into_iter()
                .map(|lines| Row { lines, stream: None })
                .collect(),
            Message::Assistant(assistant) => self.assistant_rows(assistant),
        }
    }

    /// One row per part, so that a part's index is its row's index. A run of
    /// read, grep and glob calls is drawn by its first part; the rest of the run
    /// have empty rows.
    fn assistant_rows(&self, assistant: &Assistant) -> Vec<Row> {
        let parts = &assistant.parts;
        let mut rows = Vec::with_capacity(parts.len() + 1);
        let mut index = 0;
        while index < parts.len() {
            let end = tools::exploration_run_end(parts, index);
            if end == index {
                rows.push(self.part_row(&parts[index]));
                index += 1;
                continue;
            }
            let calls: Vec<&Tool> = parts[index..end]
                .iter()
                .filter_map(|part| match part {
                    Part::Tool(tool) => Some(tool),
                    _ => None,
                })
                .collect();
            let lines = with_leading_blank(tools::exploration_lines(
                &calls,
                end < parts.len(),
                self.content,
                &self.style,
            ));
            rows.push(Row { lines, stream: None });
            rows.extend((index + 1..end).map(|_| Row { lines: Vec::new(), stream: None }));
            index = end;
        }
        let lines = with_leading_blank(layout::footer_lines(assistant, self.content, &self.style));
        rows.push(Row { lines, stream: None });
        rows
    }

    fn part_row(&self, part: &Part) -> Row {
        match part {
            Part::Text(text) => {
                let mut stream =
                    MarkdownStream::new(layout::text_width(self.content), self.style.markdown);
                stream.push(text);
                let lines = text_row(&mut stream);
                Row { lines, stream: Some(stream) }
            }
            other => Row {
                lines: with_leading_blank(layout::part_lines(other, self.content, &self.style)),
                stream: None,
            },
        }
    }

    fn page(&self) -> usize {
        self.height.saturating_sub(1).max(1)
    }
}

/// A cheap guess of a message's height: its wrapped source lines and a few lines
/// for each row. It only has to be close enough for the scroll bar.
fn estimated_height(message: &Message, width: usize) -> usize {
    let wrapped =
        |text: &str| -> usize { text.lines().map(|line| line.len() / width.max(1) + 1).sum() };
    match message {
        Message::User { text } => wrapped(text) + 3,
        Message::Assistant(assistant) => {
            let parts: usize = assistant
                .parts
                .iter()
                .map(|part| match part {
                    Part::Text(text) | Part::Reasoning(text) => wrapped(text) + 1,
                    Part::Tool(_) => 4,
                })
                .sum();
            parts + 2
        }
    }
}

/// The content box of a terminal `width` cells wide, and the cells left of it.
/// The transcript pads both sides by two cells, or by one on a narrow terminal.
fn content_box(width: usize) -> (usize, u16) {
    let pad = if width < NARROW_WIDTH { 1 } else { 2 };
    (width.saturating_sub(2 * pad).max(1), pad as u16)
}

/// The lines of a text row: the finished blocks, then the unfinished tail, indented under the turn.
fn text_row(stream: &mut MarkdownStream) -> Vec<Line<'static>> {
    let mut lines = stream.lines();
    if lines.is_empty() {
        return Vec::new();
    }
    layout::indent(&mut lines, SPACING.inset);
    with_leading_blank(lines)
}
