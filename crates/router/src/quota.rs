//! Reads the usage windows of one agent for one model and says how much quota is left.

use yukioshi_agent_protocol::{Millis, ModelInfo, UsageReport, UsageWindow};

use crate::rules;

/// What one window says, after the age and reset checks.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowState {
    pub name: Option<String>,
    /// Percent left. A number that cannot be trusted counts as `rules::MIDDLING`.
    pub left: f32,
    pub known: bool,
    pub resets_at: Option<Millis>,
    /// Share of the window that has passed. Zero when the reset is unknown or already past.
    pub elapsed: f32,
}

/// The scarcest window of one agent for one model.
#[derive(Debug, Clone, PartialEq)]
pub struct Quota {
    pub scarcest: WindowState,
    /// The scarcest window is at or below the reserve.
    pub blocked: bool,
    /// When a blocked quota is usable again: the latest reset of the windows that block it.
    /// None when one of those resets is unknown or past.
    pub back_at: Option<Millis>,
}

impl Quota {
    /// Quota that would otherwise go unused: what is left, more when the window resets soon.
    /// Bounded to 0 to 200, so it cannot overflow or turn into NaN.
    pub fn score(&self) -> f32 {
        self.scarcest.left * (1.0 + self.scarcest.elapsed)
    }

    /// The window is known to be empty.
    pub fn is_spent(&self) -> bool {
        self.scarcest.known && self.scarcest.left <= 0.0
    }
}

/// The quota of an agent for `model`. With no model only the windows that cover every model
/// count. Without a report every window is unknown.
pub fn evaluate(
    report: Option<&UsageReport>,
    model: Option<&ModelInfo>,
    reserve: f32,
    now: Millis,
) -> Quota {
    let states: Vec<WindowState> = report
        .map(|report| {
            report
                .windows
                .iter()
                .filter(|window| applies(window, model))
                .map(|window| window_state(window, report.fetched, now))
                .collect()
        })
        .unwrap_or_default();
    let scarcest = states
        .iter()
        .min_by(|a, b| a.left.total_cmp(&b.left))
        .cloned()
        .unwrap_or_else(unknown_state);
    let blocked = scarcest.left <= reserve;
    let back_at = if blocked {
        latest_reset(states.iter().filter(|state| state.left <= reserve), now)
    } else {
        None
    };
    Quota { scarcest, blocked, back_at }
}

/// Whether a model name, as the user or the agent writes it, means this model.
pub fn names(model: &ModelInfo, text: &str) -> bool {
    model.id.eq_ignore_ascii_case(text)
        || model.name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(text))
}

fn applies(window: &UsageWindow, model: Option<&ModelInfo>) -> bool {
    match window.model.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        None => true,
        Some(name) => model.is_some_and(|model| names(model, name)),
    }
}

fn unknown_state() -> WindowState {
    WindowState { name: None, left: rules::MIDDLING, known: false, resets_at: None, elapsed: 0.0 }
}

fn window_state(window: &UsageWindow, fetched: Millis, now: Millis) -> WindowState {
    let value = percent_now(window, fetched, now);
    let elapsed = match (value, window.resets_at) {
        (Some(_), Some(reset)) if reset > now => elapsed_share(window, reset, now),
        _ => 0.0,
    };
    WindowState {
        name: Some(window.name.clone()),
        left: value.unwrap_or(rules::MIDDLING),
        known: value.is_some(),
        resets_at: window.resets_at,
        elapsed,
    }
}

/// The percent left as it is now, or None when the number cannot be trusted.
fn percent_now(window: &UsageWindow, fetched: Millis, now: Millis) -> Option<f32> {
    if !window.percent_left.is_finite() || fetched > now {
        return None;
    }
    let raw = window.percent_left.clamp(0.0, 100.0);
    let fresh = now.saturating_sub(fetched) <= rules::MAX_REPORT_AGE;
    match window.resets_at {
        // The period of the number is over. Only a number taken after the reset still counts.
        Some(reset) if reset <= now => (fresh && fetched >= reset).then_some(raw),
        // Quota does not come back before a reset, so an old number is only an upper bound.
        Some(_) if !fresh => Some(raw.min(rules::MIDDLING)),
        Some(_) | None => fresh.then_some(raw),
    }
}

/// Share of the window that has passed, from the reset time and the window length.
fn elapsed_share(window: &UsageWindow, reset: Millis, now: Millis) -> f32 {
    let minutes = window.minutes.filter(|minutes| *minutes > 0);
    let minutes = minutes.unwrap_or_else(|| default_minutes(&window.name));
    let length = f64::from(minutes) * 60_000.0;
    let remaining = reset.saturating_sub(now) as f64;
    (1.0 - remaining / length).clamp(0.0, 1.0) as f32
}

fn default_minutes(name: &str) -> u32 {
    if name.to_ascii_lowercase().contains("week") {
        rules::WEEK_MINUTES
    } else {
        rules::FIVE_HOURS_MINUTES
    }
}

/// The latest reset among the windows, or None when one of them has no reset in the future.
fn latest_reset<'a>(
    blocking: impl Iterator<Item = &'a WindowState>,
    now: Millis,
) -> Option<Millis> {
    let mut latest = None;
    for state in blocking {
        let reset = state.resets_at.filter(|reset| *reset > now)?;
        latest = Some(latest.map_or(reset, |so_far: Millis| so_far.max(reset)));
    }
    latest
}
