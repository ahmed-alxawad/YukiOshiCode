//! The permission words and the rule: the JSON form of `Permission.Rule`, `Permission.Effect` and `Permission.Mode`.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// What a rule decides for a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Effect {
    Allow,
    Deny,
    Ask,
}

impl Effect {
    /// The word the settings file and the events use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Deny => "deny",
            Self::Ask => "ask",
        }
    }
}

impl FromStr for Effect {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "allow" => Ok(Self::Allow),
            "deny" => Ok(Self::Deny),
            "ask" => Ok(Self::Ask),
            other => Err(Error::UnknownEffect(other.to_string())),
        }
    }
}

/// What a session may do without asking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Manual,
    Auto,
    AutoAll,
    Plan,
    Review,
}

impl Mode {
    /// The word the settings file and the events use.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Auto => "auto",
            Self::AutoAll => "auto-all",
            Self::Plan => "plan",
            Self::Review => "review",
        }
    }
}

impl FromStr for Mode {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text {
            "manual" => Ok(Self::Manual),
            "auto" => Ok(Self::Auto),
            "auto-all" => Ok(Self::AutoAll),
            "plan" => Ok(Self::Plan),
            "review" => Ok(Self::Review),
            other => Err(Error::UnknownMode(other.to_string())),
        }
    }
}

/// One rule: an action pattern, a resource pattern and what to decide when both match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub action: String,
    pub resource: String,
    pub effect: Effect,
}

impl Rule {
    /// A rule built from its three parts.
    pub fn new(action: &str, resource: &str, effect: Effect) -> Self {
        Self { action: action.to_string(), resource: resource.to_string(), effect }
    }
}
