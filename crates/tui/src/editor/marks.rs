//! The cursor rules around pasted summaries and the rows they are moved over. A summary is
//! one unit: moves step over it and Backspace or Delete take it whole. The rules apply only
//! while nothing is selected. Port of the atomic edit marks of OpenTUI's edit-buffer.zig.

use super::layout::{self, Row};
use super::{Editor, text};

/// Which edge a cursor inside a summary leaves by.
#[derive(Clone, Copy)]
pub(super) enum Toward {
    Nearer,
    Start,
    End,
}

impl Editor {
    fn atomic(&self) -> bool {
        !self.has_selection()
    }

    /// The summary around `position`, among those that satisfy `fits`.
    fn part_over(
        &self,
        position: usize,
        fits: impl Fn(usize, usize) -> bool,
    ) -> Option<(usize, usize)> {
        self.parts()
            .iter()
            .find(|part| {
                part.start <= position && position < part.end && fits(part.start, part.end)
            })
            .map(|part| (part.start, part.end))
    }

    /// The first position from `at` toward the end or the start that no summary surrounds.
    fn outside(&self, mut at: usize, to_end: bool) -> usize {
        while let Some(part) = self.parts().iter().find(|part| part.start < at && at < part.end) {
            at = if to_end { part.end } else { part.start };
        }
        at
    }

    pub(super) fn keep_outside(&mut self, toward: Toward) {
        if !self.atomic() {
            return;
        }
        let at = self.cursor;
        let start = self.outside(at, false);
        if start == at {
            return;
        }
        let end = self.outside(at, true);
        let text = self.text();
        let cell = |byte| text::cells_before(text, byte);
        let to_end = match toward {
            Toward::Nearer => cell(end) - cell(at) <= cell(at) - cell(start),
            Toward::End => true,
            Toward::Start => false,
        };
        self.cursor = if to_end { end } else { start };
    }

    /// One unit before the summaries that surround `start`.
    fn unit_before(&self, start: usize) -> usize {
        let edge = self.outside(start, false);
        let before = text::prev_boundary(self.text(), edge);
        if self.part_over(before, |_, _| true).is_some() { edge } else { before }
    }

    /// One step left or right.
    pub(super) fn move_step(&mut self, right: bool) {
        let at = self.cursor;
        let next = text::next_boundary(self.text(), at);
        if !self.atomic() {
            self.cursor = if right { next } else { text::prev_boundary(self.text(), at) };
            return;
        }
        let part = if right {
            let one_cell =
                text::cells_before(self.text(), next) == text::cells_before(self.text(), at) + 1;
            self.part_over(at, |start, _| start >= at).or_else(|| {
                one_cell.then(|| self.part_over(next, |start, _| start >= at)).flatten()
            })
        } else {
            let before = text::prev_boundary(self.text(), at);
            (at > 0).then(|| self.part_over(before, |_, end| end <= at)).flatten()
        };
        self.cursor = match part {
            Some((_, end)) if right => end,
            Some((start, _)) => self.unit_before(start),
            None if right => next,
            None => text::prev_boundary(self.text(), at),
        };
        self.keep_outside(if right { Toward::End } else { Toward::Start });
    }

    /// Moves to `target`, past a summary there as Left and Right do.
    pub(super) fn move_cursor_to(&mut self, target: usize) {
        let at = self.cursor;
        if !self.atomic() {
            self.cursor = target;
            return;
        }
        let part = if target > at {
            self.part_over(target, |start, _| start >= at)
        } else if target < at {
            self.part_over(target, |_, end| end <= at)
        } else {
            None
        };
        self.cursor = match part {
            Some((_, end)) if target > at => end,
            Some((start, _)) => self.unit_before(start),
            None => target,
        };
        self.keep_outside(if target > at {
            Toward::End
        } else if target < at {
            Toward::Start
        } else {
            Toward::Nearer
        });
    }

    /// Backspace or Delete: a summary that ends or starts at the cursor goes whole.
    pub(super) fn delete_step(&mut self, forward: bool) -> bool {
        let at = self.cursor;
        let before = text::prev_boundary(self.text(), at);
        let part = if !self.atomic() {
            None
        } else if forward {
            self.part_over(at, |start, _| start >= at)
        } else {
            (at > 0).then(|| self.part_over(before, |_, end| end <= at)).flatten()
        };
        let (from, to) = part.unwrap_or(if forward {
            (at, text::next_boundary(self.text(), at))
        } else {
            (before, at)
        });
        let deleted = self.delete_range(from, to);
        self.keep_outside(Toward::Nearer);
        deleted
    }

    fn rows(&self) -> Vec<Row> {
        layout::rows(self.text(), self.wrap, self.wrap_mode)
    }

    pub(super) fn on_first_row(&self) -> bool {
        layout::row_of(&self.rows(), self.cursor) == 0
    }

    pub(super) fn on_last_row(&self) -> bool {
        let rows = self.rows();
        layout::row_of(&rows, self.cursor) + 1 == rows.len()
    }

    /// The column of the cursor on its row, never past the row's width.
    fn column(&self, row: &Row) -> usize {
        let end = self.cursor.min(row.end).max(row.start);
        text::cells_before(&self.text()[row.start..end], end - row.start)
    }

    /// The position `column` cells into a row, staying on that row when it goes on below.
    fn on_row(&self, row: &Row, column: usize) -> usize {
        let mut column = column.min(row.width);
        if column == row.width && row.width > 0 && row.continues {
            column -= 1;
        }
        text::position_at_column(self.text(), row.start, row.end, column)
    }

    /// Where the cell that shows the cursor points back to. It differs from the cursor in a
    /// space that was dropped at a wrap.
    pub(super) fn screen_point(&self) -> usize {
        let rows = self.rows();
        let index = layout::row_of(&rows, self.cursor);
        let row = rows[index];
        // A row above the screen is not reached: the first shown row stands in for it.
        if let Some(shown) =
            rows.get(self.scroll_top).filter(|_| self.unscrolled && index < self.scroll_top)
        {
            return self.on_row(shown, self.column(&row));
        }
        if self.cursor < row.end {
            return self.cursor;
        }
        if row.continues {
            return self.on_row(&row, row.width);
        }
        // Spaces dropped at the end of a line all point to its end.
        text::line_end(self.text(), self.cursor)
    }

    /// Scrolls so that the cursor's row stays a margin away from the box's edges.
    pub(super) fn follow_cursor(&mut self) {
        let Some(height) = self.view_height.filter(|&height| height > 0) else {
            self.scroll_top = 0;
            return;
        };
        let rows = self.rows();
        let row = layout::row_of(&rows, self.cursor);
        let margin = (height / 5).max(1).min((height - 1) / 2);
        if row < self.scroll_top + margin {
            self.scroll_top = row.saturating_sub(margin);
        } else if row + margin >= self.scroll_top + height {
            self.scroll_top = row + margin + 1 - height;
        }
        self.scroll_top = self.scroll_top.min(rows.len().saturating_sub(height));
    }

    /// One row up or down, keeping the column. Nothing moves past the first or last row.
    pub(super) fn move_vertical(&mut self, down: bool) {
        let rows = self.rows();
        let index = layout::row_of(&rows, self.cursor);
        let target = if down { Some(index + 1) } else { index.checked_sub(1) };
        let from = self.cursor;
        if let Some(target) = target.and_then(|target| rows.get(target)) {
            let column = self.desired_column.unwrap_or_else(|| self.column(&rows[index]));
            self.desired_column = Some(column);
            self.cursor = self.on_row(target, column);
        }
        if self.atomic() {
            self.leave_part(from, down);
        }
    }

    /// After a vertical move into a summary: nearer its start, one unit before it, nearer its
    /// end, past it; but Down never goes back to or before `from`, and Up never past it.
    fn leave_part(&mut self, from: usize, down: bool) {
        let at = self.cursor;
        if let Some((start, end)) = self.part_over(at, |_, _| true) {
            let text = self.text();
            let cell = |byte| text::cells_before(text, byte);
            let nearer_start = cell(at) - cell(start) < cell(end) - cell(at);
            let before = text::prev_boundary(text, start);
            let end = self.outside(end, true);
            let to_start = if nearer_start { !down || before > from } else { !down && end >= from };
            self.cursor = if to_start { self.outside(before, down) } else { end };
        }
        self.keep_outside(if down { Toward::End } else { Toward::Start });
    }

    /// The start or end of the cursor's row on screen.
    pub(super) fn visual_edge_target(&self, end: bool) -> usize {
        let rows = self.rows();
        let row = rows[layout::row_of(&rows, self.cursor)];
        if end { self.on_row(&row, row.width) } else { row.start }
    }
}
