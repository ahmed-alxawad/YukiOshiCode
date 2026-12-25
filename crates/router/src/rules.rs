//! The numbers and word lists the planner decides with. Change them here and nowhere else.

use yukioshi_agent_protocol::{Millis, ModelSize};

/// Percent of quota kept back when the request does not name a reserve.
pub const DEFAULT_RESERVE: f32 = 10.0;

/// Value of a window whose number is missing or cannot be trusted. Never counts as full.
pub const MIDDLING: f32 = 50.0;

/// A report older than this is not trusted to be current.
pub const MAX_REPORT_AGE: Millis = 60 * 60 * 1000;

/// Below this share of quota left, a task is planned one size smaller.
pub const SHORT_QUOTA: f32 = 30.0;

/// Scores this close to the best count as equal. The fixed agent order then decides.
pub const NEAR_TIE: f32 = 5.0;

/// Window lengths used when a report does not give minutes.
pub const FIVE_HOURS_MINUTES: u32 = 300;
pub const WEEK_MINUTES: u32 = 10_080;

/// A prompt is read up to this many characters.
pub const PROMPT_SCAN_CHARS: usize = 10_000;

/// Prompts this long count as one design-sized signal.
pub const LONG_PROMPT_CHARS: usize = 1_000;

/// Words that point to a lookup or a small edit. Whole words only, lower case.
pub const SMALL_WORDS: &[&str] = &[
    "find", "search", "grep", "locate", "where", "rename", "typo", "comment", "format", "bump",
    "list",
];

/// Words that point to design or debugging. Whole words only, lower case.
pub const LARGE_WORDS: &[&str] = &[
    "design",
    "architecture",
    "refactor",
    "migrate",
    "debug",
    "bug",
    "crash",
    "race",
    "regression",
    "panic",
    "investigate",
    "security",
];

/// Effort names from lowest to highest. A model's own list decides what it can take.
pub const EFFORT_SCALE: &[&str] = &["low", "medium", "high", "xhigh", "max"];

/// The effort a task of this size asks for, before the model's own list is checked.
pub fn preferred_effort(size: ModelSize) -> &'static str {
    match size {
        ModelSize::Small => "low",
        ModelSize::Medium => "medium",
        ModelSize::Large => "high",
    }
}

/// Position of an effort on `EFFORT_SCALE`, ignoring case. None for names not on the scale.
pub fn effort_rank(effort: &str) -> Option<usize> {
    EFFORT_SCALE.iter().position(|step| step.eq_ignore_ascii_case(effort))
}
