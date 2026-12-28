//! Fills a saved sign-in into the form of a page. Only the client asks for it (the request
//! `yukioshi/login`, never a tool), after the user's answer. The check happens here, at the moment of
//! filling: the top page must have exactly the saved origin, and only the frames whose origin is exactly
//! that origin are looked at. Across those frames there must be exactly one visible password field.
//! When a username is given, the form of that field must have a visible username or email field before
//! it, or nothing is typed. The username field is then made private (its value never shows in an outline,
//! see `Browser::private_fields`), and each field takes the focus just before its text is typed.
//!
//! The username and the password are never part of an answer, an error or a log line; an error names the
//! origin and the count of fields only.

use std::collections::BTreeSet;

use serde_json::{Value, json};
use thiserror::Error;

use crate::cdp::{CdpError, Client};

/// Switched off in every product build. The test-only feature `sign-in-test-only` (never a default
/// feature, never in a release) turns it on so that the real program can be tested; a user, a project,
/// an environment variable or a setting cannot turn it on. See the state file for the test runs.
pub const ENABLED: bool = cfg!(feature = "sign-in-test-only");

#[derive(Debug, Error)]
pub enum LoginError {
    #[error("the page is not {0}: nothing was typed")]
    WrongPage(String),
    #[error("{origin} has {count} visible password fields, not one: nothing was typed")]
    FieldCount { origin: String, count: usize },
    #[error("the form of the password field has no username field: nothing was typed")]
    NoUserField,
    #[error("a field did not take the focus: nothing was typed")]
    NotFocused,
    #[error(transparent)]
    Browser(#[from] CdpError),
}

/// Finds the one visible password field of the frame and, in its form (or the page), the closest visible
/// username or email field before it. The two are kept in the isolated world only, not in the page.
const PREPARE: &str = r#"(() => {
  const visible = (el) => !el.disabled && !el.readOnly && el.getClientRects().length > 0;
  const store = { password: null, user: null };
  globalThis.__yukioshiLogin = store;
  const passwords = [...document.querySelectorAll('input[type=password]')].filter(visible);
  if (passwords.length !== 1) return { count: passwords.length, user: false };
  store.password = passwords[0];
  const scope = store.password.form || document;
  const before = [...scope.querySelectorAll('input')].filter((el) => visible(el)
    && ['', 'text', 'email'].includes(el.type)
    && (el.compareDocumentPosition(store.password) & Node.DOCUMENT_POSITION_FOLLOWING));
  const named = before.filter((el) => el.autocomplete === 'username' || el.type === 'email'
    || /user|login|email|mail|account/i.test(`${el.name} ${el.id}`));
  store.user = named.length > 0 ? named[named.length - 1] : null;
  return { count: 1, user: store.user !== null };
})()"#;

/// Focuses the prepared field and reports whether it has the focus.
fn focus(field: &str) -> String {
    format!(
        "(() => {{ const el = globalThis.__yukioshiLogin.{field}; el.focus(); return document.activeElement === el; }})()"
    )
}

const FORGET: &str = "delete globalThis.__yukioshiLogin";

/// The frames of a frame tree, as (id, security origin). A frame without an origin is left out, so it never matches.
fn frames(node: &Value, out: &mut Vec<(String, String)>) {
    let frame = &node["frame"];
    if let (Some(id), Some(origin)) = (frame["id"].as_str(), frame["securityOrigin"].as_str()) {
        out.push((id.to_owned(), origin.to_owned()));
    }
    for child in node["childFrames"].as_array().into_iter().flatten() {
        frames(child, out);
    }
}

/// The frames that may be filled: the top page must have exactly `origin`, otherwise nothing is filled even when a
/// frame has it. Returns the ids of the frames with exactly `origin`. Pure, so the check is tested without a browser.
fn fill_frames(tree: &Value, origin: &str) -> Result<Vec<String>, LoginError> {
    let mut all = Vec::new();
    frames(&tree["frameTree"], &mut all);
    let top = tree["frameTree"]["frame"]["id"].as_str().unwrap_or_default();
    if !all.iter().any(|(id, found)| id == top && found == origin) {
        return Err(LoginError::WrongPage(origin.to_owned()));
    }
    Ok(all.into_iter().filter(|(_, found)| found == origin).map(|(id, _)| id).collect())
}

/// Evaluates `expression` in the isolated world `context` and returns the result object.
async fn evaluate(
    client: &Client,
    session: &str,
    context: &Value,
    expression: &str,
    by_value: bool,
) -> Result<Value, CdpError> {
    let answer = client
        .call_in(
            session,
            "Runtime.evaluate",
            json!({ "expression": expression, "contextId": context, "returnByValue": by_value }),
        )
        .await?;
    Ok(answer["result"].clone())
}

/// Types the username (when given) and the password into the one password field of the page whose frame
/// has exactly `origin`. The backend node id of the username field is added to `private` before it is typed.
pub async fn fill(
    client: &Client,
    session: &str,
    origin: &str,
    username: Option<&str>,
    password: &str,
    private: &mut BTreeSet<u64>,
) -> Result<(), LoginError> {
    let tree = client.call_in(session, "Page.getFrameTree", json!({})).await?;
    let frames = fill_frames(&tree, origin)?;

    let mut count = 0;
    let mut target = None;
    for frame in &frames {
        let world = client
            .call_in(
                session,
                "Page.createIsolatedWorld",
                json!({ "frameId": frame, "worldName": "yukioshi-login" }),
            )
            .await?;
        let context = world["executionContextId"].clone();
        let value = evaluate(client, session, &context, PREPARE, true).await?["value"].clone();
        let found = value["count"].as_u64().unwrap_or(0) as usize;
        count += found;
        if found == 1 {
            target = Some((context, value["user"].as_bool().unwrap_or(false)));
        }
    }
    let Some((context, has_user)) = target.filter(|_| count == 1) else {
        return Err(LoginError::FieldCount { origin: origin.to_owned(), count });
    };
    if username.is_some() && !has_user {
        return Err(LoginError::NoUserField);
    }

    if let (Some(name), true) = (username, has_user) {
        let object =
            evaluate(client, session, &context, "globalThis.__yukioshiLogin.user", false).await?;
        let object_id = object["objectId"].as_str().unwrap_or_default();
        let described =
            client.call_in(session, "DOM.describeNode", json!({ "objectId": object_id })).await?;
        if let Some(backend) = described["node"]["backendNodeId"].as_u64() {
            private.insert(backend);
        }
        if evaluate(client, session, &context, &focus("user"), true).await?["value"] != json!(true)
        {
            return Err(LoginError::NotFocused);
        }
        client.call_in(session, "Input.insertText", json!({ "text": name })).await?;
    }

    if evaluate(client, session, &context, &focus("password"), true).await?["value"] != json!(true)
    {
        return Err(LoginError::NotFocused);
    }
    client.call_in(session, "Input.insertText", json!({ "text": password })).await?;
    evaluate(client, session, &context, FORGET, true).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(top: &str, child: &str) -> Value {
        json!({"frameTree": {
            "frame": {"id": "top", "securityOrigin": top},
            "childFrames": [{"frame": {"id": "child", "securityOrigin": child}}],
        }})
    }

    /// Without the top-page check in `fill_frames`, this test fails: the saved origin is in the frame, not on the top page.
    #[test]
    fn a_frame_of_the_saved_origin_inside_another_top_page_is_refused() {
        let result =
            fill_frames(&tree("http://localhost:1", "http://127.0.0.1:1"), "http://127.0.0.1:1");
        assert!(matches!(result, Err(LoginError::WrongPage(_))), "{result:?}");
    }

    #[test]
    fn a_page_of_the_saved_origin_lists_its_frames_of_that_origin() {
        let result =
            fill_frames(&tree("http://127.0.0.1:1", "http://127.0.0.1:1"), "http://127.0.0.1:1");
        assert_eq!(result.expect("the top page is the saved origin"), vec!["top", "child"]);
    }

    #[test]
    fn a_frame_of_another_origin_is_not_listed() {
        let result =
            fill_frames(&tree("http://127.0.0.1:1", "https://other.example"), "http://127.0.0.1:1");
        assert_eq!(result.expect("the top page is the saved origin"), vec!["top"]);
    }

    #[test]
    fn a_frame_without_an_origin_never_matches() {
        let tree = json!({"frameTree": {
            "frame": {"id": "top", "securityOrigin": "http://127.0.0.1:1"},
            "childFrames": [{"frame": {"id": "child"}}],
        }});
        let result = fill_frames(&tree, "http://127.0.0.1:1");
        assert_eq!(result.expect("the top page is the saved origin"), vec!["top"]);
    }
}
