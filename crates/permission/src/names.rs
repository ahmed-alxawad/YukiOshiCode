//! The names that can prefix a resource: a machine name and a workspace id.
//!
//! A path such as `win:C:/x` names a paired machine, and `wrk_…:/x` names a workspace. These are the same checks as the
//! schemas of the TypeScript: a machine name is `[a-z][a-z0-9-]{1,62}` other than `local`, and a workspace id is
//! `wrk_` followed by letters, digits, `_` or `-`.

/// True when `text` is a machine name a paired machine may have.
pub fn is_machine_name(text: &str) -> bool {
    let bytes = text.as_bytes();
    if !(2..=63).contains(&bytes.len()) || text == "local" {
        return false;
    }
    let first_ok = bytes[0].is_ascii_lowercase();
    let rest_ok =
        bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-');
    first_ok && rest_ok
}

/// True when `text` is a workspace id: `wrk_` and at least one letter, digit, `_` or `-`.
pub fn is_workspace_id(text: &str) -> bool {
    match text.strip_prefix("wrk_") {
        Some(rest) => {
            !rest.is_empty()
                && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }
        None => false,
    }
}
