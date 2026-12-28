//! Coarse risk of an action, used by the `auto` mode: only low-risk actions are answered with yes.
//!
//! Everything not listed is high risk. A tool that the classifier does not know is never answered automatically.

/// How much harm an action can do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Low,
    Medium,
    High,
}

impl Level {
    /// The word the events use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

const LOW: [&str; 14] = [
    "read",
    "grep",
    "glob",
    "list",
    "todoread",
    "todowrite",
    "question",
    "memory_recall",
    "code_search",
    "code_graph",
    "session_search",
    "monitor",
    "job_list",
    "job_stop",
];
const MEDIUM: [&str; 4] = ["webfetch", "websearch", "external_directory", "task_message"];

/// The risk of an action. `patterns` are the resources of the request: a code graph call that refreshes the graph runs a
/// configured command, so it is high risk. Shell, edit, write, patch, memory, skill and delegate actions are high risk
/// too, as is every action not listed here.
pub fn classify(action: &str, patterns: &[&str]) -> Level {
    if action == "code_graph" && patterns.contains(&"refresh") {
        return Level::High;
    }
    if LOW.contains(&action) {
        Level::Low
    } else if MEDIUM.contains(&action) {
        Level::Medium
    } else {
        Level::High
    }
}
