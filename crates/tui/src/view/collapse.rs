//! Shortening of tool output to a few lines. The rules are the ones the
//! TypeScript session uses for shell output, so the same text is kept.

use unicode_segmentation::UnicodeSegmentation;

use crate::width::grapheme_width;

/// Shows the first lines of a tool output, with an ellipsis on the last shown line.
/// Returns the text and whether anything was left out.
pub(super) fn collapse_output(output: &str, max_lines: usize, max_chars: usize) -> (String, bool) {
    let lines: Vec<&str> = output.split('\n').collect();
    if lines.len() <= max_lines && output.chars().count() <= max_chars {
        return (output.to_owned(), false);
    }
    let mut visible: Vec<String> =
        lines.iter().take(max_lines).map(|line| (*line).to_owned()).collect();
    if lines.len() > max_lines
        && let Some(last) = visible.last_mut()
    {
        last.push('…');
    }
    let preview = visible.join("\n");
    if preview.chars().count() > max_chars {
        let kept: String = preview.chars().take(max_chars.saturating_sub(1)).collect();
        return (format!("{kept}…"), true);
    }
    (preview, true)
}

/// Shows the last lines of a tool output and says how many earlier lines were left out.
pub(super) fn collapse_tail(output: &str, max_lines: usize, max_chars: usize) -> String {
    let lines: Vec<&str> = output.split('\n').collect();
    if lines.len() <= max_lines && output.chars().count() <= max_chars {
        return output.to_owned();
    }
    let count = lines.len().saturating_sub(max_lines.saturating_sub(1)).max(1);
    let noun = if count == 1 { "line" } else { "lines" };
    let label = format!("({count} earlier {noun})");
    if max_lines <= 1 {
        return label;
    }
    let skip = lines.len().saturating_sub(max_lines - 1);
    let preview: Vec<char> = lines[skip..].join("\n").chars().collect();
    let label_len = label.chars().count();
    let available = max_chars.saturating_sub(label_len + 1);
    if available == 0 {
        return label;
    }
    let start = preview.len().saturating_sub(available);
    let tail: String = preview[start..].iter().collect();
    format!("{label}\n{tail}")
}

/// Shell output under a command: the command takes its lines first, then the output gets the rest.
pub(super) fn collapse_shell_output(
    command: &str,
    output: &str,
    max_lines: usize,
    max_chars: usize,
) -> (String, String) {
    if command.is_empty() {
        let (_, overflow) = collapse_output(output, max_lines, max_chars);
        let text =
            if overflow { collapse_tail(output, max_lines, max_chars) } else { output.to_owned() };
        return (String::new(), text);
    }
    let command_lines = max_lines.min(2);
    let line_chars = (max_chars / max_lines.max(1)).max(1);
    let (shown_command, command_used) = collapse_command(command, command_lines, line_chars);
    if output.is_empty() {
        return (shown_command, String::new());
    }
    let lines = max_lines.saturating_sub(command_used + 1).max(1);
    let chars = max_chars.saturating_sub(shown_command.chars().count() + 2).max(1);
    let (_, overflow) = collapse_output(output, lines, chars);
    let text = if overflow { collapse_tail(output, lines, chars) } else { output.to_owned() };
    (shown_command, text)
}

/// Fits a command into `max_lines` lines of `line_width` cells, ending it with an ellipsis when cut.
/// Returns the text and the number of lines it takes.
fn collapse_command(command: &str, max_lines: usize, line_width: usize) -> (String, usize) {
    let mut visible = String::new();
    let mut lines = 1;
    let mut width = 0;
    for grapheme in command.graphemes(true) {
        if grapheme == "\n" {
            if lines >= max_lines {
                return (finish_command(visible), lines);
            }
            visible.push('\n');
            lines += 1;
            width = 0;
            continue;
        }
        let next = grapheme_width(grapheme);
        if width + next > line_width {
            if lines >= max_lines {
                return (finish_command(visible), lines);
            }
            lines += 1;
            width = 0;
        }
        visible.push_str(grapheme);
        width += next;
    }
    (command.to_owned(), lines)
}

fn finish_command(mut visible: String) -> String {
    visible.push('…');
    visible
}
