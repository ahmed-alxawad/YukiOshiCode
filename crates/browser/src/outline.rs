//! Builds the short page outline a model reads, from the accessibility tree of a page.
//!
//! The input is the whole result of `Accessibility.getFullAXTree`. Each line keeps the DOM node id
//! as its reference (`@e<id>`), which the browser actions use to find the element again. Values of
//! text fields are never written out, so a typed password cannot reach the model.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use thiserror::Error;

/// Longest name or value kept on one line. Longer text is cut and ends with an ellipsis.
const TEXT_LIMIT: usize = 200;

/// Roles of controls whose value the user types or picks. Their value is shown only when the
/// DOM tells us the field is a plain one (see `field_kind`).
pub const EDITABLE_ROLES: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton"];

/// Input types whose value is an ordinary, visible text. Every other input type is hidden.
const PLAIN_INPUT_TYPES: &[&str] = &["text", "search", "email", "url", "tel", "number"];

/// Roles that only group other content. They are shown through their children.
const WRAPPER_ROLES: &[&str] = &["none", "generic", "LabelText", "LineBreak"];

/// Text nodes repeat the name of their parent, and the value of a field. They are shown only
/// where the parent has no name of its own and is not a field.
const TEXT_ROLES: &[&str] = &["StaticText", "InlineTextBox"];

/// Landmark roles that a read can be scoped to, by name.
pub const LANDMARK_ROLES: &[&str] = &[
    "main",
    "form",
    "dialog",
    "navigation",
    "article",
    "search",
    "banner",
    "contentinfo",
    "complementary",
    "region",
];

/// A navigation list with more lines than this is folded in a whole-page read.
pub const FOLD_MIN_ENTRIES: usize = 20;

/// What a read starts from: one element by its reference, or the first landmark of a role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    Element(u64),
    Landmark(&'static str),
}

/// Whether the value of a field may be written into the outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Plain,
    Hidden,
}

/// Decides the kind of a field from its DOM node, as `DOM.describeNode` returns it.
/// Passwords, one-time codes, card fields and fields of unknown kind are hidden.
pub fn field_kind(node: &Value) -> FieldKind {
    let name = node.get("nodeName").and_then(Value::as_str).unwrap_or_default();
    let attributes = attribute_pairs(node);
    match name {
        // A text area or list that asks for a secret (a password, a code, a card number) is not
        // plain: its value must not reach the model, as an input's would not.
        "TEXTAREA" | "SELECT" if !has_secret_hint(&attributes) => FieldKind::Plain,
        "INPUT" if input_is_plain(&attributes) => FieldKind::Plain,
        _ => FieldKind::Hidden,
    }
}

/// Reads the `[name, value, name, value, ...]` list that `DOM.describeNode` sends.
fn attribute_pairs(node: &Value) -> Vec<(String, String)> {
    let Some(flat) = node.get("attributes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let (pairs, _rest) = flat.as_chunks::<2>();
    pairs
        .iter()
        .filter_map(|[name, value]| {
            Some((name.as_str()?.to_ascii_lowercase(), value.as_str()?.to_string()))
        })
        .collect()
}

fn attribute<'a>(attributes: &'a [(String, String)], key: &str) -> Option<&'a str> {
    attributes.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
}

/// An input without a type is a text input. Autofill hints for secrets win over the type.
fn has_secret_hint(attributes: &[(String, String)]) -> bool {
    attribute(attributes, "autocomplete").unwrap_or_default().split_whitespace().any(is_secret_hint)
}

fn input_is_plain(attributes: &[(String, String)]) -> bool {
    let input_type = attribute(attributes, "type").unwrap_or("text").to_ascii_lowercase();
    if !PLAIN_INPUT_TYPES.contains(&input_type.as_str()) {
        return false;
    }
    let hints = attribute(attributes, "autocomplete").unwrap_or_default();
    !hints.split_whitespace().any(is_secret_hint)
}

fn is_secret_hint(token: &str) -> bool {
    matches!(token, "one-time-code" | "current-password" | "new-password")
        || token.starts_with("cc-")
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum OutlineError {
    #[error("accessibility tree has no `nodes` list; pass the whole getFullAXTree result")]
    MissingNodes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub reference: u64,
    pub depth: usize,
    pub role: String,
    pub name: String,
    pub value: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    pub entries: Vec<Entry>,
    /// True when entries were left out because the character limit was reached.
    pub truncated: bool,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Entries that are new, or whose role, name or value differs from the previous outline.
    pub changed: Vec<Entry>,
    /// References that were in the previous outline and are gone now.
    pub removed: Vec<u64>,
}

/// Builds the outline of a tree and stops before its text would pass `max_chars`.
/// `fields` maps a reference to the kind of its DOM field. Editable controls missing from it are
/// hidden.
pub fn build(
    tree: &Value,
    fields: &HashMap<u64, FieldKind>,
    max_chars: usize,
) -> Result<Outline, OutlineError> {
    let nodes = tree.get("nodes").and_then(Value::as_array).ok_or(OutlineError::MissingNodes)?;
    let Some(root) = nodes.first() else {
        return Ok(Outline::default());
    };
    let by_id: HashMap<&str, &Value> =
        nodes.iter().filter_map(|node| Some((node_id(node)?, node))).collect();

    let mut outline = Outline::default();
    let mut used = 0;
    let mut visited = HashSet::new();
    let mut stack = vec![(root, 0, true)];
    while let Some((node, depth, text_allowed)) = stack.pop() {
        if node_id(node).is_some_and(|id| !visited.insert(id)) {
            continue;
        }
        let entry = entry_for(node, depth, text_allowed, fields);
        let (child_depth, child_text_allowed) = match &entry {
            Some(entry) => (depth + 1, text_below(entry)),
            None => (depth, text_allowed && !is_label(node)),
        };
        if let Some(entry) = entry {
            let width = render_entry(&entry).chars().count() + 1;
            if used + width > max_chars {
                outline.truncated = true;
                break;
            }
            used += width;
            outline.entries.push(entry);
        }
        push_children(&mut stack, node, &by_id, child_depth, child_text_allowed);
    }
    Ok(outline)
}

/// Lists what is new or changed in `current` against `previous`, and what was removed.
pub fn changes(previous: &Outline, current: &Outline) -> Changes {
    let before: HashMap<u64, &Entry> =
        previous.entries.iter().map(|entry| (entry.reference, entry)).collect();
    let now: HashSet<u64> = current.entries.iter().map(|entry| entry.reference).collect();
    let changed = current
        .entries
        .iter()
        .filter(|entry| before.get(&entry.reference).is_none_or(|old| !same_content(old, entry)))
        .cloned()
        .collect();
    let removed = previous
        .entries
        .iter()
        .map(|entry| entry.reference)
        .filter(|reference| !now.contains(reference))
        .collect();
    Changes { changed, removed }
}

impl Outline {
    pub fn render(&self) -> String {
        render_lines(&self.entries, false)
    }
}

/// Renders entries as lines. With `fold`, a navigation list of more than `FOLD_MIN_ENTRIES` lines
/// is shown as one line that keeps its reference, and its links are left out: a read with that
/// reference as its scope lists them all.
pub fn render_lines(entries: &[Entry], fold: bool) -> String {
    let mut lines = Vec::new();
    let mut index = 0;
    while index < entries.len() {
        let entry = &entries[index];
        let end = subtree_end(entries, index);
        let below = end - index - 1;
        if fold && entry.role == "navigation" && below > FOLD_MIN_ENTRIES {
            let indent = "  ".repeat(entry.depth);
            let name =
                if entry.name.is_empty() { String::new() } else { format!(" {:?}", entry.name) };
            lines.push(format!(
                "{indent}@e{} navigation{name} ({below} lines folded: read with scope @e{} to list them)",
                entry.reference, entry.reference
            ));
            index = end;
        } else {
            lines.push(render_entry(entry));
            index += 1;
        }
    }
    lines.join("\n")
}

/// The first entry that has `scope`'s reference or role, the entries below it, and how many
/// entries have that role (1 for a reference). None when no entry matches.
pub fn scoped<'a>(outline: &'a Outline, scope: &Scope) -> Option<(&'a [Entry], usize)> {
    let matches = |entry: &Entry| match scope {
        Scope::Element(reference) => entry.reference == *reference,
        Scope::Landmark(role) => entry.role == *role,
    };
    let start = outline.entries.iter().position(matches)?;
    let count = outline.entries.iter().filter(|entry| matches(entry)).count();
    let end = subtree_end(&outline.entries, start);
    Some((&outline.entries[start..end], count))
}

/// Where the entry at `start` and the entries below it end: the first entry at its depth or
/// above. Children of an entry are one level deeper (see `build`).
fn subtree_end(entries: &[Entry], start: usize) -> usize {
    let depth = entries[start].depth;
    entries[start + 1..]
        .iter()
        .position(|entry| entry.depth <= depth)
        .map_or(entries.len(), |below| start + 1 + below)
}

impl Changes {
    pub fn render(&self) -> String {
        let mut lines: Vec<String> = self.changed.iter().map(render_entry).collect();
        lines.extend(self.removed.iter().map(|reference| format!("removed @e{reference}")));
        lines.join("\n")
    }
}

fn node_id(node: &Value) -> Option<&str> {
    node.get("nodeId")?.as_str()
}

/// Returns the line for a node, or None when the node is hidden, a plain wrapper, a text node
/// that would repeat its parent, or has no DOM id to refer to. Nodes without a line still pass
/// their children on.
fn entry_for(
    node: &Value,
    depth: usize,
    text_allowed: bool,
    fields: &HashMap<u64, FieldKind>,
) -> Option<Entry> {
    if node.get("ignored").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let reference = node.get("backendDOMNodeId").and_then(Value::as_u64)?;
    let role = text_at(node, "role");
    let name = clean(&text_at(node, "name"));
    if TEXT_ROLES.contains(&role.as_str()) && (!text_allowed || name.is_empty()) {
        return None;
    }
    if WRAPPER_ROLES.contains(&role.as_str()) && name.is_empty() {
        return None;
    }
    let value = value_for(node, &role, reference, fields);
    Some(Entry { reference, depth, role, name, value })
}

/// A label repeats the name of the control it belongs to, which is already shown.
fn is_label(node: &Value) -> bool {
    text_at(node, "role") == "LabelText"
}

/// Whether text nodes below an entry may be shown: the entry must not name itself or be a field.
fn text_below(entry: &Entry) -> bool {
    entry.name.is_empty() && !EDITABLE_ROLES.contains(&entry.role.as_str())
}

fn value_for(
    node: &Value,
    role: &str,
    reference: u64,
    fields: &HashMap<u64, FieldKind>,
) -> Option<String> {
    let editable = EDITABLE_ROLES.contains(&role);
    if editable && fields.get(&reference) != Some(&FieldKind::Plain) {
        return None;
    }
    let value = clean(&text_at(node, "value"));
    (!value.is_empty()).then_some(value)
}

/// Reads the `value` of an accessibility field, which Chrome sends as `{"type": .., "value": ..}`.
fn text_at(node: &Value, key: &str) -> String {
    match node.get(key).and_then(|field| field.get("value")) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Puts text on one line and cuts it to `TEXT_LIMIT` characters.
fn clean(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if joined.chars().count() <= TEXT_LIMIT {
        return joined;
    }
    let cut: String = joined.chars().take(TEXT_LIMIT).collect();
    format!("{cut}…")
}

/// Pushes the children in reverse so they pop in document order.
fn push_children<'a>(
    stack: &mut Vec<(&'a Value, usize, bool)>,
    node: &Value,
    by_id: &HashMap<&str, &'a Value>,
    depth: usize,
    text_allowed: bool,
) {
    let Some(child_ids) = node.get("childIds").and_then(Value::as_array) else {
        return;
    };
    let children =
        child_ids.iter().rev().filter_map(Value::as_str).filter_map(|id| by_id.get(id).copied());
    for child in children {
        stack.push((child, depth, text_allowed));
    }
}

fn render_entry(entry: &Entry) -> String {
    let indent = "  ".repeat(entry.depth);
    let mut line = format!("{indent}@e{} {}", entry.reference, entry.role);
    if !entry.name.is_empty() {
        line.push_str(&format!(" {:?}", entry.name));
    }
    if let Some(value) = &entry.value {
        line.push_str(&format!(" = {value:?}"));
    }
    line
}

/// Depth is left out on purpose: a node that only moved is not a change for the model.
fn same_content(old: &Entry, new: &Entry) -> bool {
    old.role == new.role && old.name == new.name && old.value == new.value
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const LIMIT: usize = 20_000;
    const SENTENCE: &str = "The lake was calm in the morning and the boats stayed at the dock while \
        the families walked along the path, talking about the weather and the week ahead.";

    /// One node of a made-up page. Index 0 of a page is the root.
    struct Spec {
        role: &'static str,
        name: String,
        value: Option<String>,
        field: Option<FieldKind>,
        ignored: bool,
        children: Vec<usize>,
    }

    fn spec(role: &'static str, name: impl Into<String>) -> Spec {
        Spec {
            role,
            name: name.into(),
            value: None,
            field: None,
            ignored: false,
            children: Vec::new(),
        }
    }

    fn with_value(mut node: Spec, value: &str) -> Spec {
        node.value = Some(value.to_string());
        node
    }

    fn with_field(mut node: Spec, kind: FieldKind) -> Spec {
        node.field = Some(kind);
        node
    }

    /// The DOM kinds of a made-up page, keyed by the reference that `tree` gives each node.
    fn fields_of(page: &[Spec]) -> HashMap<u64, FieldKind> {
        page.iter()
            .enumerate()
            .filter_map(|(index, node)| Some(((100 + index) as u64, node.field?)))
            .collect()
    }

    fn ignored(mut node: Spec) -> Spec {
        node.ignored = true;
        node
    }

    /// Adds a node under `parent` and returns its index.
    fn add(page: &mut Vec<Spec>, parent: usize, node: Spec) -> usize {
        let index = page.len();
        page.push(node);
        page[parent].children.push(index);
        index
    }

    /// Builds the JSON shape of `Accessibility.getFullAXTree`. Node ids are index + 1.
    fn tree(page: &[Spec]) -> Value {
        let nodes: Vec<Value> = page
            .iter()
            .enumerate()
            .map(|(index, node)| {
                let mut json = json!({
                    "nodeId": (index + 1).to_string(),
                    "ignored": node.ignored,
                    "role": {"type": "role", "value": node.role},
                    "name": {"type": "computedString", "value": node.name},
                    "properties": [],
                    "childIds": node.children.iter().map(|child| (child + 1).to_string())
                        .collect::<Vec<_>>(),
                    "backendDOMNodeId": 100 + index,
                });
                if let Some(value) = &node.value {
                    json["value"] = json!({"type": "string", "value": value});
                }
                json
            })
            .collect();
        json!({ "nodes": nodes })
    }

    /// Makes every node after the first a child of the root, for pages written as a plain list.
    fn flat(mut page: Vec<Spec>) -> Vec<Spec> {
        page[0].children = (1..page.len()).collect();
        page
    }

    fn outline_of(page: &[Spec]) -> Outline {
        build(&tree(page), &fields_of(page), LIMIT).expect("made-up page has a nodes list")
    }

    fn article_page() -> Vec<Spec> {
        let mut page = vec![spec("RootWebArea", "Example article")];
        let nav = add(&mut page, 0, spec("navigation", "Site"));
        for name in ["Home", "News", "About"] {
            add(&mut page, nav, spec("link", name));
        }
        add(&mut page, 0, spec("heading", "A long day at the lake"));
        for paragraph in 0..40 {
            let block = add(&mut page, 0, spec("paragraph", ""));
            add(&mut page, block, spec("StaticText", format!("{paragraph}. {SENTENCE}")));
            add(&mut page, block, spec("link", "read more"));
        }
        page
    }

    fn form_page() -> Vec<Spec> {
        let mut page = vec![spec("RootWebArea", "Create account")];
        let form = add(&mut page, 0, spec("form", "Account"));
        for field in 0..12 {
            add(&mut page, form, spec("StaticText", format!("Field {field} label")));
            let input = with_value(spec("textbox", format!("Field {field}")), "typed");
            add(&mut page, form, with_field(input, FieldKind::Plain));
        }
        let password = with_value(spec("textbox", "Password"), "hunter2");
        add(&mut page, form, with_field(password, FieldKind::Hidden));
        add(&mut page, form, spec("checkbox", "Remember me"));
        add(&mut page, form, spec("button", "Create account"));
        add(&mut page, form, spec("button", "Cancel"));
        page
    }

    fn table_page() -> Vec<Spec> {
        let mut page = vec![spec("RootWebArea", "Sales 2026")];
        let table = add(&mut page, 0, spec("table", "Quarterly sales"));
        for row in 0..30 {
            let line = add(&mut page, table, spec("row", ""));
            for column in ["Region", "Units", "Revenue", "Change", "Owner"] {
                let cell = add(&mut page, line, spec("cell", ""));
                add(&mut page, cell, spec("StaticText", format!("row {row} {column} 12345")));
            }
        }
        page
    }

    #[test]
    fn lines_keep_role_name_and_reference() {
        let page = article_page();
        let outline = outline_of(&page);
        let rendered = outline.render();
        assert!(rendered.starts_with("@e100 RootWebArea \"Example article\"\n"), "{rendered}");
        assert!(rendered.contains("\n  @e101 navigation \"Site\"\n"), "{rendered}");
        assert!(rendered.contains("\n    @e102 link \"Home\"\n"), "{rendered}");
    }

    #[test]
    fn password_value_is_dropped_but_field_stays() {
        let outline = outline_of(&form_page());
        let rendered = outline.render();
        assert!(rendered.contains("textbox \"Password\""), "{rendered}");
        assert!(!rendered.contains("hunter2"), "{rendered}");
    }

    #[test]
    fn values_of_other_controls_are_kept() {
        let page = flat(vec![
            spec("RootWebArea", "Settings"),
            with_field(with_value(spec("combobox", "Theme"), "Dark"), FieldKind::Plain),
        ]);
        assert!(outline_of(&page).render().contains("combobox \"Theme\" = \"Dark\""));
    }

    #[test]
    fn hidden_nodes_pass_their_children_on_at_the_same_depth() {
        let mut page = vec![spec("RootWebArea", "Home")];
        let hidden = add(&mut page, 0, ignored(spec("group", "Hidden")));
        add(&mut page, hidden, spec("button", "Open"));
        let outline = outline_of(&page);
        let button = outline.entries.iter().find(|entry| entry.role == "button");
        assert_eq!(button.map(|entry| entry.depth), Some(1));
        assert!(!outline.render().contains("group"));
    }

    #[test]
    fn unnamed_wrappers_are_skipped() {
        let mut page = vec![spec("RootWebArea", "Home")];
        let wrapper = add(&mut page, 0, spec("generic", ""));
        add(&mut page, wrapper, spec("link", "Docs"));
        let outline = outline_of(&page);
        assert!(outline.entries.iter().all(|entry| entry.role != "generic"));
        assert_eq!(outline.entries.last().map(|entry| entry.depth), Some(1));
    }

    #[test]
    fn names_stay_on_one_line_and_are_escaped() {
        let page = vec![spec("RootWebArea", "Line one\n\tLine \"two\"")];
        let rendered = outline_of(&page).render();
        assert_eq!(rendered, "@e100 RootWebArea \"Line one Line \\\"two\\\"\"");
    }

    #[test]
    fn long_names_are_cut_with_an_ellipsis() {
        let page = vec![spec("RootWebArea", "x".repeat(500))];
        let outline = outline_of(&page);
        let name = &outline.entries[0].name;
        assert_eq!(name.chars().count(), TEXT_LIMIT + 1);
        assert!(name.ends_with('…'));
    }

    #[test]
    fn output_stops_at_the_character_limit() {
        let page = article_page();
        let outline =
            build(&tree(&page), &fields_of(&page), 300).expect("made-up page has a nodes list");
        assert!(outline.truncated);
        assert!(outline.render().chars().count() <= 300);
    }

    #[test]
    fn complete_outline_is_not_marked_truncated() {
        let outline = outline_of(&article_page());
        assert!(!outline.truncated);
    }

    #[test]
    fn scope_gives_the_element_and_what_is_below_it() {
        let outline = outline_of(&article_page());
        let nav = outline.entries.iter().find(|entry| entry.role == "navigation").expect("nav");
        let (entries, count) = scoped(&outline, &Scope::Element(nav.reference))
            .expect("the navigation is in the outline");
        let roles: Vec<&str> = entries.iter().map(|entry| entry.role.as_str()).collect();
        assert_eq!(roles, ["navigation", "link", "link", "link"]);
        assert_eq!(count, 1);
        let (by_role, _) = scoped(&outline, &Scope::Landmark("navigation")).expect("a navigation");
        assert_eq!(by_role.len(), 4);
        assert!(scoped(&outline, &Scope::Landmark("main")).is_none());
    }

    #[test]
    fn long_navigation_is_folded_in_a_whole_read_but_not_in_its_scope() {
        let mut page = vec![spec("RootWebArea", "Site")];
        let nav = add(&mut page, 0, spec("navigation", "Menu"));
        for index in 0..30 {
            add(&mut page, nav, spec("link", format!("Section {index}")));
        }
        add(&mut page, 0, spec("heading", "Welcome"));
        let outline = outline_of(&page);
        let reference = 100 + nav as u64;
        let whole = render_lines(&outline.entries, true);
        assert!(
            whole.contains(&format!(
                "@e{reference} navigation \"Menu\" (30 lines folded: read with scope @e{reference}"
            )),
            "{whole}"
        );
        assert!(!whole.contains("Section 7"), "{whole}");
        assert!(whole.contains("heading \"Welcome\""), "{whole}");
        let (inside, _) = scoped(&outline, &Scope::Element(reference)).expect("the navigation");
        assert!(render_lines(inside, false).contains("Section 29"));
    }

    #[test]
    fn missing_nodes_list_is_an_error() {
        let result = build(&json!({"result": []}), &HashMap::new(), LIMIT);
        assert_eq!(result, Err(OutlineError::MissingNodes));
    }

    #[test]
    fn empty_tree_gives_empty_outline() {
        let outline =
            build(&json!({"nodes": []}), &HashMap::new(), LIMIT).expect("empty list is valid");
        assert_eq!(outline, Outline::default());
    }

    #[test]
    fn child_cycle_does_not_loop() {
        let tree = json!({"nodes": [
            {"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "Loop"},
             "backendDOMNodeId": 1, "childIds": ["2"]},
            {"nodeId": "2", "role": {"value": "group"}, "name": {"value": "Back"},
             "backendDOMNodeId": 2, "childIds": ["1", "2"]},
        ]});
        let outline = build(&tree, &HashMap::new(), LIMIT).expect("cycle is still a tree");
        assert_eq!(outline.entries.len(), 2);
    }

    #[test]
    fn changes_list_new_and_changed_lines_and_removed_references() {
        let before = outline_of(&flat(vec![
            spec("RootWebArea", "Cart"),
            spec("button", "Pay"),
            spec("link", "Help"),
            spec("link", "Docs"),
        ]));
        let after = outline_of(&flat(vec![
            spec("RootWebArea", "Checkout"),
            spec("button", "Pay"),
            spec("heading", "Done"),
        ]));
        let diff = changes(&before, &after);
        let roles: Vec<&str> = diff.changed.iter().map(|entry| entry.role.as_str()).collect();
        assert_eq!(roles, ["RootWebArea", "heading"]);
        assert_eq!(diff.removed, [103]);
        assert_eq!(
            diff.render(),
            "@e100 RootWebArea \"Checkout\"\n  @e102 heading \"Done\"\nremoved @e103"
        );
    }

    #[test]
    fn a_node_that_only_moved_is_not_a_change() {
        let before = tree_from(
            r#"[
            {"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "Page"},
             "backendDOMNodeId": 1, "childIds": ["2"]},
            {"nodeId": "2", "role": {"value": "button"}, "name": {"value": "Pay"},
             "backendDOMNodeId": 2, "childIds": []}]"#,
        );
        let after = tree_from(
            r#"[
            {"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "Page"},
             "backendDOMNodeId": 1, "childIds": ["3"]},
            {"nodeId": "3", "role": {"value": "group"}, "name": {"value": "Box"},
             "backendDOMNodeId": 3, "childIds": ["2"]},
            {"nodeId": "2", "role": {"value": "button"}, "name": {"value": "Pay"},
             "backendDOMNodeId": 2, "childIds": []}]"#,
        );
        let roles: Vec<String> =
            changes(&before, &after).changed.into_iter().map(|e| e.role).collect();
        assert_eq!(roles, ["group"]);
    }

    fn tree_from(nodes: &str) -> Outline {
        let value: Value =
            serde_json::from_str(&format!("{{\"nodes\": {nodes}}}")).expect("valid JSON");
        build(&value, &HashMap::new(), LIMIT).expect("nodes list is present")
    }

    #[test]
    fn changed_value_is_a_change() {
        let before = outline_of(&flat(vec![
            spec("RootWebArea", "Page"),
            with_field(with_value(spec("combobox", "Size"), "S"), FieldKind::Plain),
        ]));
        let after = outline_of(&flat(vec![
            spec("RootWebArea", "Page"),
            with_field(with_value(spec("combobox", "Size"), "L"), FieldKind::Plain),
        ]));
        assert_eq!(changes(&before, &after).changed.len(), 1);
    }

    #[test]
    fn plain_field_value_is_shown() {
        let page = flat(vec![
            spec("RootWebArea", "Sign up"),
            with_field(with_value(spec("textbox", "Name"), "Ada"), FieldKind::Plain),
        ]);
        assert!(outline_of(&page).render().contains("textbox \"Name\" = \"Ada\""));
    }

    #[test]
    fn editable_control_without_dom_kind_hides_its_value() {
        let page = flat(vec![
            spec("RootWebArea", "Sign up"),
            with_value(spec("textbox", "Mystery"), "secret-ish"),
        ]);
        let rendered = outline_of(&page).render();
        assert!(rendered.contains("textbox \"Mystery\""), "{rendered}");
        assert!(!rendered.contains("secret-ish"), "{rendered}");
    }

    fn node_json(name: &str, attributes: &[&str]) -> Value {
        json!({"nodeName": name, "attributes": attributes})
    }

    #[test]
    fn plain_inputs_and_selects_are_plain() {
        let plain = [
            node_json("INPUT", &["type", "text"]),
            node_json("INPUT", &["type", "email", "name", "email"]),
            node_json("INPUT", &["name", "no-type-means-text"]),
            node_json("INPUT", &["type", "TEXT"]),
            node_json("INPUT", &["type", "text", "autocomplete", "name"]),
            node_json("TEXTAREA", &[]),
            node_json("SELECT", &["id", "size"]),
        ];
        for node in plain {
            assert_eq!(field_kind(&node), FieldKind::Plain, "{node}");
        }
    }

    #[test]
    fn secret_unknown_and_unlisted_fields_are_hidden() {
        let hidden = [
            node_json("INPUT", &["type", "password"]),
            node_json("INPUT", &["type", "text", "autocomplete", "one-time-code"]),
            node_json("INPUT", &["type", "text", "autocomplete", "cc-number"]),
            node_json("INPUT", &["type", "text", "autocomplete", "cc-csc"]),
            node_json("INPUT", &["type", "text", "autocomplete", "section-x cc-exp"]),
            node_json("INPUT", &["type", "text", "autocomplete", "current-password"]),
            node_json("INPUT", &["type", "weird"]),
            node_json("INPUT", &["type", "checkbox"]),
            node_json("DIV", &["contenteditable", "true", "role", "textbox"]),
        ];
        for node in hidden {
            assert_eq!(field_kind(&node), FieldKind::Hidden, "{node}");
        }
    }

    #[test]
    fn measures_outline_against_raw_tree() {
        let pages = [("article", article_page()), ("form", form_page()), ("table", table_page())];
        for (name, page) in pages {
            let raw = tree(&page).to_string().len();
            let outline = outline_of(&page);
            let rendered = outline.render().len();
            println!(
                "{name}: raw {raw} bytes, outline {rendered} bytes, {} lines, truncated {}",
                outline.entries.len(),
                outline.truncated
            );
            assert!(rendered < raw, "{name}: outline is not smaller than the raw tree");
        }
    }

    #[test]
    fn a_text_area_asking_for_a_secret_is_not_plain() {
        let secret =
            json!({"nodeName": "TEXTAREA", "attributes": ["autocomplete", "current-password"]});
        assert_eq!(field_kind(&secret), FieldKind::Hidden);
        let plain = json!({"nodeName": "TEXTAREA", "attributes": ["autocomplete", "off"]});
        assert_eq!(field_kind(&plain), FieldKind::Plain);
    }
}
