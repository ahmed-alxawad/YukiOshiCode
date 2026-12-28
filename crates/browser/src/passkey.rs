//! Passkey and security-key requests are refused at once. The browser control has no passkey of
//! its own, so a page that asks gets a clear `NotAllowedError` instead of a dialog that waits for
//! a user who cannot answer it.
//!
//! The script runs before the page's own scripts in every page and frame that the browser sets up
//! (pop-ups included), through `Page.addScriptToEvaluateOnNewDocument`. It covers the page's
//! `navigator.credentials.create` and `get` calls. It does not cover service workers, nor a
//! browser-level sign-in outside the page.

/// The script that replaces the two calls. The error text is for the model: it says why and what
/// to do instead.
pub const REFUSAL_SCRIPT: &str = r#"(function () {
  var refuse = function () {
    return Promise.reject(new DOMException(
      "Passkey and security-key requests are refused by the browser control: no passkey can be used here. Use another sign-in method.",
      "NotAllowedError"));
  };
  if (navigator.credentials) {
    navigator.credentials.create = refuse;
    navigator.credentials.get = refuse;
  }
})();"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_replaces_both_calls_and_names_the_error() {
        assert!(REFUSAL_SCRIPT.contains("navigator.credentials.create = refuse"));
        assert!(REFUSAL_SCRIPT.contains("navigator.credentials.get = refuse"));
        assert!(REFUSAL_SCRIPT.contains("NotAllowedError"));
    }
}
