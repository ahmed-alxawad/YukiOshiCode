//! Names of the previous config format. Those names still work; each one maps to the
//! command it became.

use super::defaults::{V1Definition, v1_definitions};

/// The current command of a previous name, if it has one.
pub fn command_for(name: &str) -> Option<&'static str> {
    v1_entry(name)?.command.as_deref()
}

/// The entry of a previous name.
pub fn v1_entry(name: &str) -> Option<&'static V1Definition> {
    v1_definitions().iter().find(|item| item.name == name)
}
