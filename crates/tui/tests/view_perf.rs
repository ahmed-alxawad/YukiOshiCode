//! Speed of the session view with 5,000 mixed messages: the first layout,
//! frames while scrolling, and frames while text streams into the last message.
//! The budget is asserted in release builds only.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use yukioshi_tui::view::model::{Assistant, Footer, Message, Part, Status, Tool, ToolKind};
use yukioshi_tui::view::{SessionView, ViewStyle};

const MESSAGES: usize = 5_000;
const WIDTH: u16 = 120;
const HEIGHT: u16 = 40;
const BUDGET: Duration = Duration::from_millis(8);

fn style() -> ViewStyle {
    let registry = yukioshi_tui::theme::ThemeRegistry::new().expect("built-in themes parse");
    let selection =
        registry.load("yukioshi", yukioshi_tui::theme::Mode::Dark, false).expect("yukioshi loads");
    ViewStyle::from_theme(&selection.theme)
}

const MARKDOWN: &str = "## Parser notes\n\nThe parser reads **tokens** one at a time and keeps `state` in a small struct. \
It stops at the first error and reports the position.\n\n- first item with a [link](https://example.test)\n- second item\n\n\
```rust\nfn parse(token: &str) -> Result<Node, Error> {\n    let trimmed = token.trim();\n    Ok(Node::new(trimmed))\n}\n```\n";

/// A deterministic mix of messages: user prompts, markdown answers, code,
/// shell and edit tools, and reasoning.
fn mixed_messages(count: usize) -> Vec<Message> {
    (0..count).map(mixed_message).collect()
}

fn mixed_message(index: usize) -> Message {
    if index.is_multiple_of(5) {
        return Message::User {
            text: format!("Question {index}: please check the parser and the tests."),
        };
    }
    let mut parts = Vec::new();
    if index % 5 == 1 {
        parts.push(Part::Reasoning(format!("Checking case {index} before the answer.")));
    }
    parts.push(Part::Text(MARKDOWN.repeat(1 + index % 3)));
    parts.push(Part::Tool(Tool {
        status: Status::Completed,
        kind: ToolKind::Shell {
            command: format!("cargo test -p parser -- case_{index}"),
            workdir: Some(".".to_owned()),
            output: "running 1 test\ntest case ... ok\ntest result: ok. 1 passed".to_owned(),
        },
    }));
    parts.push(Part::Tool(Tool {
        status: Status::Completed,
        kind: ToolKind::Edit {
            path: format!("src/case_{index}.rs"),
            patch: Some(format!(
                "--- a/src/case_{index}.rs\n+++ b/src/case_{index}.rs\n@@ -1,2 +1,3 @@\n fn a() {{}}\n-fn b() {{}}\n+fn b() -> u8 {{ 1 }}\n+fn c() {{}}\n"
            )),
        },
    }));
    parts.push(Part::Tool(Tool {
        status: Status::Completed,
        kind: ToolKind::Grep {
            pattern: "parse_token".to_owned(),
            path: Some("src".to_owned()),
            matches: Some(3),
        },
    }));
    Message::Assistant(Assistant {
        agent: "build".to_owned(),
        agent_slot: 0,
        model: "fixture/fixture".to_owned(),
        parts,
        footer: Footer { duration_ms: Some(1_200), error: None, interrupted: false },
    })
}

fn frame(view: &mut SessionView) -> Duration {
    let area = Rect::new(0, 0, WIDTH, HEIGHT);
    let mut buffer = Buffer::empty(area);
    let start = Instant::now();
    view.render(area, &mut buffer);
    let elapsed = start.elapsed();
    std::hint::black_box(&buffer);
    elapsed
}

fn report(label: &str, times: &[Duration]) -> Duration {
    let worst = times.iter().copied().max().unwrap_or_default();
    let total: Duration = times.iter().sum();
    let average = total / u32::try_from(times.len().max(1)).unwrap_or(1);
    println!("{label}: {} frames, worst {:?}, average {:?}", times.len(), worst, average);
    worst
}

const FIRST_FRAME_BUDGET: Duration = Duration::from_millis(50);
/// The layout work between two frames while estimates are corrected.
const REFINE_SLICE: Duration = Duration::from_millis(4);

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn opening_a_long_session_shows_a_frame_and_refines_without_a_jump() {
    let messages = mixed_messages(MESSAGES);
    let style = style();
    let start = Instant::now();
    let mut view = SessionView::new(style, WIDTH, HEIGHT);
    for message in messages {
        view.push(message);
    }
    frame(&mut view);
    let first_frame = start.elapsed();
    let estimated = view.total_lines();

    // Scrolled up, so that the corrections above and below would show as a jump.
    for _ in 0..30 {
        view.page_up();
    }
    let area = Rect::new(0, 0, WIDTH, HEIGHT);
    let mut before = Buffer::empty(area);
    view.render(area, &mut before);
    let mut times = Vec::new();
    let mut more = true;
    while more {
        let step = Instant::now();
        more = view.refine(REFINE_SLICE);
        let mut after = Buffer::empty(area);
        view.render(area, &mut after);
        times.push(step.elapsed());
        assert_eq!(after, before, "a correction moved the text on screen");
    }
    println!(
        "open {MESSAGES} messages: first frame {first_frame:?}; {estimated} lines estimated, {} exact",
        view.total_lines()
    );
    let worst = report("refine slice + frame", &times);
    assert!(first_frame < FIRST_FRAME_BUDGET, "first frame {first_frame:?}");
    assert!(worst < BUDGET, "worst frame while refining {worst:?}");
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn scrolling_frames_stay_within_budget() {
    let messages = mixed_messages(MESSAGES);
    let mut view = SessionView::new(style(), WIDTH, HEIGHT);
    for message in messages {
        view.push(message);
    }
    // Cold: every frame lays out the messages that come into view.
    view.to_top();
    let mut times = Vec::new();
    for _ in 0..2_000 {
        view.scroll_by(7);
        times.push(frame(&mut view));
    }
    for _ in 0..200 {
        view.page_up();
        times.push(frame(&mut view));
    }
    let worst = report("scroll frames", &times);
    assert!(worst < BUDGET, "worst scroll frame {worst:?} is over {BUDGET:?}");
}

#[test]
#[cfg_attr(debug_assertions, ignore)]
fn streaming_frames_stay_within_budget() {
    let mut view = SessionView::new(style(), WIDTH, HEIGHT);
    for message in mixed_messages(MESSAGES) {
        view.push(message);
    }
    let index = MESSAGES;
    view.push(Message::Assistant(Assistant {
        agent: "build".to_owned(),
        agent_slot: 0,
        model: "fixture/fixture".to_owned(),
        parts: vec![Part::Text(String::new())],
        footer: Footer::default(),
    }));
    let piece = "A streamed paragraph with `code` and **bold** text.\n\n";
    let mut times = Vec::new();
    for count in 0..2_000usize {
        let start = Instant::now();
        view.append_text(index, 0, piece);
        let _ = frame(&mut view);
        let elapsed = start.elapsed();
        if count.is_multiple_of(4) {
            times.push(elapsed);
        }
    }
    let worst = report("streaming frames (append + frame, every 4th piece)", &times);
    assert!(worst < BUDGET, "worst streaming frame {worst:?} is over {BUDGET:?}");
}

/// For attribution only: what one markdown render of a message's text costs, so the
/// first-layout time can be read against the text module.
#[test]
#[cfg_attr(debug_assertions, ignore)]
fn markdown_render_reference() {
    let palette = style().markdown;
    let text = MARKDOWN.repeat(2);
    let start = Instant::now();
    let runs = 1_000;
    for _ in 0..runs {
        std::hint::black_box(yukioshi_tui::text::markdown::render(&text, 100, &palette));
    }
    println!(
        "reference: markdown render of {} bytes: {:?} per call",
        text.len(),
        start.elapsed() / runs
    );
}
