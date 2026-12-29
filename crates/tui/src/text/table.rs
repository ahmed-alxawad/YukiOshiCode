//! Tables drawn as a grid, as OpenTUI draws them with `style: "grid"` and one
//! cell of padding on each side.
//!
//! Each column starts at the width of its widest cell plus padding. A table
//! narrower than the view gets its spare cells shared out evenly, the first
//! columns taking one more cell each when they do not divide. A table wider
//! than the view is cut: every column is capped at the same width, and the
//! columns that are narrower than the cap keep their width. Cell text wraps
//! inside its column, so a row takes as many lines as its tallest cell.

use pulldown_cmark::Alignment;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::text::markdown::{MarkdownPalette, Piece, Role, Table, piece_style, style};
use crate::text::wrap::wrap_spans;
use crate::width::string_width;
use ratatui::style::Modifier;

const CELL_PADDING: usize = 1;

pub(crate) fn layout(
    table: &Table,
    width: usize,
    palette: &MarkdownPalette,
    out: &mut Vec<Line<'static>>,
) {
    let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
    let widths = column_widths(table, columns, width);
    let border = style(palette.border);
    out.push(rule(&widths, ('┌', '┬', '┐'), border));
    for (index, row) in table.rows.iter().enumerate() {
        out.extend(row_lines(row, &widths, &table.alignments, palette, index == 0));
        if index + 1 < table.rows.len() {
            out.push(rule(&widths, ('├', '┼', '┤'), border));
        }
    }
    out.push(rule(&widths, ('└', '┴', '┘'), border));
}

/// The width of each column, borders excluded.
fn column_widths(table: &Table, columns: usize, width: usize) -> Vec<usize> {
    let mut natural = vec![2 * CELL_PADDING; columns];
    for row in &table.rows {
        for (column, cell) in row.iter().enumerate() {
            natural[column] = natural[column].max(cell_text_width(cell) + 2 * CELL_PADDING);
        }
    }
    let budget = width.saturating_sub(columns + 1);
    let total: usize = natural.iter().sum();
    if total <= budget {
        return spread(&natural, budget - total);
    }
    cap(&natural, budget)
}

/// Gives `spare` extra cells to the columns, evenly, earlier columns first.
fn spread(natural: &[usize], spare: usize) -> Vec<usize> {
    let share = spare / natural.len();
    let extra = spare % natural.len();
    natural
        .iter()
        .enumerate()
        .map(|(column, cells)| cells + share + usize::from(column < extra))
        .collect()
}

/// Caps every column at one common width so that the columns fit `budget`.
fn cap(natural: &[usize], budget: usize) -> Vec<usize> {
    let fitted = |limit: usize| -> usize { natural.iter().map(|cells| (*cells).min(limit)).sum() };
    let largest = natural.iter().copied().max().unwrap_or(0);
    let limit = (0..=largest).rev().find(|limit| fitted(*limit) <= budget).unwrap_or(0);
    let mut left = budget - fitted(limit);
    natural
        .iter()
        .map(|cells| {
            if *cells <= limit {
                return *cells;
            }
            let bonus = usize::from(left > 0);
            left -= bonus;
            limit + bonus
        })
        .collect()
}

fn cell_text_width(cell: &[Piece]) -> usize {
    cell.iter().map(|piece| string_width(&piece.text)).sum()
}

fn rule(
    widths: &[usize],
    (left, middle, right): (char, char, char),
    style: Style,
) -> Line<'static> {
    let mut text = String::new();
    text.push(left);
    for (index, width) in widths.iter().enumerate() {
        if index > 0 {
            text.push(middle);
        }
        text.extend(std::iter::repeat_n('─', *width));
    }
    text.push(right);
    Line::styled(text, style)
}

/// The lines of one row: each cell wrapped in its column, the row as tall as its tallest cell.
fn row_lines(
    row: &[Vec<Piece>],
    widths: &[usize],
    alignments: &[Alignment],
    palette: &MarkdownPalette,
    header: bool,
) -> Vec<Line<'static>> {
    let border = style(palette.border);
    let empty = Vec::new();
    let cells: Vec<Vec<Line<'static>>> = widths
        .iter()
        .enumerate()
        .map(|(column, width)| {
            let cell = row.get(column).unwrap_or(&empty);
            wrapped_cell(cell, width.saturating_sub(2 * CELL_PADDING).max(1), palette, header)
        })
        .collect();
    let height = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
    (0..height)
        .map(|index| {
            let mut spans = vec![Span::styled("│".to_owned(), border)];
            for (column, width) in widths.iter().enumerate() {
                let alignment = alignments.get(column).copied().unwrap_or(Alignment::None);
                let text =
                    cells[column].get(index).map_or_else(Vec::new, |line| line.spans.clone());
                let inner = width.saturating_sub(2 * CELL_PADDING);
                spans.extend(aligned(text, inner, alignment));
                spans.push(Span::styled("│".to_owned(), border));
            }
            Line::from(spans)
        })
        .collect()
}

/// Wraps the pieces of one cell to `inner` cells.
fn wrapped_cell(
    cell: &[Piece],
    inner: usize,
    palette: &MarkdownPalette,
    header: bool,
) -> Vec<Line<'static>> {
    let spans: Vec<Span<'_>> = cell
        .iter()
        .map(|piece| {
            Span::styled(
                piece.text.replace('\u{0}', " "),
                match header {
                    true => piece_style(Role::Heading, Modifier::BOLD, palette),
                    false => piece_style(piece.role, piece.modifiers, palette),
                },
            )
        })
        .collect();
    wrap_spans(&spans, inner)
}

/// The spans of one cell line, padded to `inner` cells in the column's alignment.
fn aligned(text: Vec<Span<'static>>, inner: usize, alignment: Alignment) -> Vec<Span<'static>> {
    let used: usize =
        text.iter().map(|span| string_width(span.content.as_ref())).sum::<usize>().min(inner);
    let free = inner - used;
    let (left, right) = match alignment {
        Alignment::Right => (free, 0),
        Alignment::Center => (free / 2, free - free / 2),
        Alignment::Left | Alignment::None => (0, free),
    };
    let mut spans = vec![Span::raw(" ".repeat(CELL_PADDING + left))];
    spans.extend(text);
    spans.push(Span::raw(" ".repeat(right + CELL_PADDING)));
    spans
}
