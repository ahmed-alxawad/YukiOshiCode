//! Port of packages/code-search/test/chunk.test.ts. Grammars without a Rust grammar (vue, rescript, tlaplus, systemrdl)
//! still run here, through the line-pattern fallback; the golden tests show where that differs from TypeScript.

use yukioshi_search::chunk::chunk_file;
use yukioshi_search::grammars::{GRAMMARS, grammar_for_path};
use yukioshi_search::scan::DEFAULT_EXTENSIONS;
use yukioshi_search::types::Chunk;

const MAX_CHARS: usize = 1150;

fn function_block(index: usize) -> String {
    format!(
        "export function handler{index}() {{\n  return {index} * 2 // padding padding padding padding\n}}\n"
    )
}

fn join_text(chunks: &[Chunk]) -> String {
    chunks.iter().map(|c| c.text.as_str()).collect()
}

#[test]
fn returns_no_chunks_for_an_empty_file() {
    assert!(chunk_file("a.ts", "").expect("chunk").is_empty());
}

#[test]
fn keeps_a_small_file_as_one_chunk_with_one_based_inclusive_lines() {
    let chunks = chunk_file("a.ts", "const a = 1\nconst b = 2\n").expect("chunk");
    assert_eq!(
        chunks,
        vec![Chunk {
            path: "a.ts".into(),
            start_line: 1,
            end_line: 2,
            text: "const a = 1\nconst b = 2".into()
        }]
    );
}

#[test]
fn never_produces_a_chunk_over_the_tolerance_and_covers_every_line() {
    let text: String = (0..80).map(function_block).collect::<Vec<_>>().join("\n");
    let chunks = chunk_file("a.ts", &text).expect("chunk");
    assert!(chunks.len() > 1);
    for chunk in &chunks {
        assert!(chunk.text.encode_utf16().count() <= MAX_CHARS);
    }
    assert_eq!(chunks[0].start_line, 1);
    let last_line = text.trim_end_matches('\n').split('\n').count();
    assert_eq!(chunks[chunks.len() - 1].end_line, last_line);
}

#[test]
fn prefers_to_start_chunks_at_top_level_declarations() {
    let text: String = (0..40).map(function_block).collect::<Vec<_>>().join("\n");
    let lines: Vec<&str> = text.split('\n').collect();
    for chunk in chunk_file("a.ts", &text).expect("chunk").iter().skip(1) {
        assert!(lines[chunk.start_line - 1].starts_with("export function"));
    }
}

#[test]
fn splits_markdown_before_headings() {
    let section = |i: usize| format!("# Section {i}\n\n{}\n", "Some body text. ".repeat(30));
    let text: String = (0..6).map(section).collect();
    let chunks = chunk_file("notes.md", &text).expect("chunk");
    assert!(chunks.len() > 1);
    for chunk in chunks.iter().skip(1) {
        assert!(chunk.text.starts_with("# Section"));
    }
}

#[test]
fn cuts_a_single_very_long_line_into_pieces_without_losing_text() {
    let line = "x".repeat(5000);
    let chunks = chunk_file("data.txt", &line).expect("chunk");
    for chunk in &chunks {
        assert!(chunk.text.encode_utf16().count() <= MAX_CHARS);
        assert_eq!((chunk.start_line, chunk.end_line), (1, 1));
    }
    assert_eq!(join_text(&chunks), line);
}

#[test]
fn does_not_split_a_surrogate_pair_in_a_long_line() {
    let line = format!("{}{}", "a".repeat(999), "\u{1F600}".repeat(10));
    assert_eq!(join_text(&chunk_file("data.txt", &line).expect("chunk")), line);
}

#[test]
fn merges_fragments_under_fifty_characters_into_a_neighbour() {
    let text = format!("{}\n{}\n{}", function_block(0), "y".repeat(40), function_block(1));
    for chunk in chunk_file("a.ts", &text).expect("chunk") {
        assert!(chunk.text.encode_utf16().count() >= 50);
    }
}

#[test]
fn drops_chunks_that_are_only_whitespace() {
    assert!(chunk_file("a.txt", "   \n\n   \n").expect("chunk").is_empty());
}

const SAMPLES: &[(&str, &str, &str)] = &[
    ("javascript", ".js", "function f() { return 1 }\n"),
    ("typescript", ".ts", "interface A { x: number }\n"),
    ("tsx", ".tsx", "const x = <div>hi</div>\n"),
    ("python", ".py", "def f():\n    return 1\n"),
    ("go", ".go", "package main\n\nfunc f() int { return 1 }\n"),
    ("rust", ".rs", "fn f() -> i32 { 1 }\n"),
    ("java", ".java", "class A { int f() { return 1; } }\n"),
    ("c", ".c", "int f(void) { return 1; }\n"),
    ("cpp", ".cpp", "int f() { return 1; }\n"),
    ("c_sharp", ".cs", "class A { int F() { return 1; } }\n"),
    ("ruby", ".rb", "class A\n  def f\n    1\n  end\nend\n"),
    ("php", ".php", "<?php\nfunction f() { return 1; }\n"),
    ("swift", ".swift", "func f() -> Int {\n    return 1\n}\n"),
    ("kotlin", ".kt", "fun f(): Int = 1\n"),
    ("scala", ".scala", "object A {\n  def f: Int = 1\n}\n"),
    ("dart", ".dart", "class A {\n  int f() => 1;\n}\n"),
    ("elixir", ".ex", "defmodule A do\n  def f(x), do: x\nend\n"),
    ("ocaml", ".ml", "let f x = x + 1\n"),
    ("zig", ".zig", "pub fn f() u8 {\n    return 1;\n}\n"),
    ("solidity", ".sol", "pragma solidity ^0.8.0;\ncontract A {\n    uint256 public x;\n}\n"),
    ("objc", ".m", "@interface A : NSObject\n- (int)f;\n@end\n"),
    (
        "vue",
        ".vue",
        "<template>\n  <div>hi</div>\n</template>\n<script>\nexport default {}\n</script>\n",
    ),
    ("html", ".html", "<html><body><p>hi</p></body></html>\n"),
    ("css", ".css", "a { color: red; }\n"),
    ("toml", ".toml", "[a]\nb = 1\n"),
    ("bash", ".sh", "f() {\n  echo hi\n}\n"),
    ("elisp", ".el", "(defun f (x) x)\n"),
    ("rescript", ".res", "let f = x => x + 1\n"),
    ("tlaplus", ".tla", "---- MODULE A ----\nEXTENDS Naturals\nFoo == 1\n====\n"),
    ("systemrdl", ".rdl", "reg my_reg {\n  field { sw=rw; } f[7:0];\n};\n"),
];

fn repeat_sample(sample: &str) -> String {
    let (header, body) = match sample.strip_prefix("<?php\n") {
        Some(rest) => ("<?php\n", rest),
        None => ("", sample),
    };
    let copies = 2000usize.div_ceil(body.len());
    format!("{header}{}", vec![body; copies].join("\n"))
}

#[test]
fn has_a_sample_for_every_grammar_name() {
    let mut have: Vec<&str> = SAMPLES.iter().map(|(name, _, _)| *name).collect();
    let mut want: Vec<&str> = GRAMMARS.iter().map(|grammar| grammar.name).collect();
    have.sort_unstable();
    want.sort_unstable();
    assert_eq!(have, want);
}

#[test]
fn loads_and_splits_a_sample_for_every_grammar() {
    for (name, extension, sample) in SAMPLES {
        let text = repeat_sample(sample);
        let chunks = chunk_file(&format!("sample{extension}"), &text).expect("chunk");
        assert!(chunks.len() > 1, "{name} did not split");
        assert!(join_text_with_newlines(&chunks).contains(sample.trim()), "{name} lost text");
    }
}

fn join_text_with_newlines(chunks: &[Chunk]) -> String {
    chunks.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n")
}

#[test]
fn maps_every_default_extension_that_has_a_grammar() {
    let without_grammar = [".md", ".hs", ".lua"];
    for ext in DEFAULT_EXTENSIONS {
        if without_grammar.contains(ext) {
            continue;
        }
        assert!(grammar_for_path(&format!("file{ext}")).is_some(), "no grammar for {ext}");
    }
}

#[test]
fn still_splits_a_file_with_a_syntax_error() {
    let chunks = chunk_file("broken.ts", "function (((\n").expect("chunk");
    assert!(join_text(&chunks).contains("function ((("));
}

#[test]
fn splits_a_large_class_at_its_methods() {
    let methods: String = (0..30)
        .map(|i| format!("  method{i}() {{\n    return {i} // padding padding padding\n  }}\n"))
        .collect::<Vec<_>>()
        .join("\n");
    let text = format!("export class Big {{\n{methods}}}\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let chunks = chunk_file("big.ts", &text).expect("chunk");
    assert!(chunks.len() > 1);
    for chunk in chunks.iter().skip(1) {
        assert!(lines[chunk.start_line - 1].trim().starts_with("method"));
    }
}
