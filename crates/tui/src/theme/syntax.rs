//! Syntax highlighting rules: which colour and style each token scope gets, taken from the theme's base surface.

use crate::color::Rgba;

use super::oklch::contrast;
use super::types::{DiffColors, MarkdownColors, SyntaxColors, Theme, Tokens};

/// The minimum contrast for text on a highlighted background, as the WCAG AA rule for body text.
const READABLE_CONTRAST: f64 = 4.5;

/// One highlighting rule: the scopes it applies to and the style of the text.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntaxRule {
    pub scope: &'static [&'static str],
    pub foreground: Rgba,
    pub background: Option<Rgba>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

/// The plain rule: a colour, with optional background and styles.
fn rule(scope: &'static [&'static str], foreground: Rgba) -> SyntaxRule {
    SyntaxRule { scope, foreground, background: None, bold: false, italic: false, underline: false }
}

fn styled(scope: &'static [&'static str], foreground: Rgba, style: Style) -> SyntaxRule {
    SyntaxRule {
        scope,
        foreground,
        background: style.background,
        bold: style.bold,
        italic: style.italic,
        underline: style.underline,
    }
}

#[derive(Default, Clone, Copy)]
struct Style {
    background: Option<Rgba>,
    bold: bool,
    italic: bool,
    underline: bool,
}

const BOLD: Style = Style { background: None, bold: true, italic: false, underline: false };
const ITALIC: Style = Style { background: None, bold: false, italic: true, underline: false };
const UNDERLINE: Style = Style { background: None, bold: false, italic: false, underline: true };

/// The colour of a hue at step 200, or transparent when the theme does not have the hue.
fn hue_200(theme: &Theme, name: Option<&String>) -> Rgba {
    name.and_then(|name| theme.hue.get(name)).map_or(Rgba::TRANSPARENT, |scale| scale[1])
}

/// Builds the rule list for a theme. The list is ordered; later rules win for the scopes they share.
pub fn generate_syntax(theme: &Theme) -> Vec<SyntaxRule> {
    let base = &theme.base;
    let text = base.text;
    let feedback = base.text.feedback;
    let first_categorical = theme.categorical.first();
    let second_categorical = theme.categorical.get(1).or(first_categorical);
    let warning = feedback.warning.base;
    let paste_background = if base.background.base.a == 255 {
        base.background.base
    } else {
        readable_on(warning, &[base.background.base, text.base])
    };
    let mut rules = vec![
        rule(&["default"], text.base),
        rule(&["prompt"], hue_200(theme, Some(&"accent".to_owned()))),
        styled(&["extmark.file"], warning, BOLD),
        styled(&["extmark.agent"], hue_200(theme, first_categorical), BOLD),
        styled(&["extmark.skill"], hue_200(theme, second_categorical), BOLD),
        styled(
            &["extmark.paste"],
            paste_background,
            Style { background: Some(warning), bold: true, ..Style::default() },
        ),
    ];
    rules.extend(code_rules(&CodeColors::from_tokens(base)));
    rules
}

/// The colours the rules for code and markdown are built from.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CodeColors {
    pub text: Rgba,
    pub muted: Rgba,
    pub error: Rgba,
    pub warning: Rgba,
    pub info: Rgba,
    pub success: Rgba,
    pub background: Rgba,
    pub markdown: MarkdownColors,
    pub syntax: SyntaxColors,
    pub diff: DiffColors,
}

impl CodeColors {
    pub fn from_tokens(tokens: &Tokens) -> Self {
        let feedback = tokens.text.feedback;
        Self {
            text: tokens.text.base,
            muted: tokens.text.muted,
            error: feedback.error.base,
            warning: feedback.warning.base,
            info: feedback.info.base,
            success: feedback.success.base,
            background: tokens.background.base,
            markdown: tokens.markdown,
            syntax: tokens.syntax,
            diff: tokens.diff,
        }
    }
}

/// The rules of `generate_syntax` that apply to highlighted code, in order.
pub fn code_rules(colors: &CodeColors) -> Vec<SyntaxRule> {
    let CodeColors {
        muted, error, warning, info, success, background, markdown, syntax, diff, ..
    } = *colors;
    let text = colors.text;
    vec![
        styled(&["comment", "comment.documentation"], syntax.comment, ITALIC),
        rule(&["string", "symbol", "character.special", "character"], syntax.string),
        rule(&["number", "boolean", "constant", "float"], syntax.number),
        styled(
            &["keyword.return", "keyword.conditional", "keyword.repeat", "keyword.coroutine"],
            syntax.keyword,
            ITALIC,
        ),
        styled(
            &["keyword.type"],
            syntax.r#type,
            Style { bold: true, italic: true, ..Style::default() },
        ),
        rule(&["keyword.function", "function.method"], syntax.function),
        styled(&["keyword"], syntax.keyword, ITALIC),
        rule(
            &[
                "keyword.import",
                "string.escape",
                "string.regexp",
                "tag.attribute",
                "keyword.export",
            ],
            syntax.keyword,
        ),
        rule(
            &[
                "operator",
                "keyword.operator",
                "punctuation.delimiter",
                "keyword.conditional.ternary",
            ],
            syntax.operator,
        ),
        rule(
            &[
                "variable",
                "variable.parameter",
                "function.method.call",
                "function.call",
                "property",
                "parameter",
                "field",
            ],
            syntax.variable,
        ),
        rule(&["variable.member", "function", "constructor"], syntax.function),
        rule(&["type", "module", "class", "namespace"], syntax.r#type),
        styled(&["type.definition"], syntax.r#type, BOLD),
        rule(&["punctuation", "punctuation.bracket"], syntax.punctuation),
        rule(
            &[
                "variable.builtin",
                "type.builtin",
                "function.builtin",
                "module.builtin",
                "constant.builtin",
                "variable.super",
            ],
            error,
        ),
        styled(
            &["keyword.directive", "keyword.modifier", "keyword.exception"],
            syntax.keyword,
            ITALIC,
        ),
        rule(&["punctuation.special", "tag.delimiter"], syntax.operator),
        styled(
            &[
                "markup.heading",
                "markup.heading.2",
                "markup.heading.3",
                "markup.heading.4",
                "markup.heading.5",
                "markup.heading.6",
            ],
            markdown.heading,
            BOLD,
        ),
        styled(
            &["markup.heading.1"],
            markdown.heading,
            Style { bold: true, underline: true, ..Style::default() },
        ),
        styled(&["markup.bold", "markup.strong"], markdown.strong, BOLD),
        styled(&["markup.italic"], markdown.emphasis, ITALIC),
        rule(&["markup.list"], markdown.list_item),
        styled(&["markup.quote"], markdown.block_quote, ITALIC),
        rule(&["markup.raw", "markup.raw.block"], markdown.code),
        styled(
            &["markup.raw.inline"],
            markdown.code,
            Style { background: Some(background), ..Style::default() },
        ),
        styled(
            &["markup.link", "markup.link.url", "string.special", "string.special.url"],
            markdown.link,
            UNDERLINE,
        ),
        styled(&["markup.link.label"], markdown.link_text, UNDERLINE),
        rule(&["label"], markdown.link_text),
        rule(&["spell", "nospell"], text),
        styled(&["markup.underline"], text, UNDERLINE),
        styled(&["comment.error"], error, Style { italic: true, bold: true, ..Style::default() }),
        styled(
            &["comment.warning"],
            warning,
            Style { italic: true, bold: true, ..Style::default() },
        ),
        styled(
            &["comment.todo", "comment.note"],
            info,
            Style { italic: true, bold: true, ..Style::default() },
        ),
        rule(&["attribute", "annotation"], warning),
        rule(&["tag"], error),
        rule(&["markup.strikethrough", "markup.list.unchecked", "debug"], muted),
        rule(&["markup.list.checked"], success),
        styled(
            &["diff.plus"],
            diff.text_added,
            Style { background: Some(diff.added), ..Style::default() },
        ),
        styled(
            &["diff.minus"],
            diff.text_removed,
            Style { background: Some(diff.removed), ..Style::default() },
        ),
        styled(
            &["diff.delta"],
            diff.text_context,
            Style { background: Some(diff.context), ..Style::default() },
        ),
        styled(&["error"], error, BOLD),
        styled(&["warning"], warning, BOLD),
        rule(&["info"], info),
    ]
}

/// The candidate that reads best on the background, if it reaches the readable contrast; otherwise black or white,
/// one of which always does. Candidates are compared and returned opaque: a transparent page shows the terminal's
/// own colour, which the choice has to read against.
fn readable_on(background: Rgba, candidates: &[Rgba]) -> Rgba {
    let opaque: Vec<Rgba> =
        candidates.iter().map(|color| Rgba::rgb(color.r, color.g, color.b)).collect();
    let chosen = best(&opaque, background);
    if contrast(chosen, background) >= READABLE_CONTRAST {
        return chosen;
    }
    best(&[chosen, Rgba::rgb(0, 0, 0), Rgba::rgb(255, 255, 255)], background)
}

/// The first colour with the highest contrast; ties keep the earlier colour, as the reduce in the TypeScript does.
fn best(colors: &[Rgba], background: Rgba) -> Rgba {
    let mut iter = colors.iter().copied();
    let first = iter.next().unwrap_or(Rgba::TRANSPARENT);
    iter.fold(first, |current, color| {
        if contrast(color, background) > contrast(current, background) { color } else { current }
    })
}
