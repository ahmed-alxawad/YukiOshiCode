// Adapted from herdr (https://github.com/herdrdev/herdr at commit fc0f99a, Apache-2.0),
// src/agent_resume.rs lines 352-354 (`valid_session_id`) and its length limit.
// Kept: the rule itself, a non-empty id of at most 512 bytes without control
// characters. Changed: only this id rule is copied. Herdr's path rule and
// its shell argv checks are not needed, because our backend starts agents
// without a shell.

const MAX_SESSION_ID_LEN: usize = 512;

/// Whether an agent session id is safe to store and to hand to an agent.
pub fn valid_session_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_SESSION_ID_LEN && !value.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_id_has_one_to_512_bytes_and_no_control_characters() {
        assert!(valid_session_id("8f3a-21c"));
        assert!(valid_session_id(&"a".repeat(512)));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id(&"a".repeat(513)));
        assert!(!valid_session_id("a\nb"));
        assert!(!valid_session_id("a\u{7}b"));
    }
}
