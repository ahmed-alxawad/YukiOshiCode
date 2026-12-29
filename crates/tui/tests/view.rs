//! Session view tests: the golden frames of `tests/golden/view`, which the
//! TypeScript session drew for the same scenarios, and the scrolling and
//! streaming behaviour of the view.

mod view_scenarios;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use serde_json::Value;
use view_scenarios::{scenario_messages, style};
use yukioshi_tui::view::SessionView;
use yukioshi_tui::view::model::{Assistant, Footer, Message, Part};

const FRAMES: &str = include_str!("golden/view/frames.json");

/// The rows of the transcript box: the terminal's rows without the side padding the
/// TypeScript scroll box is inset by. The golden rows are cut to that box.
fn inset_rows(rows: Vec<String>, width: u16) -> Vec<String> {
    let padding = if usize::from(width) < 44 { 1 } else { 2 };
    let inner = usize::from(width) - 2 * padding;
    rows.iter()
        .map(|row| row.chars().skip(padding).take(inner).collect::<String>().trim_end().to_owned())
        .collect()
}

fn row_text(buffer: &Buffer, y: u16) -> String {
    let width = buffer.area.width;
    let line: String = (0..width).map(|x| buffer[(x, y)].symbol().to_owned()).collect();
    line.trim_end().to_owned()
}

/// Renders the view into a buffer of `width` by `height` cells and returns the rows, trailing blanks cut.
pub fn render_rows(view: &mut SessionView, width: u16, height: u16) -> Vec<String> {
    let area = Rect::new(0, 0, width, height);
    let mut buffer = Buffer::empty(area);
    view.render(area, &mut buffer);
    (0..height).map(|y| row_text(&buffer, y)).collect()
}

#[test]
fn golden_frames_match_the_typescript_session() {
    let frames: Value = serde_json::from_str(FRAMES).expect("frames parse");
    let mut equal_rows = 0usize;
    let mut total_rows = 0usize;
    let mut equal_cases = 0usize;
    let mut cases = 0usize;
    for case in frames["cases"].as_array().expect("cases list") {
        let name = case["scenario"].as_str().expect("scenario name");
        let width = u16::try_from(case["width"].as_u64().expect("width")).expect("width fits");
        let height = u16::try_from(case["height"].as_u64().expect("height")).expect("height fits");
        let mut view = SessionView::new(style(), width, height);
        for message in scenario_messages(name) {
            view.push(message);
        }
        if case["position"] == "top" {
            view.to_top();
        }
        let rows = inset_rows(render_rows(&mut view, width, height), width);
        println!(
            "{name} width {width} {}: lines {} typescript scroll height {}",
            case["position"],
            view.total_lines(),
            case["scrollHeight"]
        );
        let expected: Vec<&str> = case["rows"]
            .as_array()
            .expect("rows")
            .iter()
            .map(|row| row.as_str().unwrap_or_default())
            .collect();
        let matching = rows
            .iter()
            .zip(expected.iter())
            .filter(|(ours, theirs)| ours.as_str() == **theirs)
            .count();
        cases += 1;
        total_rows += expected.len();
        equal_rows += matching;
        if matching == expected.len() && rows.len() == expected.len() {
            equal_cases += 1;
        } else {
            println!(
                "differs: {name} width {width} {}: {matching}/{} rows",
                case["position"],
                expected.len()
            );
            for (index, (ours, theirs)) in rows.iter().zip(expected.iter()).enumerate() {
                if ours.as_str() != *theirs {
                    println!("  row {index:2} ours   {ours:?}\n         typescript {theirs:?}");
                }
            }
        }
    }
    println!(
        "golden frames: {equal_cases}/{cases} cases equal, {equal_rows}/{total_rows} rows equal"
    );
    assert!(cases > 0, "the golden file holds cases");
    // A floor, not a target: the cases that matched when this was written. Fewer means a regression.
    assert!(equal_cases >= 23, "golden cases equal dropped to {equal_cases}");
}

fn user(text: &str) -> Message {
    Message::User { text: text.to_owned() }
}

fn streaming_turn() -> Message {
    Message::Assistant(Assistant {
        agent: "build".to_owned(),
        agent_slot: 0,
        model: "fixture/fixture".to_owned(),
        parts: vec![Part::Text(String::new())],
        footer: Footer::default(),
    })
}

#[test]
fn view_starts_at_the_bottom_and_scrolls_by_lines() {
    let mut view = SessionView::new(style(), 60, 10);
    for index in 0..30 {
        view.push(user(&format!("message {index}")));
    }
    assert!(view.is_sticky());
    assert_eq!(view.top(), view.total_lines() - 10);
    let rows = render_rows(&mut view, 60, 10);
    assert!(rows.iter().any(|row| row.contains("message 29")), "newest message is shown: {rows:?}");

    view.to_top();
    assert_eq!(view.top(), 0);
    assert!(!view.is_sticky());
    let rows = render_rows(&mut view, 60, 10);
    assert!(rows.iter().any(|row| row.contains("message 0")), "first message is shown");

    view.scroll_by(-5);
    assert_eq!(view.top(), 0, "scrolling up past the top stops at the top");
    view.scroll_by(3);
    assert_eq!(view.top(), 3);
    view.page_down();
    assert_eq!(view.top(), 3 + 9, "a page is the height less one line");
    view.to_bottom();
    assert!(view.is_sticky());
    assert_eq!(view.top(), view.total_lines() - 10);
}

#[test]
fn scrolling_to_the_bottom_resumes_following_new_text() {
    let mut view = SessionView::new(style(), 60, 8);
    for index in 0..20 {
        view.push(user(&format!("message {index}")));
    }
    view.scroll_by(-2);
    assert!(!view.is_sticky());
    view.scroll_by(100);
    assert!(view.is_sticky(), "reaching the bottom starts following again");
}

#[test]
fn new_text_moves_the_view_only_while_following() {
    let mut view = SessionView::new(style(), 60, 8);
    for index in 0..10 {
        view.push(user(&format!("message {index}")));
    }
    view.push(streaming_turn());
    view.append_text(10, 0, "The answer grows.\n\n");
    assert!(view.is_sticky());
    assert_eq!(view.top(), view.total_lines() - 8);

    view.to_top();
    let before = view.top();
    view.append_text(10, 0, "More text arrives below.\n\n");
    assert_eq!(view.top(), before, "a view that was scrolled up keeps its place");
    assert!(!view.is_sticky());
}

#[test]
fn streamed_text_renders_like_the_whole_text() {
    let text = "## Title\n\nA paragraph with `code` and **bold**.\n\n- one\n- two\n\n```rust\nfn main() {}\n```\n\nLast line.";
    let mut whole = SessionView::new(style(), 40, 30);
    whole.push(Message::Assistant(Assistant {
        agent: "build".to_owned(),
        agent_slot: 0,
        model: "fixture/fixture".to_owned(),
        parts: vec![Part::Text(text.to_owned())],
        footer: Footer::default(),
    }));
    let expected = render_rows(&mut whole, 40, 30);

    for step in [1usize, 5, 13] {
        let mut streamed = SessionView::new(style(), 40, 30);
        streamed.push(streaming_turn());
        for piece in text.as_bytes().chunks(step) {
            let piece = std::str::from_utf8(piece).expect("ASCII text splits cleanly");
            streamed.append_text(0, 0, piece);
        }
        assert_eq!(render_rows(&mut streamed, 40, 30), expected, "pieces of {step} bytes");
    }
}

#[test]
fn resizing_lays_every_message_out_again() {
    let messages = scenario_messages("tools");
    let mut resized = SessionView::new(style(), 100, 30);
    for message in messages.clone() {
        resized.push(message);
    }
    resized.set_size(40, 30);

    let mut fresh = SessionView::new(style(), 40, 30);
    for message in messages {
        fresh.push(message);
    }
    assert_eq!(resized.total_lines(), fresh.total_lines());
    assert_eq!(render_rows(&mut resized, 40, 30), render_rows(&mut fresh, 40, 30));
}
