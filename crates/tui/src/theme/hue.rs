//! Looking up hue steps: which hue a colour comes from, and the colour a few steps up or down.
//!
//! The TypeScript code matches colours by object identity. Here a colour matches a hue step by its value, so a plain
//! hex colour equal to a step counts as that step too. When two steps share a value, the first hue by name wins.

use crate::color::Rgba;

use super::types::{StatefulColor, Theme};

/// The steps of a hue scale in order, as the TypeScript `HueStep` lists them.
pub(super) const STEPS: [u16; 9] = [100, 200, 300, 400, 500, 600, 700, 800, 900];

/// A state of a stateful colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionState {
    Disabled,
    Pressed,
    Focused,
    Selected,
    Hovered,
}

/// The states in the order they win when several are active.
const STATE_ORDER: [ActionState; 5] = [
    ActionState::Disabled,
    ActionState::Pressed,
    ActionState::Focused,
    ActionState::Selected,
    ActionState::Hovered,
];

impl StatefulColor {
    /// The colour of the first active state in the order disabled, pressed, focused, selected, hovered; the base
    /// colour when none is active.
    pub fn state(&self, active: &[ActionState]) -> Rgba {
        let chosen = STATE_ORDER.iter().find(|state| active.contains(state));
        match chosen {
            Some(ActionState::Disabled) => self.disabled,
            Some(ActionState::Pressed) => self.pressed,
            Some(ActionState::Focused) => self.focused,
            Some(ActionState::Selected) => self.selected,
            Some(ActionState::Hovered) => self.hovered,
            None => self.base,
        }
    }
}

/// A hue step: the hue's name and the step (100 to 900).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HueSource {
    pub hue: String,
    pub step: u16,
}

impl Theme {
    /// The hue step a colour belongs to, if it is one of the theme's hue colours.
    pub fn hue_source(&self, color: Rgba) -> Option<HueSource> {
        self.hue.iter().find_map(|(name, scale)| {
            scale
                .iter()
                .position(|candidate| *candidate == color)
                .map(|index| HueSource { hue: name.clone(), step: STEPS[index] })
        })
    }

    /// The colour `amount` steps lighter in its hue, clamped to the scale. A colour that is not a hue step is returned as it is.
    pub fn increase(&self, color: Rgba, amount: f64) -> Rgba {
        self.shift(color, amount)
    }

    /// The colour `amount` steps darker in its hue, clamped to the scale.
    pub fn decrease(&self, color: Rgba, amount: f64) -> Rgba {
        self.shift(color, -amount)
    }

    fn shift(&self, color: Rgba, amount: f64) -> Rgba {
        let Some(source) = self.hue_source(color) else {
            return color;
        };
        let offset = if amount.is_finite() { amount.trunc() as i64 } else { 0 };
        let Some(index) = STEPS.iter().position(|step| *step == source.step) else {
            return color;
        };
        let target = (index as i64 + offset).clamp(0, STEPS.len() as i64 - 1) as usize;
        self.hue.get(&source.hue).map_or(color, |scale| scale[target])
    }
}
