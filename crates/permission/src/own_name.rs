//! Reads the names of YukiOshi's own tools that rules saved before 0.5.1 still use.
//!
//! Until 0.5.1 the ids began with "opencode". Settings, permission rules and automations written then keep those names,
//! so each read maps them to the current name. A deny must keep applying to the tool it was written for.

use std::borrow::Cow;

const OLD_PREFIX: &str = "opencode";
const CURRENT_PREFIX: &str = "yukioshi";

/// The current name of an id: `opencode` at the start, followed by `.`, `_` or `*`, becomes `yukioshi`.
pub fn current(id: &str) -> Cow<'_, str> {
    match id.strip_prefix(OLD_PREFIX) {
        Some(rest) if rest.starts_with(['.', '_', '*']) => {
            Cow::Owned(format!("{CURRENT_PREFIX}{rest}"))
        }
        _ => Cow::Borrowed(id),
    }
}
