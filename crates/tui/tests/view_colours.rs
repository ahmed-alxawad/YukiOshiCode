//! Colour and attribute tests of the session view: every visible cell is
//! compared with what the TypeScript session drew (`golden/view/colors.json`).

#[path = "common/look.rs"]
mod look;
mod view_scenarios;

use std::collections::BTreeMap;

use look::{drawn, expected_row};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::Value;
use view_scenarios::{message_of, scenario_messages, style};
use yukioshi_tui::view::SessionView;

const COLOURS: &str = include_str!("golden/view/colors.json");

#[test]
fn golden_colours_match_the_typescript_session() {
    let golden: Value = serde_json::from_str(COLOURS).expect("golden parses");
    let mut wrong = 0usize;
    let mut total = 0usize;
    for case in golden["cases"].as_array().expect("cases") {
        let name = case["scenario"].as_str().expect("scenario");
        let width = u16::try_from(case["width"].as_u64().expect("width")).expect("fits");
        let height = u16::try_from(case["height"].as_u64().expect("height")).expect("fits");
        let messages = match case["messages"].as_array() {
            Some(entries) => entries.iter().map(message_of).collect(),
            None => scenario_messages(name),
        };
        let mut view = SessionView::new(style(), width, height);
        for message in messages {
            view.push(message);
        }
        if case["position"] == "top" {
            view.to_top();
        }
        let area = Rect::new(0, 0, width, height);
        let mut buffer = Buffer::empty(area);
        view.render(area, &mut buffer);
        let padding = if width < 44 { 1 } else { 2 };
        let mut kinds: BTreeMap<String, (usize, String)> = BTreeMap::new();
        let mut bad = 0usize;
        for (y, spans) in (0..height).zip(case["rows"].as_array().expect("rows")) {
            for (x, theirs) in (padding..width - padding).zip(expected_row(spans)) {
                let ours = drawn(&buffer[(x, y)]);
                total += 1;
                if ours == theirs {
                    continue;
                }
                bad += 1;
                let what = format!(
                    "ours {:?} {:?} / typescript {:?} {:?}",
                    ours.text, ours.background, theirs.text, theirs.background
                );
                let example = format!("row {y} col {x} {:?}/{:?}", ours.symbol, theirs.symbol);
                kinds.entry(what).or_insert((0, example)).0 += 1;
            }
        }
        if bad > 0 {
            println!("{name} width {width} {}: {bad} cells differ", case["position"]);
            for (what, (count, example)) in &kinds {
                println!("  {count:4} x {what} (first at {example})");
            }
        }
        wrong += bad;
    }
    println!("golden colours: {wrong} of {total} cells differ");
    assert_eq!(wrong, 0);
}
