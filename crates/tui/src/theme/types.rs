//! A theme after every reference was followed: plain colours only.

use std::collections::BTreeMap;

use crate::color::Rgba;

/// The nine steps 100..900 of one hue.
pub type HueScale = [Rgba; 9];

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct StatefulColor {
    pub base: Rgba,
    pub disabled: Rgba,
    pub pressed: Rgba,
    pub focused: Rgba,
    pub selected: Rgba,
    pub hovered: Rgba,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Actions {
    pub primary: StatefulColor,
    pub secondary: StatefulColor,
    pub destructive: StatefulColor,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FeedbackText {
    pub base: Rgba,
    pub muted: Rgba,
}

/// One value per feedback kind.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Feedback<T> {
    pub error: T,
    pub warning: T,
    pub success: T,
    pub info: T,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TextColors {
    pub base: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub selection: Rgba,
    pub action: Actions,
    pub formfield: StatefulColor,
    pub feedback: Feedback<FeedbackText>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Raised {
    pub base: Rgba,
    pub high: Rgba,
    pub max: Rgba,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BackgroundColors {
    pub base: Rgba,
    pub selection: Rgba,
    pub raised: Raised,
    pub action: Actions,
    pub formfield: StatefulColor,
    pub feedback: Feedback<Rgba>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct DiffColors {
    pub text_added: Rgba,
    pub text_removed: Rgba,
    pub text_context: Rgba,
    pub text_hunk_header: Rgba,
    pub added: Rgba,
    pub removed: Rgba,
    pub context: Rgba,
    pub highlight_added: Rgba,
    pub highlight_removed: Rgba,
    pub line_number_text: Rgba,
    pub line_number_added: Rgba,
    pub line_number_removed: Rgba,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FindColors {
    pub text_current: Rgba,
    pub background_match: Rgba,
    pub background_current: Rgba,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SyntaxColors {
    pub comment: Rgba,
    pub keyword: Rgba,
    pub function: Rgba,
    pub variable: Rgba,
    pub string: Rgba,
    pub number: Rgba,
    pub r#type: Rgba,
    pub operator: Rgba,
    pub punctuation: Rgba,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MarkdownColors {
    pub text: Rgba,
    pub heading: Rgba,
    pub link: Rgba,
    pub link_text: Rgba,
    pub code: Rgba,
    pub block_quote: Rgba,
    pub emphasis: Rgba,
    pub strong: Rgba,
    pub horizontal_rule: Rgba,
    pub list_item: Rgba,
    pub list_enumeration: Rgba,
    pub image: Rgba,
    pub image_text: Rgba,
    pub code_block: Rgba,
}

/// Every token of one surface.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tokens {
    pub text: TextColors,
    pub background: BackgroundColors,
    pub border: Rgba,
    pub scrollbar: Rgba,
    pub diff: DiffColors,
    pub find: FindColors,
    pub syntax: SyntaxColors,
    pub markdown: MarkdownColors,
}

/// A resolved theme: the page tokens plus the two raised surfaces.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Theme {
    pub base: Tokens,
    pub dialog: Tokens,
    pub footer: Tokens,
    pub hue: BTreeMap<String, HueScale>,
    /// Names of hues in `hue`, in the theme's order. Never empty.
    pub categorical: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}
