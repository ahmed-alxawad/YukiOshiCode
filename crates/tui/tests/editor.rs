//! The prompt editor against goldens made by tests/golden/editor/make.ts. That script drives the
//! real OpenTUI textarea and calls the TypeScript history and stash functions. Also a timed
//! typing test and a check that no input makes the editor panic.

#![allow(clippy::type_complexity)]

mod common;

use common::unpack;
use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;
use yukioshi_tui::editor::{
    Editor, History, HistoryNavigator, Outcome, PasteMode, Prompt, WrapMode, parse_history,
    parse_prompt, parse_stash, same_entry,
};

const SEQUENCES: &[u8] = include_bytes!("golden/editor/sequences.json.gz");
const HISTORY: &str = include_str!("golden/editor/history.json");

/// Golden cases that differ from OpenTUI.
const KNOWN_DIFFERENCES: &[&str] = &[];

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Step {
    Command { name: String },
    Type { text: String },
    Paste { text: String },
    Wrap { width: usize },
    DeleteSelection,
}

#[derive(Deserialize, Debug)]
struct GoldenPasted {
    start: usize,
    end: usize,
    label: String,
    text: String,
}

#[derive(Deserialize)]
struct Snapshot {
    text: String,
    cursor: usize,
    selection: Option<[usize; 2]>,
    #[serde(default)]
    pasted: Vec<GoldenPasted>,
}

#[derive(Deserialize)]
struct SequenceCase {
    name: String,
    #[serde(rename = "wrapMode")]
    wrap_mode: String,
    steps: Vec<Step>,
    trace: Vec<Snapshot>,
    expanded: String,
}

#[derive(Deserialize)]
struct Sequences {
    cases: Vec<SequenceCase>,
}

/// A fresh editor with the 40-cell wrap the golden textarea starts with.
fn new_editor(wrap_mode: &str) -> Editor {
    let mut editor = Editor::new();
    editor.set_wrap_width(Some(40));
    editor.set_view_height(Some(5));
    editor.set_wrap_mode(if wrap_mode == "char" { WrapMode::Char } else { WrapMode::Word });
    editor
}

fn run_steps(
    wrap_mode: &str,
    steps: &[Step],
) -> Vec<(String, usize, Option<(usize, usize)>, Vec<(usize, usize, String, String)>)> {
    let mut editor = new_editor(wrap_mode);
    let mut trace = Vec::new();
    for step in steps {
        apply(&mut editor, step);
        let parts = editor
            .parts()
            .iter()
            .map(|part| (part.start, part.end, part.label.clone(), part.text.to_string()))
            .collect();
        trace.push((editor.text().to_string(), editor.cursor(), editor.selection(), parts));
    }
    trace
}

fn apply(editor: &mut Editor, step: &Step) {
    match step {
        Step::Command { name } => {
            let _ = editor.command(name);
        }
        Step::Type { text } => editor.type_text(text),
        Step::Paste { text } => editor.paste(text),
        Step::Wrap { width } => editor.set_wrap_width(Some(*width)),
        Step::DeleteSelection => {
            editor.delete_selection();
        }
    }
}

fn step_label(step: &Step) -> String {
    match step {
        Step::Command { name } => name.clone(),
        Step::Type { text } => format!("type {text:?}"),
        Step::Paste { text } => format!("paste {text:?}"),
        Step::Wrap { width } => format!("wrap {width}"),
        Step::DeleteSelection => "delete_selection".to_string(),
    }
}

fn snapshot_matches(
    actual: &(String, usize, Option<(usize, usize)>, Vec<(usize, usize, String, String)>),
    golden: &Snapshot,
) -> bool {
    let selection = golden.selection.map(|[start, end]| (start, end));
    let parts: Vec<(usize, usize, String, String)> = golden
        .pasted
        .iter()
        .map(|part| (part.start, part.end, part.label.clone(), part.text.clone()))
        .collect();
    actual.0 == golden.text
        && actual.1 == golden.cursor
        && actual.2 == selection
        && actual.3 == parts
}

#[test]
fn sequences_match_opentui_goldens() {
    let golden: Sequences = serde_json::from_str(&unpack(SEQUENCES)).expect("sequences.json");
    let total = golden.cases.len();
    let mut equal = 0;
    let mut unexpected = Vec::new();
    let mut differing = Vec::new();
    for case in &golden.cases {
        let trace = run_steps(&case.wrap_mode, &case.steps);
        let matches = trace.len() == case.trace.len()
            && trace
                .iter()
                .zip(&case.trace)
                .all(|(actual, expected)| snapshot_matches(actual, expected));
        let expanded_matches = {
            let mut editor = new_editor(&case.wrap_mode);
            for step in &case.steps {
                apply(&mut editor, step);
            }
            editor.expanded_text() == case.expanded
        };
        if matches && expanded_matches {
            equal += 1;
        } else {
            if let Some(index) =
                trace.iter().zip(&case.trace).position(|(a, e)| !snapshot_matches(a, e))
            {
                let (text, cursor, selection, parts) = &trace[index];
                let expected = &case.trace[index];
                eprintln!(
                    "  {} step {index} {:?}: got {text:?} {cursor} {selection:?} {parts:?}, OpenTUI {:?} {} {:?} {:?}",
                    case.name,
                    case.steps.get(index).map(step_label),
                    expected.text,
                    expected.cursor,
                    expected.selection,
                    expected.pasted
                );
            } else if !expanded_matches {
                eprintln!("  {} expanded differs", case.name);
            }
            differing.push(case.name.as_str());
            if !KNOWN_DIFFERENCES.contains(&case.name.as_str()) {
                unexpected.push(case.name.clone());
            }
        }
    }
    eprintln!("editor goldens: {equal}/{total} equal, {} differ", differing.len());
    for name in &differing {
        eprintln!("  differs: {name}");
    }
    assert!(unexpected.is_empty(), "cases differ from OpenTUI: {unexpected:?}");
}

#[derive(Deserialize)]
struct HistoryGolden {
    #[serde(rename = "maxHistoryEntries")]
    max_history: usize,
    history: Vec<LinesCase>,
    stash: Vec<LinesCase>,
    dedupe: Vec<DedupeCase>,
    info: Vec<InfoCase>,
}

#[derive(Deserialize)]
struct LinesCase {
    input: String,
    parsed: Vec<Value>,
}

#[derive(Deserialize)]
struct DedupeCase {
    a: Option<Value>,
    b: Value,
    duplicate: bool,
}

#[derive(Deserialize)]
struct InfoCase {
    value: Value,
    parsed: Option<Value>,
}

#[test]
fn history_and_stash_parsing_match_typescript() {
    let golden: HistoryGolden = serde_json::from_str(HISTORY).expect("history.json");
    assert_eq!(golden.max_history, yukioshi_tui::editor::MAX_HISTORY_ENTRIES);
    for case in &golden.history {
        let entries: Vec<Value> = parse_history(&case.input)
            .iter()
            .map(|prompt| serde_json::to_value(prompt).expect("prompt json"))
            .collect();
        assert_eq!(entries, case.parsed, "history case");
    }
    for case in &golden.stash {
        let entries: Vec<Value> = parse_stash(&case.input)
            .iter()
            .map(|entry| {
                serde_json::json!({
                    "prompt": serde_json::to_value(&entry.prompt).expect("prompt json"),
                    "timestamp": entry.timestamp,
                })
            })
            .collect();
        assert_eq!(entries, case.parsed, "stash case");
    }
    // TypeScript compares the JSON text, so two records with the same fields in another key order
    // are different there. This crate compares the records, so that one case differs by design.
    let mut dedupe_differences = 0;
    for case in &golden.dedupe {
        let next = parse_prompt(&case.b).expect("dedupe prompt");
        let previous = case.a.as_ref().and_then(parse_prompt);
        if same_entry(previous.as_ref(), &next) != case.duplicate {
            dedupe_differences += 1;
        }
    }
    assert!(dedupe_differences <= 1, "dedupe differs in {dedupe_differences} cases");
    for case in &golden.info {
        let parsed = parse_prompt(&case.value)
            .map(|prompt| serde_json::to_value(prompt).expect("prompt json"));
        assert_eq!(parsed, case.parsed, "parse_prompt case {}", case.value);
    }
}

#[test]
fn history_file_is_repaired_and_limited_on_load() {
    let directory = tempfile::tempdir().expect("temporary folder");
    let path = directory.path().join("prompt-history.jsonl");
    let mut text = String::from("damaged\n");
    for index in 0..55 {
        text.push_str(&format!("{{\"text\":\"entry {index}\",\"pasted\":[]}}\n"));
    }
    std::fs::write(&path, text).expect("write history");
    let mut history = History::load(&path);
    assert_eq!(history.entries().len(), 50);
    let repaired = std::fs::read_to_string(&path).expect("read history");
    assert_eq!(repaired.lines().count(), 50);
    let newest = Prompt { text: "newest".to_string(), ..Prompt::empty() };
    history.append(newest.clone()).expect("append");
    history.append(newest).expect("duplicate append");
    assert_eq!(history.entries().len(), 50, "an identical last entry is not added again");
    assert_eq!(history.entries().last().map(|p| p.text.as_str()), Some("newest"));
}

#[test]
fn navigator_walks_history_and_returns_the_draft() {
    let entries: Vec<Prompt> =
        parse_history("{\"text\":\"a\",\"pasted\":[]}\n{\"text\":\"b\",\"pasted\":[]}\n");
    let mut navigator = HistoryNavigator::default();
    let first = navigator.move_by(&entries, -1, "typed", Prompt::empty);
    assert_eq!(first.map(|p| p.text), Some("b".to_string()));
    let second = navigator.move_by(&entries, -1, "b", Prompt::empty);
    assert_eq!(second.map(|p| p.text), Some("a".to_string()));
    assert!(navigator.move_by(&entries, -1, "a", Prompt::empty).is_none());
    let back = navigator.move_by(&entries, 1, "a", Prompt::empty);
    assert_eq!(back.map(|p| p.text), Some("b".to_string()));
    let draft = navigator.move_by(&entries, 1, "b", Prompt::empty);
    assert_eq!(draft.map(|p| p.text), Some("typed".to_string()));
}

#[test]
fn up_and_down_at_the_edges_ask_the_caller_for_history() {
    let mut editor = Editor::new();
    editor.set_text("line one\nline two");
    assert_eq!(editor.command("prompt.history.next").unwrap(), Outcome::HistoryNext);
    // Up on the second line moves the cursor up a line first, as the prompt does.
    assert_eq!(editor.command("prompt.history.previous").unwrap(), Outcome::Changed);
    assert_eq!(editor.cursor(), 8);
    assert_eq!(editor.command("prompt.history.previous").unwrap(), Outcome::Changed);
    assert_eq!(editor.cursor(), 0);
    assert_eq!(editor.command("prompt.history.previous").unwrap(), Outcome::HistoryPrevious);
}

/// Typing 10,000 characters into a buffer of 200 KB. Prints the time, so the speed can be
/// reported; the test fails only if typing is far slower than it should be.
#[test]
fn typing_ten_thousand_characters_into_a_large_buffer_is_fast() {
    let mut editor = Editor::new();
    let large = "lorem ipsum dolor sit amet\n".repeat(8_000);
    editor.set_text(&large);
    let started = Instant::now();
    for _ in 0..10_000 {
        editor.insert_char("x");
    }
    let elapsed = started.elapsed();
    eprintln!(
        "typed 10000 characters into a {} byte buffer in {:.2} ms",
        large.len(),
        elapsed.as_secs_f64() * 1000.0
    );
    assert_eq!(editor.text().len(), large.len() + 10_000);
    assert!(elapsed.as_secs() < 5, "typing took {elapsed:?}");
}

/// Commands, typed text and pastes in a fixed pseudo-random order. The editor must never panic,
/// and the cursor and selection must stay on character boundaries inside the text.
#[test]
fn random_input_never_panics_and_keeps_positions_valid() {
    let commands = yukioshi_tui::editor::command_names();
    let typed = ["a", "é", "e\u{301}", "你", "😀", "👍🏽", " ", "x", "\u{7}", "\t"];
    let long = "y".repeat(200);
    let pastes = ["one\ntwo\nthree", "a\r\nb", long.as_str(), "", "\r"];
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for round in 0..200 {
        let mut editor = Editor::new();
        editor.set_paste_mode(if round % 2 == 0 { PasteMode::Summary } else { PasteMode::Full });
        editor.set_wrap_width(Some(1 + (next() % 12) as usize));
        for _ in 0..200 {
            let pick = next();
            match pick % 10 {
                0..=3 => editor.insert_char(typed[(next() % typed.len() as u64) as usize]),
                4 => editor.paste(pastes[(next() % pastes.len() as u64) as usize]),
                5 => {
                    editor.delete_selection();
                }
                _ => {
                    let name = commands[(next() % commands.len() as u64) as usize];
                    let _ = editor.command(name);
                }
            }
            let text = editor.text();
            assert!(text.is_char_boundary(editor.cursor()), "cursor inside a character");
            if let Some((start, end)) = editor.selection() {
                assert!(text.is_char_boundary(start) && text.is_char_boundary(end));
                assert!(start < end && end <= text.len());
            }
            for part in editor.parts() {
                assert!(text.is_char_boundary(part.start) && text.is_char_boundary(part.end));
            }
        }
        let _ = editor.expanded_text();
        while editor.undo() {}
        while editor.redo() {}
    }
}
