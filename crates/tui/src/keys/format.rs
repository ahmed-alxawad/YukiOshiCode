//! Display text of bindings, as the help and the hints show them: arrows for the
//! navigation keys, `alt` for meta, `enter` for return.

use super::parse::Piece;
use super::stroke::Part;
use super::table::Binding;

/// Key names shown with a shorter or symbolic label.
const KEY_LABELS: [(&str, &str); 7] = [
    ("up", "↑"),
    ("down", "↓"),
    ("left", "←"),
    ("right", "→"),
    ("pageup", "pgup"),
    ("pagedown", "pgdn"),
    ("delete", "del"),
];

/// Formats one stroke. The leader token shows the configured leader key.
pub fn format_part(part: &Part, leader_label: &str) -> String {
    if part.leader {
        return leader_label.to_owned();
    }
    let mods = &part.stroke.mods;
    let mut labels: Vec<&str> = Vec::new();
    for (on, label) in [
        (mods.ctrl, "ctrl"),
        (mods.shift, "shift"),
        (mods.meta, "alt"),
        (mods.super_key, "super"),
        (mods.hyper, "hyper"),
    ] {
        if on {
            labels.push(label);
        }
    }
    let text = part.stroke.name.text();
    let name: &str = if text == "return" { "enter" } else { &text };
    let shown = KEY_LABELS.iter().find(|(key, _)| *key == name).map_or(name, |(_, label)| label);
    let mut out = labels.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(shown);
    out
}

/// Formats a sequence of strokes separated by spaces, e.g. `g g`.
pub fn format_sequence(parts: &[Part], leader_label: &str) -> String {
    parts.iter().map(|part| format_part(part, leader_label)).collect::<Vec<_>>().join(" ")
}

/// Formats the distinct sequences of a command, separated by `, `. `None` without bindings.
pub fn format_bindings(bindings: &[Binding], leader_label: &str) -> Option<String> {
    format_sequences(bindings.iter().map(|binding| binding.sequence.as_slice()), leader_label)
}

/// The same for the pieces of one key string.
pub fn format_pieces(pieces: &[Piece], leader_label: &str) -> Option<String> {
    format_sequences(pieces.iter().map(|piece| piece.parts.as_slice()), leader_label)
}

fn format_sequences<'a>(
    sequences: impl Iterator<Item = &'a [Part]>,
    leader_label: &str,
) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for sequence in sequences {
        let text = format_sequence(sequence, leader_label);
        if text.is_empty() || seen.contains(&text) {
            continue;
        }
        seen.push(text);
    }
    if seen.is_empty() { None } else { Some(seen.join(", ")) }
}
