//! Outlines of trees recorded from a real Chromium (Brave, headless) on local test pages.
//! The fixtures keep only the fields that the outline reads.

use std::collections::HashMap;

use serde_json::Value;
use yukioshi_agent_browser::outline::{self, FieldKind, Outline};

const LIMIT: usize = 20_000;

fn fixture(name: &str) -> Value {
    let path = format!("{}/tests/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).expect("fixture is readable");
    serde_json::from_str(&text).expect("fixture is JSON")
}

/// Reads the DOM kind of every input from the `describe` part of a fixture.
fn fields(fixture: &Value) -> HashMap<u64, FieldKind> {
    let Some(describe) = fixture.get("describe").and_then(Value::as_object) else {
        return HashMap::new();
    };
    describe
        .iter()
        .filter_map(|(id, node)| Some((id.parse().ok()?, outline::field_kind(node))))
        .collect()
}

fn outline_of(name: &str) -> Outline {
    let tree = fixture(name);
    outline::build(&tree, &fields(&tree), LIMIT).expect("fixture has a nodes list")
}

#[test]
fn article_outline_has_headings_text_and_links() {
    let rendered = outline_of("article").render();
    println!("--- article\n{rendered}");
    assert!(rendered.contains("heading \"Lake notes\""), "{rendered}");
    assert!(rendered.contains("link \"Read more\""), "{rendered}");
    assert!(rendered.contains("image \"A boat at the dock\""), "{rendered}");
}

#[test]
fn form_shows_plain_values_and_hides_secrets() {
    let rendered = outline_of("form").render();
    println!("--- form\n{rendered}");
    assert!(rendered.contains("combobox \"Size\" = \"Large\""), "{rendered}");
    assert!(rendered.contains("textbox \"Message\" = \"Hello\""), "{rendered}");
    assert!(rendered.contains("textbox \"Password\""), "{rendered}");
    assert!(rendered.contains("textbox \"Code\""), "{rendered}");
    assert!(rendered.contains("textbox \"Card number\""), "{rendered}");
    assert!(rendered.contains("textbox \"Security code\""), "{rendered}");
    assert!(rendered.contains("textbox \"Other\""), "{rendered}");
    assert!(!rendered.contains("= \"Draft text\""), "{rendered}");
}

#[test]
fn filled_form_shows_only_the_plain_value_as_a_change() {
    let before = outline_of("form");
    let after = outline_of("form-after-fill");
    let rendered = after.render();
    println!("--- form-after-fill\n{rendered}");
    for secret in ["hunter2", "123456", "4111111111111111", "\"123\"", "\"x\""] {
        assert!(!rendered.contains(secret), "{secret} leaked:\n{rendered}");
    }
    let diff = outline::changes(&before, &after);
    println!("--- changes\n{}", diff.render());
    assert_eq!(diff.changed.len(), 1, "{}", diff.render());
    assert!(diff.render().contains("textbox \"Name\" = \"Ada\""));
    assert!(diff.removed.is_empty());
}

#[test]
fn shadow_dom_field_is_listed_with_its_value() {
    let rendered = outline_of("shadow").render();
    println!("--- shadow\n{rendered}");
    assert!(rendered.contains("textbox \"Shadow field\" = \"inside\""), "{rendered}");
    assert!(rendered.contains("button \"Inside button\""), "{rendered}");
}

#[test]
fn table_outline_lists_rows_and_cells() {
    let rendered = outline_of("table").render();
    println!("--- table\n{rendered}");
    assert!(rendered.contains("table"), "{rendered}");
    assert!(rendered.contains("\"Region 3\""), "{rendered}");
}

#[test]
fn iframe_content_is_a_separate_tree() {
    let main = outline_of("iframe").render();
    let child = outline_of("iframe-child").render();
    println!("--- iframe main\n{main}\n--- iframe child\n{child}");
    assert!(!main.contains("Search inside"), "{main}");
    assert!(child.contains("searchbox \"Search inside\" = \"lake\""), "{child}");
}
