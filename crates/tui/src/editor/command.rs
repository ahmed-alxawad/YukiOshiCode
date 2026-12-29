//! Command names from the key table, mapped to editor operations. The names and their default
//! keys are in src/keys/defaults.json.

use super::{Editor, EditorError, text, words};

/// What a command did, so the caller knows whether to redraw, submit, or walk the history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing happened.
    Unchanged,
    /// The cursor or selection moved, or the text changed.
    Changed,
    /// The prompt should be sent.
    Submit,
    /// Up was pressed at the start of the text: the caller shows the previous history entry.
    HistoryPrevious,
    /// Down was pressed at the end of the text: the caller shows the next history entry.
    HistoryNext,
}

const NAMES: &[&str] = &[
    "input.submit",
    "input.newline",
    "input.move.left",
    "input.move.right",
    "input.move.up",
    "input.move.down",
    "input.select.left",
    "input.select.right",
    "input.select.up",
    "input.select.down",
    "input.line.home",
    "input.line.end",
    "input.select.line.home",
    "input.select.line.end",
    "input.visual.line.home",
    "input.visual.line.end",
    "input.select.visual.line.home",
    "input.select.visual.line.end",
    "input.buffer.home",
    "input.buffer.end",
    "input.select.buffer.home",
    "input.select.buffer.end",
    "input.delete.line",
    "input.delete.to.line.end",
    "input.delete.to.line.start",
    "input.backspace",
    "input.delete",
    "input.undo",
    "input.redo",
    "input.word.forward",
    "input.word.backward",
    "input.select.word.forward",
    "input.select.word.backward",
    "input.delete.word.forward",
    "input.delete.word.backward",
    "input.select.all",
    "prompt.history.previous",
    "prompt.history.next",
];

/// Every command name the editor runs.
pub fn command_names() -> &'static [&'static str] {
    NAMES
}

#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

pub(super) fn run(editor: &mut Editor, name: &str) -> Result<Outcome, EditorError> {
    let before = editor.view_state();
    let outcome = match name {
        "input.submit" => Outcome::Submit,
        "input.newline" => {
            editor.clear_selection();
            editor.apply(editor.cursor, editor.cursor, "\n");
            Outcome::Changed
        }
        "input.move.left" => horizontal(editor, Side::Left, false),
        "input.move.right" => horizontal(editor, Side::Right, false),
        "input.select.left" => horizontal(editor, Side::Left, true),
        "input.select.right" => horizontal(editor, Side::Right, true),
        "input.move.up" => vertical(editor, false, false),
        "input.move.down" => vertical(editor, true, false),
        "input.select.up" => vertical(editor, false, true),
        "input.select.down" => vertical(editor, true, true),
        "input.line.home" => line_edge(editor, Side::Left, false),
        "input.line.end" => line_edge(editor, Side::Right, false),
        "input.select.line.home" => line_edge(editor, Side::Left, true),
        "input.select.line.end" => line_edge(editor, Side::Right, true),
        "input.visual.line.home" => visual_edge(editor, Side::Left, false),
        "input.visual.line.end" => visual_edge(editor, Side::Right, false),
        "input.select.visual.line.home" => visual_edge(editor, Side::Left, true),
        "input.select.visual.line.end" => visual_edge(editor, Side::Right, true),
        "input.buffer.home" => buffer_edge(editor, Side::Left, false),
        "input.buffer.end" => buffer_edge(editor, Side::Right, false),
        "input.select.buffer.home" => buffer_edge(editor, Side::Left, true),
        "input.select.buffer.end" => buffer_edge(editor, Side::Right, true),
        "input.delete.line" => {
            editor.clear_selection();
            changed(delete_line(editor))
        }
        "input.delete.to.line.end" => changed(delete_to_line_edge(editor, Side::Right)),
        "input.delete.to.line.start" => changed(delete_to_line_edge(editor, Side::Left)),
        "input.backspace" => changed(editor.delete_selection() || editor.delete_step(false)),
        "input.delete" => changed(editor.delete_selection() || editor.delete_step(true)),
        "input.undo" => changed(editor.undo()),
        "input.redo" => changed(editor.redo()),
        "input.word.forward" => word(editor, false, false),
        "input.word.backward" => word(editor, true, false),
        "input.select.word.forward" => word(editor, false, true),
        "input.select.word.backward" => word(editor, true, true),
        "input.delete.word.forward" => changed(delete_word(editor, false)),
        "input.delete.word.backward" => changed(delete_word(editor, true)),
        "input.select.all" => select_all(editor),
        "prompt.history.previous" => history_previous(editor),
        "prompt.history.next" => history_next(editor),
        other => return Err(EditorError::UnknownCommand(other.to_string())),
    };
    if outcome == Outcome::Changed && editor.view_state() == before {
        return Ok(Outcome::Unchanged);
    }
    Ok(outcome)
}

fn changed(did: bool) -> Outcome {
    if did { Outcome::Changed } else { Outcome::Unchanged }
}

/// Left and right by one grapheme. Without `select`, a selection collapses to its near edge
/// and the cursor stays where that edge is.
fn horizontal(editor: &mut Editor, side: Side, select: bool) -> Outcome {
    let right = matches!(side, Side::Right);
    if !select && editor.collapse_selection(right) {
        return Outcome::Changed;
    }
    editor.desired_column = None;
    editor.before_move(select);
    editor.move_step(right);
    editor.after_move(select);
    Outcome::Changed
}

fn vertical(editor: &mut Editor, down: bool, select: bool) -> Outcome {
    editor.before_move(select);
    editor.move_vertical(down);
    editor.after_move(select);
    Outcome::Changed
}

/// Home and End. As in OpenTUI, Home at the start of a line goes to the start of the line
/// above's end, and End at the end of a line goes to the start of the next one.
fn line_edge(editor: &mut Editor, side: Side, select: bool) -> Outcome {
    let right = matches!(side, Side::Right);
    if !select && editor.collapse_selection(right) {
        return Outcome::Changed;
    }
    editor.desired_column = None;
    editor.before_move(select);
    let text = editor.text();
    let start = text::line_start(text, editor.cursor);
    let end = text::line_end(text, editor.cursor);
    editor.cursor = match side {
        Side::Left if editor.cursor == start && start > 0 => start - 1,
        Side::Left => start,
        Side::Right if editor.cursor == end && end < text.len() => end + 1,
        Side::Right => end,
    };
    editor.after_move(select);
    Outcome::Changed
}

fn buffer_edge(editor: &mut Editor, side: Side, select: bool) -> Outcome {
    let right = matches!(side, Side::Right);
    if !select && editor.collapse_selection(right) {
        return Outcome::Changed;
    }
    editor.desired_column = None;
    editor.before_move(select);
    editor.cursor = if right { editor.text().len() } else { 0 };
    editor.after_move(select);
    Outcome::Changed
}

fn visual_edge(editor: &mut Editor, side: Side, select: bool) -> Outcome {
    let right = matches!(side, Side::Right);
    if !select && editor.collapse_selection(right) {
        return Outcome::Changed;
    }
    editor.desired_column = None;
    editor.before_move(select);
    editor.cursor = editor.visual_edge_target(right);
    editor.after_move(select);
    Outcome::Changed
}

fn word(editor: &mut Editor, backward: bool, select: bool) -> Outcome {
    if !select && editor.collapse_selection(!backward) {
        return Outcome::Changed;
    }
    editor.desired_column = None;
    editor.before_move(select);
    editor.move_cursor_to(word_target(editor, backward));
    editor.after_move(select);
    Outcome::Changed
}

fn word_target(editor: &Editor, backward: bool) -> usize {
    if backward {
        words::word_backward(editor.text(), editor.cursor)
    } else {
        words::word_forward(editor.text(), editor.cursor)
    }
}

fn select_all(editor: &mut Editor) -> Outcome {
    editor.desired_column = None;
    editor.clear_selection();
    editor.cursor = 0;
    editor.before_move(true);
    editor.cursor = editor.text().len();
    editor.after_move(true);
    Outcome::Changed
}

/// Deletes the logical line the cursor is on, with one of its newlines so no empty line is left.
fn delete_line(editor: &mut Editor) -> bool {
    let text = editor.text();
    let start = text::line_start(text, editor.cursor);
    let end = text::line_end(text, editor.cursor);
    let (from, to) = if end < text.len() {
        (start, end + 1)
    } else if start > 0 {
        (start - 1, end)
    } else {
        (start, end)
    };
    editor.delete_range(from, to)
}

/// Deletes to the start or end of the line. Unlike the other deletions it keeps a selection,
/// which then covers the same cells of the new text.
fn delete_to_line_edge(editor: &mut Editor, side: Side) -> bool {
    let text = editor.text();
    let (from, to) = match side {
        Side::Left => {
            let start = text::line_start(text, editor.cursor);
            if start == editor.cursor {
                return start > 0 && editor.delete_step(false);
            }
            (start, editor.cursor)
        }
        Side::Right => (editor.cursor, text::line_end(text, editor.cursor)),
    };
    editor.delete_range(from, to)
}

fn delete_word(editor: &mut Editor, backward: bool) -> bool {
    if editor.delete_selection() {
        return true;
    }
    let target = word_target(editor, backward);
    let deleted = if backward {
        editor.delete_range(target, editor.cursor)
    } else {
        editor.delete_range(editor.cursor, target)
    };
    editor.clear_selection();
    deleted
}

/// Up at the start of the text, or on the first row, shows the previous history entry. Before
/// that it moves the cursor to the start, as the prompt does.
fn history_previous(editor: &mut Editor) -> Outcome {
    if editor.cursor == 0 {
        return Outcome::HistoryPrevious;
    }
    if editor.on_first_row() {
        return buffer_edge(editor, Side::Left, false);
    }
    vertical(editor, false, false)
}

/// Down at the end of the text shows the next history entry. Before that it moves the cursor to
/// the end of the text or the next row.
fn history_next(editor: &mut Editor) -> Outcome {
    if editor.cursor == editor.text().len() {
        return Outcome::HistoryNext;
    }
    if editor.on_last_row() {
        return buffer_edge(editor, Side::Right, false);
    }
    vertical(editor, true, false)
}
