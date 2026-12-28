//! The border to the rest of the program.

use crate::workspace::Workspace;
use serde_json::Value;
use std::path::Path;

/// One permission question, with the same fields TypeScript asks with.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub action: &'static str,
    pub resources: Vec<String>,
    /// The rules saved when the user answers "always"; empty when nothing may be saved.
    pub save: Vec<String>,
    pub metadata: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Denied {
    pub message: String,
}

pub trait Permissions {
    /// Returns only when the action may happen, after asking the user if the rules say so.
    fn assert(&self, ask: &Ask) -> Result<(), Denied>;
    /// Whether the rules already allow the action without a question.
    fn allows(&self, ask: &Ask) -> bool;
}

/// What the program around the tools decides. The first two have no default, so that a host cannot leave
/// protected places open by forgetting them.
pub trait Host {
    /// Why the path may not be touched at all. `judged` is relative to the project folder that holds it,
    /// or absolute when no project folder does.
    fn protected_reason(&self, judged: &Path) -> Option<String>;
    /// Why a file may not be written, moved or deleted: places git runs programs from, and the sandbox.
    fn write_refusal(&self, absolute: &Path) -> Option<String>;
    /// Runs the formatter on a written file and says whether it ran.
    fn format(&self, _absolute: &Path) -> bool {
        false
    }
    /// Text the language server adds after a write, starting with its own line break.
    fn feedback(&self, _absolute: &Path) -> String {
        String::new()
    }
    /// Puts back the secrets that were masked in what the model read. `Err` is the message for the model.
    fn restore_secrets(
        &self,
        _source: &str,
        old: &str,
        new: &str,
    ) -> Result<(String, String), String> {
        Ok((old.to_owned(), new.to_owned()))
    }
}

/// Everything a tool call works with.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub workspace: &'a Workspace,
    pub permissions: &'a dyn Permissions,
    pub host: &'a dyn Host,
}
