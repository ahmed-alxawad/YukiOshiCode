//! Sentences the user reads. Numbers are rounded down, so 9.6 never reads as 10.

use yukioshi_agent_protocol::{AgentKind, Millis, ModelSize};

use crate::quota::Quota;
use crate::rules;

pub fn agent_name(kind: AgentKind) -> &'static str {
    match kind {
        AgentKind::Claude => "Claude",
        AgentKind::Codex => "Codex",
        AgentKind::Antigravity => "Antigravity",
        AgentKind::Opencode => "OpenCode",
    }
}

pub fn size_name(size: ModelSize) -> &'static str {
    match size {
        ModelSize::Small => "small",
        ModelSize::Medium => "medium",
        ModelSize::Large => "large",
    }
}

/// A percent for display, rounded down and kept between 0 and 100.
pub fn percent(value: f32) -> u32 {
    if value.is_finite() { value.clamp(0.0, 100.0).floor() as u32 } else { 0 }
}

/// A reason with a full stop at the end, whatever the source wrote.
pub fn sentence(text: &str) -> String {
    format!("{}.", text.trim().trim_end_matches('.'))
}

/// How long until `at`, in words: "now", "in 25 min", "in 3 h 5 min", "in 2 d 4 h".
pub fn until(now: Millis, at: Millis) -> String {
    let minutes = at.saturating_sub(now).div_ceil(60_000);
    match minutes {
        0 => "now".to_string(),
        1..=59 => format!("in {minutes} min"),
        60..=2_879 => {
            let (hours, rest) = (minutes / 60, minutes % 60);
            if rest == 0 { format!("in {hours} h") } else { format!("in {hours} h {rest} min") }
        }
        _ => {
            let (days, hours) = (minutes / 1_440, (minutes % 1_440) / 60);
            format!("in {days} d {hours} h")
        }
    }
}

/// What the quota says, for example "73% left on its week window, resets in 2 h".
pub fn quota_sentence(quota: &Quota, now: Millis) -> String {
    let state = &quota.scarcest;
    if !state.known {
        return format!("quota that is unknown, counted as {}% left", percent(rules::MIDDLING));
    }
    let window =
        state.name.as_deref().map(|name| format!(" on its {name} window")).unwrap_or_default();
    let reset = state
        .resets_at
        .filter(|reset| *reset > now)
        .map(|reset| format!(", resets {}", until(now, reset)))
        .unwrap_or_default();
    format!("{}% left{window}{reset}", percent(state.left))
}
