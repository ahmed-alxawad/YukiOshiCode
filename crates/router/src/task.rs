//! Estimates how large a model a prompt needs, from a few counted words.

use std::collections::BTreeSet;

use yukioshi_agent_protocol::{ModelInfo, ModelSize};

use crate::rules;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Estimate {
    pub size: ModelSize,
    /// Short phrase for the user, saying why this size.
    pub reason: &'static str,
}

/// Lookups and small edits point to a small model, design and debugging to a large one.
/// Ties and prompts with no signal give a medium one.
pub fn estimate(prompt: Option<&str>) -> Estimate {
    let scanned: String =
        prompt.unwrap_or_default().chars().take(rules::PROMPT_SCAN_CHARS).collect();
    let long = scanned.chars().count() >= rules::LONG_PROMPT_CHARS;
    let lower = scanned.to_lowercase();
    let words: BTreeSet<&str> =
        lower.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    let small = count_words(&words, rules::SMALL_WORDS);
    let large = count_words(&words, rules::LARGE_WORDS) + usize::from(long);
    if large > small {
        Estimate { size: ModelSize::Large, reason: "design or debugging work" }
    } else if small > large {
        Estimate { size: ModelSize::Small, reason: "a lookup or small edit" }
    } else {
        Estimate { size: ModelSize::Medium, reason: "an ordinary task" }
    }
}

fn count_words(words: &BTreeSet<&str>, list: &[&str]) -> usize {
    list.iter().filter(|word| words.contains(*word)).count()
}

/// One size smaller, the smallest stays the smallest.
pub fn smaller(size: ModelSize) -> ModelSize {
    match size {
        ModelSize::Large => ModelSize::Medium,
        ModelSize::Medium | ModelSize::Small => ModelSize::Small,
    }
}

/// Position on the size scale, for measuring how far two sizes are apart.
pub fn rank(size: ModelSize) -> i32 {
    match size {
        ModelSize::Small => 0,
        ModelSize::Medium => 1,
        ModelSize::Large => 2,
    }
}

/// The effort the model's own list allows that is nearest to what the size asks for. None when
/// the model lists no effort from the scale.
pub fn effort_for(model: &ModelInfo, size: ModelSize) -> Option<String> {
    let wanted = rules::effort_rank(rules::preferred_effort(size))?;
    model
        .efforts
        .iter()
        .filter_map(|effort| {
            rules::effort_rank(effort).map(|rank| (rank.abs_diff(wanted), rank, effort))
        })
        .min_by_key(|(distance, rank, _)| (*distance, *rank))
        .map(|(_, _, effort)| effort.clone())
}
