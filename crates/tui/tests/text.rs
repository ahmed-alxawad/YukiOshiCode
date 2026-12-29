//! Text layout tests: width, wrapping, markdown, highlighting, diffs and streaming.
//! The golden files under `tests/golden/text` come from Bun and OpenTUI (see `make.ts`).

use serde_json::Value;
use yukioshi_tui::width::{grapheme_width, string_width};

fn golden(name: &str) -> Value {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/text").join(name);
    let text = std::fs::read_to_string(&path).expect("golden file exists");
    serde_json::from_str(&text).expect("golden file is JSON")
}

#[test]
fn width_matches_bun_string_width_on_golden_cases() {
    let cases = golden("width.json");
    let cases = cases.as_array().expect("array");
    let mut equal = 0;
    let mut differences = Vec::new();
    for case in cases {
        let input = case["input"].as_str().expect("input");
        let expected = case["width"].as_u64().expect("width") as usize;
        let actual = string_width(input);
        if actual == expected {
            equal += 1;
        } else {
            differences.push(format!("{input:?}: bun {expected}, rust {actual}"));
        }
    }
    println!("width golden: {equal}/{} equal", cases.len());
    assert!(differences.is_empty(), "differences:\n{}", differences.join("\n"));
}

#[test]
fn ascii_and_control_characters() {
    assert_eq!(string_width("hello"), 5);
    assert_eq!(string_width(""), 0);
    assert_eq!(string_width("a\u{7}b"), 2);
    assert_eq!(string_width("\u{1b}[31mred\u{1b}[0m"), 3);
    assert_eq!(string_width("\u{1b}]8;;https://example.test\u{7}x\u{1b}]8;;\u{7}"), 1);
}

#[test]
fn wide_and_combined_graphemes() {
    assert_eq!(grapheme_width("\u{4e2d}"), 2);
    assert_eq!(grapheme_width("e\u{301}"), 1);
    assert_eq!(grapheme_width("\u{1F600}"), 2);
    assert_eq!(grapheme_width("\u{1F1EF}\u{1F1F5}"), 2);
    assert_eq!(string_width("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"), 2);
}

mod wrap {
    use super::golden;
    use ratatui::text::Span;
    use yukioshi_tui::text::wrap::wrap_spans;

    fn frame_lines(text: &str, width: usize) -> Vec<String> {
        let lines = wrap_spans(&[Span::raw(text)], width);
        lines
            .iter()
            .map(|line| line.spans.iter().map(|span| span.content.as_ref()).collect::<String>())
            .collect()
    }

    #[test]
    fn wrap_matches_opentui_word_wrap_on_golden_cases() {
        let cases = golden("wrap.json");
        let cases = cases.as_array().expect("array");
        let mut equal = 0;
        let mut differences = Vec::new();
        for case in cases {
            let text = case["text"].as_str().expect("text");
            let width = case["width"].as_u64().expect("width") as usize;
            let expected: Vec<String> = case["lines"]
                .as_array()
                .expect("lines")
                .iter()
                .map(|line| line.as_str().expect("line").to_owned())
                .collect();
            let actual: Vec<String> = frame_lines(text, width)
                .into_iter()
                .map(|line| line.trim_end().to_owned())
                .collect();
            if actual == expected {
                equal += 1;
            } else {
                differences.push(format!(
                    "{text:?} at {width}:\n  opentui {expected:?}\n  rust    {actual:?}"
                ));
            }
        }
        println!("wrap golden: {equal}/{} equal", cases.len());
        // OpenTUI draws a two-cell glyph in a one-cell column as an empty cell. Ratatui
        // cannot draw such a glyph there either, so those cases are the known difference.
        let unexplained: Vec<&String> =
            differences.iter().filter(|d| !d.contains("at 1:")).collect();
        assert!(
            unexplained.is_empty(),
            "unexplained differences:\n{}",
            unexplained.iter().map(|d| d.as_str()).collect::<Vec<_>>().join("\n")
        );
        assert_eq!(differences.len(), 3, "known wide-glyph differences");
    }
}

mod markdown_golden {
    use super::golden;
    use yukioshi_tui::text::markdown::{MarkdownPalette, render};

    fn frame(content: &str, width: usize) -> Vec<String> {
        render(content, width, &MarkdownPalette::default())
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn markdown_matches_opentui_markdown_frames_on_golden_cases() {
        let cases = golden("markdown.json");
        let cases = cases.as_array().expect("array");
        let mut equal = 0;
        let mut differences = Vec::new();
        for case in cases {
            let content = case["content"].as_str().expect("content");
            let width = case["width"].as_u64().expect("width") as usize;
            let expected: Vec<String> = case["lines"]
                .as_array()
                .expect("lines")
                .iter()
                .map(|line| line.as_str().expect("line").to_owned())
                .collect();
            let actual = frame(content, width);
            if actual == expected {
                equal += 1;
            } else {
                differences.push(format!(
                    "{content:?} at {width}:\n  opentui {expected:?}\n  rust    {actual:?}"
                ));
            }
        }
        println!("markdown golden: {equal}/{} equal", cases.len());
        for difference in &differences {
            println!("{difference}");
        }
        assert!(differences.is_empty(), "{equal}/{} equal", cases.len());
    }
}

mod stream {
    use std::time::Instant;

    use yukioshi_tui::text::markdown::MarkdownPalette;
    use yukioshi_tui::text::stream::{MarkdownStream, render_document};

    const SAMPLE: &str = "# Title\n\nFirst paragraph with *emphasis* and a [link](https://example.test).\n\n\
- one\n- two\n  - nested\n\n> quoted text\n> more quote\n\n```rust\nfn main() {\n\n    let x = 1;\n}\n```\n\n\
| a | b |\n| - | - |\n| 1 | 2 |\n\n---\n\nLast paragraph.\n";

    fn palette() -> MarkdownPalette {
        MarkdownPalette::default()
    }

    #[test]
    fn streamed_pieces_equal_the_one_shot_render_at_every_split() {
        let expected = render_document(SAMPLE, 30, &palette());
        let split_points: Vec<usize> =
            (0..=SAMPLE.len()).filter(|&at| SAMPLE.is_char_boundary(at)).collect();
        for &first in &split_points {
            let mut stream = MarkdownStream::new(30, palette());
            stream.push(&SAMPLE[..first]);
            stream.push(&SAMPLE[first..]);
            stream.finish();
            assert_eq!(stream.lines(), expected, "split at {first}");
        }
    }

    #[test]
    fn streamed_one_byte_at_a_time_equals_the_one_shot_render() {
        let expected = render_document(SAMPLE, 24, &palette());
        let mut stream = MarkdownStream::new(24, palette());
        for character in SAMPLE.chars() {
            let mut buffer = [0u8; 4];
            stream.push(character.encode_utf8(&mut buffer));
        }
        stream.finish();
        assert_eq!(stream.lines(), expected);
    }

    #[test]
    fn finished_blocks_are_parsed_once() {
        let blocks: String =
            (0..400).map(|index| format!("Paragraph {index} with some words in it.\n\n")).collect();
        let mut stream = MarkdownStream::new(40, palette());
        for piece in blocks.as_bytes().chunks(16) {
            stream.push(std::str::from_utf8(piece).unwrap_or(""));
            let _ = stream.tail_lines();
        }
        stream.finish();
        let _ = stream.tail_lines();
        // Re-parsing the whole text on every piece would cost about
        // pieces * text / 2 bytes, here roughly 7 MB. The tail is small, so
        // the count stays a small multiple of the text.
        assert!(
            stream.parsed_bytes() < 8 * blocks.len(),
            "parsed {} bytes for {} bytes of text",
            stream.parsed_bytes(),
            blocks.len()
        );
    }

    #[test]
    fn about_100_kilobytes_in_small_pieces_is_fast() {
        let text: String = (0..2200)
            .map(|index| format!("Line {index} of a streamed answer with words.\n\n"))
            .collect();
        let started = Instant::now();
        let mut stream = MarkdownStream::new(80, palette());
        let mut frames = 0;
        for piece in text.as_bytes().chunks(32) {
            stream.push(std::str::from_utf8(piece).unwrap_or(""));
            if frames % 16 == 0 {
                let _ = stream.tail_lines();
            }
            frames += 1;
        }
        stream.finish();
        let total = stream.lines().len();
        let elapsed = started.elapsed();
        println!(
            "streamed {} bytes in {} pieces: {:?}, {} lines, {} bytes parsed",
            text.len(),
            frames,
            elapsed,
            total,
            stream.parsed_bytes()
        );
        assert!(text.len() > 90_000);
        assert!(elapsed.as_secs() < 20, "took {elapsed:?}");
    }
}

mod highlight_and_diff {
    use yukioshi_tui::text::diff::{
        DiffPalette, parse_unified, render_unified, split_added_patch, split_patch_hunks,
    };
    use yukioshi_tui::text::highlight::{filetype_for, highlight_code, incomplete_queries};
    use yukioshi_tui::theme::CodeColors;

    #[test]
    fn known_languages_highlight_and_keep_the_text() {
        let code = "fn main() {\n    let x = 1; // note\n}\n";
        let lines = highlight_code("rust", code, &CodeColors::default()).expect("rust is known");
        let text: Vec<String> = lines
            .iter()
            .map(|line| line.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert_eq!(text, vec!["fn main() {", "    let x = 1; // note", "}", ""]);
        assert_eq!(filetype_for("ts"), "typescript");
        assert_eq!(filetype_for(".zshrc title=x"), "bash");
        assert!(highlight_code("ts", "const a = 1", &CodeColors::default()).is_some());
        assert!(highlight_code("no-such-language", "x", &CodeColors::default()).is_none());
    }

    #[test]
    fn queries_fit_their_grammars_up_to_the_known_patterns() {
        // The TypeScript app loads other releases of these four grammars.
        let known = [("csharp", 3), ("fsharp", 2), ("kotlin", 34), ("scala", 1)];
        assert_eq!(incomplete_queries(), known.map(|(name, count)| (name, Some(count))));
    }

    #[test]
    fn splits_a_new_file_patch_into_numbered_chunks() {
        let patch = "diff --git a/new.txt b/new.txt\nnew file mode 100644\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,5 @@\n+one\n+++value beginning with plus signs\n+three\n+four\n+five";
        let chunks = split_added_patch(patch, 2).expect("splits");
        assert_eq!(chunks.iter().map(|c| c.rows).collect::<Vec<_>>(), vec![2, 2, 1]);
        assert!(chunks[1].patch.contains("@@ -0,0 +3,2 @@"));
        assert!(chunks[2].patch.contains("@@ -0,0 +5,1 @@"));
        assert!(chunks.iter().all(|c| c.patch.starts_with("diff --git a/new.txt b/new.txt")));
        let all: Vec<&str> = chunks.iter().flat_map(|c| c.lines.iter().copied()).collect();
        assert_eq!(
            all,
            vec!["+one", "+++value beginning with plus signs", "+three", "+four", "+five"]
        );
    }

    #[test]
    fn keeps_the_no_newline_marker_on_the_last_chunk_only() {
        let patch = "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,3 @@\n+one\n+two\n+three\n\\ No newline at end of file\n";
        let chunks = split_added_patch(patch, 2).expect("splits");
        assert_eq!(chunks.len(), 2);
        assert!(!chunks[0].patch.contains("No newline"));
        assert!(chunks[1].patch.ends_with("+three\n\\ No newline at end of file"));
    }

    #[test]
    fn does_not_split_partial_or_mixed_patches() {
        assert!(split_added_patch("@@ -1 +1 @@\n-before\n+after", 2).is_none());
        assert!(split_added_patch("@@ -0,0 +1,3 @@\n+one\n+two", 2).is_none());
        assert!(split_added_patch("@@ -0,0 +1,2 @@\n+one\n two", 2).is_none());
    }

    #[test]
    fn splits_hunks_and_counts_rows() {
        let patch = "--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n a\n-b\n-c\n+B\n+C\n+D\n@@ -10 +10 @@ fn x()\n-y\n+z\n";
        let hunks = split_patch_hunks(patch);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].header, Some("@@ -1,3 +1,3 @@"));
        assert_eq!(hunks[0].rows, 1 + 3);
        assert_eq!(hunks[1].header, Some("@@ -10 +10 @@ fn x()"));
        assert_eq!(hunks[1].rows, 1);
        assert!(hunks[1].patch.starts_with("--- a/f\n+++ b/f\n@@ -10 +10 @@"));
    }

    #[test]
    fn unified_lines_carry_numbers_and_signs() {
        let patch = "@@ -4,3 +4,3 @@\n keep\n-old line\n+new line\n more\n";
        let parsed = parse_unified(patch);
        let numbers: Vec<(Option<usize>, Option<usize>)> =
            parsed.iter().map(|l| (l.old_number, l.new_number)).collect();
        assert_eq!(
            numbers,
            vec![
                (None, None),
                (Some(4), Some(4)),
                (Some(5), None),
                (None, Some(5)),
                (Some(6), Some(6))
            ]
        );
        let lines = render_unified(patch, 30, &DiffPalette::default());
        assert_eq!(lines.len(), 5);
        let text: String = lines[2].spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.starts_with(" 5 -old line"), "{text:?}");
        assert_eq!(text.chars().count(), 30);
    }
}
