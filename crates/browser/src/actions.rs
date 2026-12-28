//! Input actions on one element of a page: click, fill, press, select and check.
//! An element is named by its reference, the DOM node id that the outline gave it. Clicks and
//! key presses go through the DevTools input events, so the page sees what a person would do.

use serde_json::{Value, json};
use thiserror::Error;

use crate::cdp::{CdpError, Client};

#[derive(Debug, Error)]
pub enum ActionError {
    #[error("@e{0} is no longer on the page; take a new outline and choose again")]
    StaleRef(u64),
    #[error("@e{0} has no box on the screen; scroll to it or wait until it shows")]
    NotVisible(u64),
    #[error("@e{0} did not keep the focus: the page moved it, so nothing was typed")]
    FocusMoved(u64),
    #[error("@e{0} changed since the call was checked: nothing was typed")]
    FieldChanged(u64),
    #[error("nothing on the page has the focus")]
    NoFocus,
    #[error("@e{reference} is not {expected}")]
    WrongElement { reference: u64, expected: &'static str },
    #[error("@e{reference} has no option with the value or text {value:?}")]
    NoSuchOption { reference: u64, value: String },
    #[error(
        "{0:?} is not a key name; use Enter, Tab, Escape, Backspace, Delete, an arrow key or one character"
    )]
    UnknownKey(String),
    #[error(transparent)]
    Browser(#[from] CdpError),
}

/// Clicks the middle of the element, after scrolling it into view.
pub async fn click(client: &Client, session: &str, reference: u64) -> Result<(), ActionError> {
    node_call(client, session, reference, "DOM.scrollIntoViewIfNeeded", json!({})).await?;
    let model = node_call(client, session, reference, "DOM.getBoxModel", json!({})).await?;
    let (x, y) = centre(&model["model"]["content"]).ok_or(ActionError::NotVisible(reference))?;
    mouse(client, session, "mousePressed", x, y).await?;
    mouse(client, session, "mouseReleased", x, y).await
}

/// Replaces the text of a text field or text area. The element gets the new text in place of
/// the old text; an empty text deletes the old text. Nothing is typed unless the element has the
/// focus and `accept` takes its description as it is then: the page may move the focus or change
/// the field between the check of a call and the typing.
pub async fn fill(
    client: &Client,
    session: &str,
    reference: u64,
    text: &str,
    accept: impl Fn(&Value) -> bool,
) -> Result<(), ActionError> {
    node_call(client, session, reference, "DOM.focus", json!({})).await?;
    let object = object_id(client, session, reference).await?;
    if call_on(client, session, &object, IS_FOCUSED, json!([])).await? != json!(true) {
        return Err(ActionError::FocusMoved(reference));
    }
    if !accept(&describe(client, session, reference).await?) {
        return Err(ActionError::FieldChanged(reference));
    }
    call_on(client, session, &object, SELECT_ALL, json!([])).await?;
    if text.is_empty() {
        return press(client, session, "Delete").await;
    }
    client.call_in(session, "Input.insertText", json!({ "text": text })).await?;
    Ok(())
}

/// The DOM node of an element, as `DOM.describeNode` returns it (attributes as a flat name, value list).
/// Typing uses it to tell a plain field from a password or payment field.
pub async fn describe(
    client: &Client,
    session: &str,
    reference: u64,
) -> Result<Value, ActionError> {
    let answer = node_call(client, session, reference, "DOM.describeNode", json!({})).await?;
    Ok(answer["node"].clone())
}

/// Presses one key on the focused element. The name is a key such as Enter, or one character.
pub async fn press(client: &Client, session: &str, name: &str) -> Result<(), ActionError> {
    let key = key_press(name)?;
    client.call_in(session, "Input.dispatchKeyEvent", key_event("keyDown", &key)).await?;
    client.call_in(session, "Input.dispatchKeyEvent", key_event("keyUp", &key)).await?;
    Ok(())
}

/// Chooses the option of a select list whose value or text is `value`.
pub async fn select(
    client: &Client,
    session: &str,
    reference: u64,
    value: &str,
) -> Result<(), ActionError> {
    let object = object_id(client, session, reference).await?;
    let outcome =
        call_on(client, session, &object, SELECT_OPTION, json!([{ "value": value }])).await?;
    match outcome.as_str() {
        Some("selected") => Ok(()),
        Some("no-option") => Err(ActionError::NoSuchOption { reference, value: value.to_string() }),
        _ => Err(ActionError::WrongElement { reference, expected: "a select list" }),
    }
}

/// Sets a checkbox on or off. It clicks only when the box is in another state.
pub async fn check(
    client: &Client,
    session: &str,
    reference: u64,
    wanted: bool,
) -> Result<(), ActionError> {
    let object = object_id(client, session, reference).await?;
    let state = call_on(client, session, &object, CHECKBOX_STATE, json!([])).await?;
    match state.as_bool() {
        Some(current) if current == wanted => Ok(()),
        Some(_) => click(client, session, reference).await,
        None => Err(ActionError::WrongElement { reference, expected: "a checkbox" }),
    }
}

/// What a question about a click, select or check saw of its element: the DOM node, its tag, its
/// `type` and `autocomplete` (which decide the field kind), its accessibility role and name, and the
/// action of its form. The call compares it again before it acts (see tools::changed_since_question).
pub async fn fingerprint(
    client: &Client,
    session: &str,
    reference: u64,
) -> Result<Value, ActionError> {
    let node =
        node_call(client, session, reference, "DOM.describeNode", json!({})).await?["node"].clone();
    let object = object_id(client, session, reference).await?;
    let action = call_on(client, session, &object, FORM_ACTION, json!([])).await?;
    let access = client
        .call_in(
            session,
            "Accessibility.getPartialAXTree",
            json!({ "backendNodeId": reference, "fetchRelatives": false }),
        )
        .await
        .map_err(|err| classify(err, reference))?;
    let first = &access["nodes"][0];
    Ok(json!({
        "node": reference,
        "tag": node["nodeName"],
        "type": attribute(&node, "type"),
        "autocomplete": attribute(&node, "autocomplete"),
        "role": first["role"]["value"],
        "name": first["name"]["value"],
        "action": action,
    }))
}

/// The fingerprint of the element that has the focus, for a key press.
pub async fn focused(client: &Client, session: &str) -> Result<Value, ActionError> {
    let answer = client
        .call_in(session, "Runtime.evaluate", json!({ "expression": "document.activeElement" }))
        .await?;
    let object = answer["result"]["objectId"].as_str().ok_or(ActionError::NoFocus)?;
    let described =
        client.call_in(session, "DOM.describeNode", json!({ "objectId": object })).await?;
    let reference = described["node"]["backendNodeId"].as_u64().ok_or(ActionError::NoFocus)?;
    fingerprint(client, session, reference).await
}

/// The value of one attribute of a node, as `DOM.describeNode` lists them (a flat name, value list).
fn attribute(node: &Value, name: &str) -> Value {
    let Some(flat) = node.get("attributes").and_then(Value::as_array) else {
        return Value::Null;
    };
    let (pairs, _rest) = flat.as_chunks::<2>();
    pairs
        .iter()
        .find(|[key, _]| key.as_str() == Some(name))
        .map_or(Value::Null, |[_, value]| value.clone())
}

const FORM_ACTION: &str = "function() {
    const form = this.form || this.closest('form');
    return form ? form.getAttribute('action') : null;
}";

const IS_FOCUSED: &str = "function() { return this === this.ownerDocument.activeElement; }";
const SELECT_ALL: &str = "function() { if (typeof this.select === 'function') this.select(); }";

const SELECT_OPTION: &str = "function(wanted) {
    if (this.tagName !== 'SELECT') return 'not-select';
    const option = Array.from(this.options).find((o) => o.value === wanted.value || o.text === wanted.value);
    if (!option) return 'no-option';
    this.value = option.value;
    this.dispatchEvent(new Event('input', { bubbles: true }));
    this.dispatchEvent(new Event('change', { bubbles: true }));
    return 'selected';
}";

/// Radio buttons are left out: unchecking one is not an action a click can do.
const CHECKBOX_STATE: &str =
    "function() { return this.type === 'checkbox' ? this.checked : null; }";

/// Runs a DOM request about one element. Its reference is sent as the node id.
async fn node_call(
    client: &Client,
    session: &str,
    reference: u64,
    method: &str,
    mut params: Value,
) -> Result<Value, ActionError> {
    params["backendNodeId"] = json!(reference);
    client.call_in(session, method, params).await.map_err(|err| classify(err, reference))
}

/// Turns the browser's refusal into the reason a caller can act on. Chromium words these
/// refusals itself: an element without a layout (hidden, or not rendered) and a box that cannot
/// be computed both mean that nothing can be clicked.
fn classify(err: CdpError, reference: u64) -> ActionError {
    match &err {
        CdpError::Refused { message, .. } if message.contains("No node with given id") => {
            ActionError::StaleRef(reference)
        }
        CdpError::Refused { message, .. }
            if message.contains("does not have a layout object")
                || message.contains("Could not compute box model") =>
        {
            ActionError::NotVisible(reference)
        }
        _ => ActionError::Browser(err),
    }
}

async fn object_id(client: &Client, session: &str, reference: u64) -> Result<String, ActionError> {
    let answer = node_call(client, session, reference, "DOM.resolveNode", json!({})).await?;
    answer["object"]["objectId"]
        .as_str()
        .map(str::to_string)
        .ok_or(ActionError::StaleRef(reference))
}

/// Calls a function on the element and returns the value it gives back.
async fn call_on(
    client: &Client,
    session: &str,
    object: &str,
    function: &str,
    arguments: Value,
) -> Result<Value, ActionError> {
    let answer = client
        .call_in(
            session,
            "Runtime.callFunctionOn",
            json!({
                "objectId": object,
                "functionDeclaration": function,
                "arguments": arguments,
                "returnByValue": true,
            }),
        )
        .await?;
    Ok(answer["result"]["value"].clone())
}

/// The middle of a box, from its four corners as DOM.getBoxModel gives them.
fn centre(content: &Value) -> Option<(f64, f64)> {
    let corners = content.as_array()?;
    if corners.len() != 8 {
        return None;
    }
    let numbers: Vec<f64> = corners.iter().map(Value::as_f64).collect::<Option<_>>()?;
    let x = numbers.iter().step_by(2).sum::<f64>() / 4.0;
    let y = numbers.iter().skip(1).step_by(2).sum::<f64>() / 4.0;
    Some((x, y))
}

async fn mouse(
    client: &Client,
    session: &str,
    kind: &str,
    x: f64,
    y: f64,
) -> Result<(), ActionError> {
    let params = json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 });
    client.call_in(session, "Input.dispatchMouseEvent", params).await?;
    Ok(())
}

/// One key as the Input domain needs it.
struct KeyPress {
    key: String,
    code: String,
    key_code: u32,
    text: Option<String>,
}

/// Named keys: name, key code and the text they type, if any.
const NAMED_KEYS: &[(&str, u32, Option<&str>)] = &[
    ("Enter", 13, Some("\r")),
    ("Tab", 9, None),
    ("Escape", 27, None),
    ("Backspace", 8, None),
    ("Delete", 46, None),
    ("ArrowLeft", 37, None),
    ("ArrowUp", 38, None),
    ("ArrowRight", 39, None),
    ("ArrowDown", 40, None),
];

fn key_press(name: &str) -> Result<KeyPress, ActionError> {
    if let Some((known, key_code, text)) = NAMED_KEYS.iter().find(|(known, _, _)| *known == name) {
        return Ok(KeyPress {
            key: known.to_string(),
            code: known.to_string(),
            key_code: *key_code,
            text: text.map(str::to_string),
        });
    }
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(character), None) => Ok(KeyPress {
            key: character.to_string(),
            code: String::new(),
            key_code: 0,
            text: Some(character.to_string()),
        }),
        _ => Err(ActionError::UnknownKey(name.to_string())),
    }
}

fn key_event(kind: &str, key: &KeyPress) -> Value {
    let mut params = json!({
        "type": kind,
        "key": key.key,
        "code": key.code,
        "windowsVirtualKeyCode": key.key_code,
    });
    if let Some(text) = &key.text {
        params["text"] = json!(text);
    }
    params
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::cdp::{
        REQUEST_TIMEOUT,
        fake::{FakeBrowser, fake_browser},
    };

    const SESSION: &str = "S1";

    /// Answers the next request, which must have the given method, and returns the request.
    async fn answer(browser: &mut FakeBrowser, method: &str, result: Value) -> Value {
        let request = browser.next_request().await;
        assert_eq!(request["method"], method, "unexpected request {request}");
        assert_eq!(request["sessionId"], SESSION);
        browser.send(json!({ "id": request["id"], "result": result })).await;
        request
    }

    /// Refuses the next request, which must have the given method.
    async fn refuse(browser: &mut FakeBrowser, method: &str, message: &str) {
        let request = browser.next_request().await;
        assert_eq!(request["method"], method, "unexpected request {request}");
        let error = json!({ "code": -32000, "message": message });
        browser.send(json!({ "id": request["id"], "error": error })).await;
    }

    fn box_at(x: i64, y: i64) -> Value {
        json!({ "model": { "content": [x, y, x + 20, y, x + 20, y + 10, x, y + 10] } })
    }

    #[tokio::test]
    async fn click_presses_and_releases_at_the_centre_of_the_box() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, (box_request, pressed, released)) =
            tokio::join!(click(&client, SESSION, 7), async {
                answer(&mut browser, "DOM.scrollIntoViewIfNeeded", json!({})).await;
                let box_request = answer(&mut browser, "DOM.getBoxModel", box_at(10, 20)).await;
                let pressed = answer(&mut browser, "Input.dispatchMouseEvent", json!({})).await;
                let released = answer(&mut browser, "Input.dispatchMouseEvent", json!({})).await;
                (box_request, pressed, released)
            });
        result.expect("the click succeeds");
        assert_eq!(box_request["params"]["backendNodeId"], 7);
        assert_eq!(pressed["params"]["type"], "mousePressed");
        assert_eq!(pressed["params"]["x"].as_f64(), Some(20.0));
        assert_eq!(pressed["params"]["y"].as_f64(), Some(25.0));
        assert_eq!(released["params"]["type"], "mouseReleased");
    }

    #[tokio::test]
    async fn click_on_a_node_the_page_no_longer_has_is_stale() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(click(&client, SESSION, 7), async {
            refuse(&mut browser, "DOM.scrollIntoViewIfNeeded", "No node with given id found").await;
        });
        assert!(matches!(result, Err(ActionError::StaleRef(7))), "got {result:?}");
    }

    #[tokio::test]
    async fn click_on_a_hidden_element_is_not_visible() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(click(&client, SESSION, 7), async {
            refuse(
                &mut browser,
                "DOM.scrollIntoViewIfNeeded",
                "Node does not have a layout object",
            )
            .await;
        });
        assert!(matches!(result, Err(ActionError::NotVisible(7))), "got {result:?}");
    }

    #[tokio::test]
    async fn click_on_a_box_that_cannot_be_computed_is_not_visible() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(click(&client, SESSION, 7), async {
            answer(&mut browser, "DOM.scrollIntoViewIfNeeded", json!({})).await;
            refuse(&mut browser, "DOM.getBoxModel", "Could not compute box model.").await;
        });
        assert!(matches!(result, Err(ActionError::NotVisible(7))), "got {result:?}");
    }

    /// The answers of a fill that gets the focus, a text field and the same kind as it had.
    fn focused_plain_field() -> (Value, Value) {
        (
            json!({ "result": { "value": true } }),
            json!({ "node": { "nodeName": "INPUT", "attributes": ["type", "text"] } }),
        )
    }

    #[tokio::test]
    async fn fill_selects_the_old_text_and_types_the_new_text() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (focused, node) = focused_plain_field();
        let (result, (insert,)) = tokio::join!(fill(&client, SESSION, 7, "hi", |_| true), async {
            answer(&mut browser, "DOM.focus", json!({})).await;
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", focused).await;
            answer(&mut browser, "DOM.describeNode", node).await;
            let select = answer(&mut browser, "Runtime.callFunctionOn", json!({})).await;
            assert_eq!(select["params"]["objectId"], "O1");
            (answer(&mut browser, "Input.insertText", json!({})).await,)
        });
        result.expect("the fill succeeds");
        assert_eq!(insert["params"]["text"], "hi");
    }

    #[tokio::test]
    async fn fill_with_an_empty_text_deletes_the_old_text() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (focused, node) = focused_plain_field();
        let (result, (key_down,)) = tokio::join!(fill(&client, SESSION, 7, "", |_| true), async {
            answer(&mut browser, "DOM.focus", json!({})).await;
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", focused).await;
            answer(&mut browser, "DOM.describeNode", node).await;
            answer(&mut browser, "Runtime.callFunctionOn", json!({})).await;
            let key_down = answer(&mut browser, "Input.dispatchKeyEvent", json!({})).await;
            answer(&mut browser, "Input.dispatchKeyEvent", json!({})).await;
            (key_down,)
        });
        result.expect("the fill succeeds");
        assert_eq!(key_down["params"]["key"], "Delete");
    }

    /// The page moved the focus to another element: nothing may be typed into that one.
    #[tokio::test]
    async fn fill_types_nothing_when_the_focus_moved() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(fill(&client, SESSION, 7, "secret", |_| true), async {
            answer(&mut browser, "DOM.focus", json!({})).await;
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", json!({ "result": { "value": false } }))
                .await;
        });
        assert!(matches!(result, Err(ActionError::FocusMoved(7))), "got {result:?}");
    }

    /// The field is no longer the kind the call was checked for: nothing is typed.
    #[tokio::test]
    async fn fill_types_nothing_when_the_field_changed_kind() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (focused, node) = focused_plain_field();
        let (result, ()) = tokio::join!(
            fill(&client, SESSION, 7, "secret", |node| node["nodeName"] == "TEXTAREA"),
            async {
                answer(&mut browser, "DOM.focus", json!({})).await;
                answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                    .await;
                answer(&mut browser, "Runtime.callFunctionOn", focused).await;
                answer(&mut browser, "DOM.describeNode", node).await;
            }
        );
        assert!(matches!(result, Err(ActionError::FieldChanged(7))), "got {result:?}");
    }

    #[tokio::test]
    async fn press_sends_the_key_down_and_up_with_its_code() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, (down, up)) = tokio::join!(press(&client, SESSION, "Enter"), async {
            let down = answer(&mut browser, "Input.dispatchKeyEvent", json!({})).await;
            let up = answer(&mut browser, "Input.dispatchKeyEvent", json!({})).await;
            (down, up)
        });
        result.expect("the key press succeeds");
        assert_eq!(down["params"]["type"], "keyDown");
        assert_eq!(down["params"]["key"], "Enter");
        assert_eq!(down["params"]["code"], "Enter");
        assert_eq!(down["params"]["windowsVirtualKeyCode"], 13);
        assert_eq!(down["params"]["text"], "\r");
        assert_eq!(up["params"]["type"], "keyUp");
    }

    #[tokio::test]
    async fn press_refuses_a_name_that_is_not_a_key_before_sending_anything() {
        let (client, _browser) = fake_browser(REQUEST_TIMEOUT);
        let result = press(&client, SESSION, "Entr").await;
        assert!(matches!(result, Err(ActionError::UnknownKey(name)) if name == "Entr"));
    }

    #[tokio::test]
    async fn select_sets_the_option_it_was_given() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, (call,)) = tokio::join!(select(&client, SESSION, 7, "Large"), async {
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            (answer(
                &mut browser,
                "Runtime.callFunctionOn",
                json!({ "result": { "value": "selected" } }),
            )
            .await,)
        });
        result.expect("the select succeeds");
        assert_eq!(call["params"]["arguments"], json!([{ "value": "Large" }]));
    }

    #[tokio::test]
    async fn select_refuses_an_option_the_list_does_not_have() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(select(&client, SESSION, 7, "Huge"), async {
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(
                &mut browser,
                "Runtime.callFunctionOn",
                json!({ "result": { "value": "no-option" } }),
            )
            .await;
        });
        assert!(matches!(result, Err(ActionError::NoSuchOption { reference: 7, .. })));
    }

    #[tokio::test]
    async fn check_does_nothing_when_the_box_is_already_in_the_wanted_state() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(check(&client, SESSION, 7, true), async {
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", json!({ "result": { "value": true } }))
                .await;
        });
        result.expect("the check succeeds");
    }

    #[tokio::test]
    async fn check_clicks_when_the_box_is_in_the_other_state() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, (pressed,)) = tokio::join!(check(&client, SESSION, 7, true), async {
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", json!({ "result": { "value": false } }))
                .await;
            answer(&mut browser, "DOM.scrollIntoViewIfNeeded", json!({})).await;
            answer(&mut browser, "DOM.getBoxModel", box_at(0, 0)).await;
            let pressed = answer(&mut browser, "Input.dispatchMouseEvent", json!({})).await;
            answer(&mut browser, "Input.dispatchMouseEvent", json!({})).await;
            (pressed,)
        });
        result.expect("the check succeeds");
        assert_eq!(pressed["params"]["type"], "mousePressed");
    }

    #[tokio::test]
    async fn check_refuses_an_element_that_is_not_a_checkbox() {
        let (client, mut browser) = fake_browser(REQUEST_TIMEOUT);
        let (result, ()) = tokio::join!(check(&client, SESSION, 7, true), async {
            answer(&mut browser, "DOM.resolveNode", json!({ "object": { "objectId": "O1" } }))
                .await;
            answer(&mut browser, "Runtime.callFunctionOn", json!({ "result": { "value": null } }))
                .await;
        });
        assert!(matches!(result, Err(ActionError::WrongElement { reference: 7, .. })));
    }
}
