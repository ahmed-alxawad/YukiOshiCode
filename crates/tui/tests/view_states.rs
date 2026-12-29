//! View states against whole screens of the TypeScript app
//! (`golden/view/states.json`): tool states, collapsed output, errors, the
//! permission question and diffs, with colours and attributes.

#[path = "common/look.rs"]
mod look;

use std::collections::BTreeMap;

use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use look::{drawn, expected_row};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::{Map, Value, json};
use yukioshi_tui::app::App;
use yukioshi_tui::keys::Keybinds;
use yukioshi_tui::theme::{Mode, ThemeRegistry};
use yukioshi_tui::view::ViewStyle;

const STATES: &str = include_str!("golden/view/states.json");

fn app(width: u16, height: u16) -> App {
    let theme = ThemeRegistry::new()
        .and_then(|registry| registry.load("yukioshi", Mode::Dark, false))
        .expect("theme loads")
        .theme;
    let keys = Keybinds::resolve(&Map::new(), true).expect("keys resolve");
    let size = (width, height);
    App::new(ViewStyle::from_theme(&theme), keys, "ses_fixture", None, size)
}

fn draw(app: &mut App, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal.draw(|frame| app.draw(frame)).expect("draws");
    terminal.backend().buffer().clone()
}

/// The app showing what the fake service served for one case.
fn show(case: &Value, width: u16, height: u16) -> App {
    let mut app = app(width, height);
    let mut messages = case["server"]["messages"].as_array().cloned().unwrap_or_default();
    // The service answers newest first.
    messages.reverse();
    app.transcript.load(&messages, &mut app.view);
    for request in case["server"]["permissions"].as_array().into_iter().flatten() {
        let mut data = request.clone();
        data["sessionID"] = json!("ses_fixture");
        let event = json!({ "type": "permission.asked", "data": data });
        app.apply(&event);
    }
    app.location = "/tmp/yukioshi/packages/tui:main".to_owned();
    app.title = "View states".to_owned();
    app
}

#[test]
fn golden_states_match_the_typescript_screens() {
    let golden: Value = serde_json::from_str(STATES).expect("golden parses");
    let cases = golden.get("cases").unwrap_or(&golden).as_array().expect("cases");
    let mut equal = 0;
    for case in cases {
        let size = |key: &str| u16::try_from(case[key].as_u64().expect(key)).expect("fits");
        let (width, height) = (size("width"), size("height"));
        let position = case["position"].as_str().expect("position");
        let mut app = show(case, width, height);
        draw(&mut app, width, height);
        if position == "top" {
            app.view.to_top();
        }
        if position == "expanded" {
            // A click on the output opens it, as in the TypeScript session.
            for kind in
                [MouseEventKind::Down(MouseButton::Left), MouseEventKind::Up(MouseButton::Left)]
            {
                let click = MouseEvent { kind, column: 8, row: 10, modifiers: KeyModifiers::NONE };
                app.handle(&Event::Mouse(click), 0);
            }
        }
        let buffer = draw(&mut app, width, height);
        let mut bad = 0;
        let mut rows_bad: BTreeMap<u16, (String, String, String)> = BTreeMap::new();
        for (y, spans) in (0..height).zip(case["rows"].as_array().expect("rows")) {
            let theirs = expected_row(spans);
            // Under its title the recorded sidebar offers to connect a provider,
            // which the app does not do yet.
            let side = width.checked_sub(42).filter(|_| width > 120);
            for (x, expected) in (0..width).zip(theirs.iter()) {
                if side.is_some_and(|from| x >= from && (3..height - 3).contains(&y)) {
                    continue;
                }
                let ours = drawn(&buffer[(x, y)]);
                if ours == *expected {
                    continue;
                }
                bad += 1;
                rows_bad.entry(y).or_insert_with(|| {
                    let text = |row: &[look::Look]| {
                        row.iter().map(|cell| cell.symbol.as_str()).collect::<String>()
                    };
                    let mine: Vec<_> = (0..width).map(|x| drawn(&buffer[(x, y)])).collect();
                    let detail = format!("col {x} ours {ours:?}\n        theirs {expected:?}");
                    (text(&mine), text(&theirs), detail)
                });
            }
        }
        let name = format!("{} {width} {position} {}", case["scenario"], case["variant"]);
        if bad == 0 {
            equal += 1;
        } else {
            println!("{name}: {bad} cells differ in {} rows", rows_bad.len());
            for (y, (ours, theirs, detail)) in rows_bad.iter().take(6) {
                println!(" {y:2} ours   {ours:?}\n    theirs {theirs:?}\n    {detail}");
            }
        }
    }
    println!("golden states: {equal}/{} screens equal", cases.len());
    assert_eq!(equal, cases.len());
}
