//! Appending, removing and attaching against goldens made by tests/golden/editor/make.ts.

use serde::Deserialize;
use serde_json::{Value, json};
use yukioshi_tui::editor::{
    Composer, Draft, Drafts, Editor, Prompt, append_prompt, attachment_label, deduplicate_images,
    keep_unmentioned, normalize_prompt_content, prompt_offset_index, remove_prompt,
};

const COMPOSE: &str = include_str!("golden/editor/compose.json");

#[derive(Deserialize)]
struct Join {
    first: Prompt,
    second: Prompt,
    joined: Prompt,
}

#[derive(Deserialize)]
struct Removal {
    current: Prompt,
    removed: Prompt,
    at: usize,
    result: Prompt,
}

#[derive(Deserialize)]
struct Golden {
    joins: Vec<Join>,
    removals: Vec<Removal>,
    offsets: Vec<Value>,
    labels: Vec<Value>,
    images: Value,
    keep: Value,
    contents: Vec<Value>,
}

fn golden() -> Golden {
    serde_json::from_str(COMPOSE).expect("compose.json")
}

fn list(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

#[test]
fn joins_and_removals_match_typescript() {
    let golden = golden();
    for case in &golden.joins {
        assert_eq!(append_prompt(&case.first, &case.second), case.joined);
    }
    for case in &golden.removals {
        let result = remove_prompt(&case.current, &case.removed, case.at);
        assert_eq!(result, case.result, "{:?} at {}", case.current.text, case.at);
    }
    println!("compose goldens: {} joins, {} removals", golden.joins.len(), golden.removals.len());
}

#[test]
fn offsets_and_attachments_match_typescript() {
    let golden = golden();
    for case in &golden.offsets {
        let text = case["text"].as_str().expect("text");
        let offset = usize::try_from(case["offset"].as_u64().expect("offset")).expect("fits");
        assert_eq!(
            prompt_offset_index(text, offset) as u64,
            case["index"].as_u64().expect("index")
        );
    }
    for case in &golden.labels {
        let label = attachment_label(&list(&case["files"]), &case["file"]);
        assert_eq!(label.as_deref(), case["label"].as_str(), "{}", case["file"]);
    }
    assert_eq!(deduplicate_images(&list(&golden.images["files"])), list(&golden.images["kept"]));
    let files = list(&golden.keep["files"]);
    let kept = keep_unmentioned(Some(&files), list(&golden.keep["mentioned"]));
    assert_eq!(kept, list(&golden.keep["result"]));
    for case in &golden.contents {
        let value = case["value"].as_str().expect("value");
        assert_eq!(Some(normalize_prompt_content(value)), case["result"].as_str());
    }
}

struct Box_(Prompt);

impl Composer for Box_ {
    fn current(&self) -> Prompt {
        self.0.clone()
    }
    fn set(&mut self, prompt: Prompt) {
        self.0 = prompt;
    }
}

fn prompt(text: &str) -> Prompt {
    Prompt { text: text.to_owned(), ..Prompt::empty() }
}

#[test]
fn a_restored_prompt_goes_to_the_draft_and_can_be_taken_back() {
    let mut drafts = Drafts::default();
    drafts.save(Some("s"), Draft { prompt: prompt("typed"), cursor: Some(2) });
    drafts.append("s", prompt("undone"), None, true);
    let draft = drafts.take(Some("s")).expect("draft");
    assert_eq!(draft.prompt.text, "typed\n\nundone");
    assert!(drafts.take(Some("s")).is_none(), "a draft is taken once");
    drafts.save(Some("s"), draft);
    drafts.clear_restored("s", None);
    assert_eq!(drafts.take(Some("s")).expect("draft").prompt.text, "typed");

    let mut mounted = Box_(prompt(""));
    drafts.append("s", prompt("one"), Some(&mut mounted), true);
    mounted.0.text.push_str(" and more");
    drafts.clear_restored("s", Some(&mut mounted));
    assert_eq!(mounted.0.text, " and more");
}

#[test]
fn an_attached_image_is_one_chip_that_backspace_removes() {
    let mut editor = Editor::new();
    assert!(editor.attach(json!({ "uri": "data:image/png;base64,AA" })));
    assert_eq!(editor.text(), "[Image 1] ");
    assert_eq!(editor.files()[0]["mention"], json!({ "text": "[Image 1]", "start": 0, "end": 9 }));
    assert!(Prompt::from_editor(&editor, None).pasted.is_empty());
    assert_eq!(editor.expanded_text(), "[Image 1] ");
    editor.command("input.backspace").expect("command");
    editor.command("input.backspace").expect("command");
    assert_eq!(editor.text(), "");
    assert!(editor.files().is_empty());
}
