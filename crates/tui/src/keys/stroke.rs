//! One key press (a stroke) and the parts of a binding sequence.

use std::borrow::Cow;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::named::NAMED_KEYS;

/// The key itself, without modifiers. Single characters are always `Char`, so that
/// equal keys compare equal whichever way they were built.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum KeyName {
    Char(char),
    /// `f1` to `f255` without leading zeros.
    Function(u8),
    /// Named keys such as `pagedown`; borrowed from the static table when known.
    Name(Cow<'static, str>),
}

impl KeyName {
    /// Builds a name from text the way the parser does: `" "` is `space`, the text is
    /// trimmed and lower-cased.
    pub fn from_text(text: &str) -> Self {
        if text == " " {
            return Self::named("space");
        }
        let lower = text.trim().to_lowercase();
        let mut chars = lower.chars();
        if let (Some(only), None) = (chars.next(), chars.next()) {
            return Self::Char(only);
        }
        if let Some(number) = function_number(&lower) {
            return Self::Function(number);
        }
        match NAMED_KEYS.iter().find(|name| **name == lower) {
            Some(name) => Self::named(name),
            None => Self::Name(Cow::Owned(lower)),
        }
    }

    /// A named key from the static table; no allocation.
    pub const fn named(name: &'static str) -> Self {
        Self::Name(Cow::Borrowed(name))
    }

    /// The text of the key as the parser spells it.
    pub fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Char(c) => Cow::Owned(c.to_string()),
            Self::Function(n) => Cow::Owned(format!("f{n}")),
            Self::Name(name) => Cow::Borrowed(name),
        }
    }
}

fn function_number(text: &str) -> Option<u8> {
    let digits = text.strip_prefix('f')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The modifier keys held with a stroke. `alt` and `meta` are the same key here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub meta: bool,
    pub super_key: bool,
    pub hyper: bool,
}

/// A key with its modifiers.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stroke {
    pub name: KeyName,
    pub mods: Mods,
}

impl Stroke {
    pub fn new(name: KeyName, mods: Mods) -> Self {
        Self { name, mods }
    }

    /// The display text of a stroke without a leader token, e.g. `ctrl+shift+x`.
    pub fn display(&self) -> String {
        let mut out = String::new();
        for (on, label) in [
            (self.mods.ctrl, "ctrl"),
            (self.mods.shift, "shift"),
            (self.mods.meta, "meta"),
            (self.mods.super_key, "super"),
            (self.mods.hyper, "hyper"),
        ] {
            if on {
                out.push_str(label);
                out.push('+');
            }
        }
        out.push_str(&self.name.text());
        out
    }

    /// Converts a crossterm key event. Returns `None` for keys the bindings cannot name.
    /// Repeats count as presses; releases are reported separately.
    pub fn from_crossterm(event: &KeyEvent) -> Option<(Self, Event)> {
        let kind = match event.kind {
            KeyEventKind::Release => Event::Release,
            KeyEventKind::Press | KeyEventKind::Repeat => Event::Press,
        };
        let mut mods = mods_from_crossterm(event.modifiers);
        let name = match event.code {
            KeyCode::Char(c) if c.is_ascii_uppercase() => {
                mods.shift = true;
                KeyName::Char(c.to_ascii_lowercase())
            }
            KeyCode::Char(' ') => KeyName::named("space"),
            KeyCode::Char(c) => KeyName::Char(lower_char(c)),
            KeyCode::Enter => KeyName::named("return"),
            KeyCode::Esc => KeyName::named("escape"),
            KeyCode::Tab => KeyName::named("tab"),
            KeyCode::BackTab => {
                mods.shift = true;
                KeyName::named("tab")
            }
            KeyCode::Backspace => KeyName::named("backspace"),
            KeyCode::Delete => KeyName::named("delete"),
            KeyCode::Insert => KeyName::named("insert"),
            KeyCode::Home => KeyName::named("home"),
            KeyCode::End => KeyName::named("end"),
            KeyCode::PageUp => KeyName::named("pageup"),
            KeyCode::PageDown => KeyName::named("pagedown"),
            KeyCode::Up => KeyName::named("up"),
            KeyCode::Down => KeyName::named("down"),
            KeyCode::Left => KeyName::named("left"),
            KeyCode::Right => KeyName::named("right"),
            KeyCode::F(n) if (1..=255).contains(&n) => KeyName::Function(n),
            KeyCode::CapsLock => KeyName::named("capslock"),
            KeyCode::ScrollLock => KeyName::named("scrolllock"),
            KeyCode::NumLock => KeyName::named("numlock"),
            KeyCode::PrintScreen => KeyName::named("printscreen"),
            KeyCode::Pause => KeyName::named("pause"),
            KeyCode::Menu => KeyName::named("menu"),
            _ => return None,
        };
        Some((Self::new(name, mods), kind))
    }
}

/// The lower-case form of one character; no allocation.
fn lower_char(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(only), None) => only,
        _ => c,
    }
}

fn mods_from_crossterm(modifiers: KeyModifiers) -> Mods {
    Mods {
        ctrl: modifiers.contains(KeyModifiers::CONTROL),
        shift: modifiers.contains(KeyModifiers::SHIFT),
        meta: modifiers.intersects(KeyModifiers::ALT | KeyModifiers::META),
        super_key: modifiers.contains(KeyModifiers::SUPER),
        hyper: modifiers.contains(KeyModifiers::HYPER),
    }
}

/// Whether a binding fires on a press or on a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Press,
    Release,
}

/// One stroke of a binding sequence. `leader` marks the leader token, which the parser
/// writes as `<leader>`; its stroke is the configured leader key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Part {
    pub stroke: Stroke,
    pub leader: bool,
}

impl Part {
    pub fn key(stroke: Stroke) -> Self {
        Self { stroke, leader: false }
    }

    /// The display text as the parser stores it; the leader token shows as `<leader>`.
    pub fn display(&self) -> String {
        if self.leader { "<leader>".to_owned() } else { self.stroke.display() }
    }
}
