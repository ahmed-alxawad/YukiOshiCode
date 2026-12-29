//! One cell as it can be seen, to compare a drawn buffer with a recorded screen.

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier};
use serde_json::Value;
use unicode_width::UnicodeWidthChar;

/// What can be seen of one cell.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub symbol: String,
    /// A blank cell shows no foreground colour and no attributes.
    pub text: Option<(Color, Modifier)>,
    pub background: Color,
}

fn look(symbol: &str, foreground: Color, background: Color, modifiers: Modifier) -> Look {
    let blank = symbol.trim().is_empty();
    Look {
        symbol: if blank { " ".to_owned() } else { symbol.to_owned() },
        text: (!blank).then_some((foreground, modifiers)),
        background,
    }
}

fn colour(hex: &str) -> Color {
    let byte = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex colour");
    Color::Rgb(byte(1), byte(3), byte(5))
}

/// The attribute bits of OpenTUI.
fn modifiers(bits: u64) -> Modifier {
    const BITS: [(u64, Modifier); 5] = [
        (1, Modifier::BOLD),
        (2, Modifier::DIM),
        (4, Modifier::ITALIC),
        (8, Modifier::UNDERLINED),
        (128, Modifier::CROSSED_OUT),
    ];
    BITS.iter()
        .filter(|(bit, _)| bits & bit != 0)
        .fold(Modifier::empty(), |all, (_, modifier)| all | *modifier)
}

/// The cells of one recorded row, one per column.
pub fn expected_row(spans: &Value) -> Vec<Look> {
    let mut cells = Vec::new();
    for span in spans.as_array().expect("spans") {
        let foreground = colour(span[1].as_str().expect("fg"));
        let background = colour(span[2].as_str().expect("bg"));
        let attributes = modifiers(span[3].as_u64().expect("attributes"));
        for character in span[0].as_str().expect("text").chars() {
            let symbol = character.to_string();
            cells.push(look(&symbol, foreground, background, attributes));
            for _ in 1..character.width().unwrap_or(0) {
                cells.push(look(" ", foreground, background, attributes));
            }
        }
    }
    cells
}

pub fn drawn(cell: &Cell) -> Look {
    look(cell.symbol(), cell.fg, cell.bg, cell.modifier)
}
