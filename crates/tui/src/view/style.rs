//! Colours, spacing and symbols of the session view. The layout code reads
//! every look from here, so a change of style never touches the layout.

use ratatui::style::Color;

use crate::color::Rgba;
use crate::text::markdown::MarkdownPalette;
use crate::theme::{CodeColors, DiffColors, Theme, Tokens};

/// Characters that draw borders and marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Symbols {
    /// The left bar of user messages and tool blocks.
    pub bar: &'static str,
    pub done: &'static str,
    pub failed: &'static str,
    pub running: &'static str,
    pub reading: &'static str,
    pub searching: &'static str,
    pub edit: &'static str,
    pub loaded: &'static str,
    pub separator: &'static str,
    pub shell_prompt: &'static str,
    pub ellipsis: &'static str,
}

pub const SYMBOLS: Symbols = Symbols {
    bar: "┃",
    done: "✓",
    failed: "✗",
    running: "⋯",
    reading: "→",
    searching: "✱",
    edit: "← ",
    loaded: "↳ ",
    separator: " · ",
    shell_prompt: "$ ",
    ellipsis: "…",
};

/// Spacing in cells and lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spacing {
    /// Cells before assistant text, tool rows and footers.
    pub inset: usize,
    /// Width of the icon column of an inline tool row.
    pub icon: usize,
    /// Cells between the left bar and the text of a user message.
    pub user_pad: usize,
    /// Cells between the left bar and the content of a block tool.
    pub block_pad: usize,
    /// Cells between the left bar and the text of a reasoning block.
    pub reasoning_pad: usize,
    /// Cells a diff is indented inside a block tool.
    pub diff_indent: usize,
    /// Shell output shows this many lines at most, before it is collapsed.
    pub shell_lines: usize,
    /// Shell commands show this many lines at most.
    pub shell_command_lines: usize,
}

pub const SPACING: Spacing = Spacing {
    inset: 3,
    icon: 2,
    user_pad: 2,
    block_pad: 2,
    reasoning_pad: 1,
    diff_indent: 1,
    shell_lines: 10,
    shell_command_lines: 2,
};

/// The colours of one theme, resolved once and shared by every row.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewStyle {
    pub background: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub markdown_text: Rgba,
    pub raised: Rgba,
    /// The second raised surface, of the prompt box.
    pub raised_high: Rgba,
    pub border: Rgba,
    /// Behind the chosen button, and the text on it.
    pub focused: Rgba,
    pub on_focused: Rgba,
    pub block_border: Rgba,
    pub reasoning_border: Rgba,
    pub warning: Rgba,
    pub error: Rgba,
    pub markdown: MarkdownPalette,
    pub diff: DiffColors,
    /// One colour per agent slot, taken from the theme's categorical hues.
    pub agent_colors: Vec<Rgba>,
}

impl ViewStyle {
    pub fn from_theme(theme: &Theme) -> Self {
        let base = &theme.base;
        let agent_colors = theme
            .categorical
            .iter()
            .filter_map(|name| theme.hue.get(name))
            .map(|scale| scale[AGENT_STEP])
            .collect::<Vec<_>>();
        Self {
            background: base.background.base,
            text: base.text.base,
            muted: base.text.muted,
            markdown_text: base.markdown.text,
            raised: base.background.raised.base,
            raised_high: base.background.raised.high,
            border: base.border,
            focused: base.background.action.primary.focused,
            on_focused: base.text.action.primary.focused,
            block_border: base.background.base,
            reasoning_border: theme.decrease(base.background.base, 1.0),
            warning: base.text.feedback.warning.base,
            error: base.text.feedback.error.base,
            markdown: markdown_palette(base),
            diff: base.diff,
            agent_colors,
        }
    }

    /// The colour of an agent slot. Themes without hues fall back to the text colour.
    pub fn agent_color(&self, slot: usize) -> Rgba {
        if self.agent_colors.is_empty() {
            return self.text;
        }
        self.agent_colors[slot % self.agent_colors.len()]
    }

    pub fn fg(&self, color: Rgba) -> ratatui::style::Style {
        ratatui::style::Style::new().fg(color.to_color())
    }

    pub fn color(&self, color: Rgba) -> Color {
        color.to_color()
    }
}

/// The hue step agents and their icons use: the 400 step of the scale, as the
/// TypeScript app does with its new designs.
const AGENT_STEP: usize = 3;

fn markdown_palette(tokens: &Tokens) -> MarkdownPalette {
    MarkdownPalette {
        markdown: tokens.markdown,
        border: tokens.border,
        code: CodeColors::from_tokens(tokens),
    }
}
