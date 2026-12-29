//! Splits a file into chunks of about 1000 characters, preferring declaration boundaries.
//!
//! Sizes count UTF-16 code units, as JavaScript string lengths do, so that the same source gives the same cuts as the
//! TypeScript package. Files with a grammar are split at syntax-tree declarations; other files use line patterns.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::{Node, Parser};

use crate::error::{Error, Result};
use crate::grammars::{GrammarSpec, grammar_for_path};
use crate::languages::language_for;
use crate::paths::{JS_SPACE, is_js_blank, posix_extname};
use crate::types::Chunk;

const TARGET_CHARS: usize = 1000;
/// Tolerance of 15 percent over the target, so a split can land on a good boundary.
const MAX_CHARS: usize = 1150;
const MIN_CHUNK_CHARS: usize = 50;
/// A split must leave at least this much for the next chunk.
const MIN_NEXT_CHARS: usize = 200;

/// One physical line, or one piece of a line too long to fit.
struct Unit {
    text: String,
    /// Length in UTF-16 code units.
    size: usize,
    line: usize,
    ends_line: bool,
    /// Quality of a split before this unit: 2 declaration, 1 after a blank line, 0 otherwise.
    rank: u8,
}

/// Half-open range of units.
#[derive(Clone, Copy)]
struct Range {
    from: usize,
    to: usize,
}

/// Prefix sums of unit sizes, including the newline after each line that ends.
struct Sizes(Vec<usize>);

impl Sizes {
    fn new(units: &[Unit]) -> Self {
        let mut prefix = Vec::with_capacity(units.len() + 1);
        prefix.push(0);
        for unit in units {
            let last = prefix[prefix.len() - 1];
            prefix.push(last + unit.size + usize::from(unit.ends_line));
        }
        Self(prefix)
    }

    /// Size of units[from..to), including newlines.
    fn span(&self, from: usize, to: usize) -> usize {
        self.0[to] - self.0[from]
    }

    fn of(&self, range: Range) -> usize {
        self.span(range.from, range.to)
    }
}

enum Family {
    Markdown,
    Python,
    Code,
    Plain,
}

/// The line patterns for files without a grammar. They are built from JavaScript's `\s`, and `\b` is ASCII-only, as in JavaScript.
static MARKDOWN_RE: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^#{{1,6}}{JS_SPACE}")).ok());
static PYTHON_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(r"^(?:@|async{JS_SPACE}+def(?-u:\b)|def(?-u:\b)|class(?-u:\b))")).ok()
});
static CODE_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(&format!(
        r"^(?:export(?-u:\b)|(?:pub(?:\([^)]*\))?|public|private|protected|static|abstract|async|final){JS_SPACE}+)*(?:function|class|interface|type|struct|enum|trait|impl|fn|func|def|module|namespace|object)(?-u:\b)"
    ))
    .ok()
});

/// Tells whether a line starts a declaration: from the syntax tree, or from a line pattern.
enum Declarations {
    Rows(HashSet<usize>),
    Pattern(Option<&'static Regex>),
}

impl Declarations {
    fn starts_declaration(&self, row: usize, line: &str) -> bool {
        match self {
            Self::Rows(rows) => rows.contains(&row),
            Self::Pattern(Some(pattern)) => pattern.is_match(line),
            Self::Pattern(None) => false,
        }
    }
}

/// Splits a file into chunks. Returns an error only when a grammar exists but cannot be loaded, rather than guessing.
/// Chunks many files on several cores. The result has one entry per input, in the same order; the first error in
/// that order is returned, as a sequential loop would return it.
pub fn chunk_many(files: &[(&str, &str)]) -> Result<Vec<Vec<Chunk>>> {
    crate::parallel::map_in_order(files, |(rel_path, text)| chunk_file(rel_path, text))
        .into_iter()
        .collect()
}

pub fn chunk_file(rel_path: &str, text: &str) -> Result<Vec<Chunk>> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let declarations = declarations_for(rel_path, text)?;
    let units = build_units(text, &declarations);
    let sizes = Sizes::new(&units);
    let ranges = merge_small_ranges(plan_ranges(&units, &sizes), &sizes);
    Ok(ranges
        .into_iter()
        .map(|range| render_chunk(rel_path, &units, range))
        .filter(|chunk| !is_js_blank(&chunk.text))
        .collect())
}

fn declarations_for(rel_path: &str, text: &str) -> Result<Declarations> {
    if let Some(grammar) = grammar_for_path(rel_path)
        && let Some(language) = language_for(grammar.name)
    {
        return Ok(Declarations::Rows(declaration_rows(grammar, &language, text)?));
    }
    Ok(Declarations::Pattern(family_pattern(family_for(rel_path))))
}

fn family_for(rel_path: &str) -> Family {
    match posix_extname(rel_path).to_lowercase().as_str() {
        ".md" | ".markdown" | ".mdx" => Family::Markdown,
        ".py" => Family::Python,
        ".txt" | ".json" | ".yaml" | ".yml" | ".ini" | ".xml" | ".gradle" => Family::Plain,
        _ => Family::Code,
    }
}

fn family_pattern(family: Family) -> Option<&'static Regex> {
    match family {
        Family::Markdown => MARKDOWN_RE.as_ref(),
        Family::Python => PYTHON_RE.as_ref(),
        Family::Code => CODE_RE.as_ref(),
        Family::Plain => None,
    }
}

/// The 0-based rows where a declaration node starts. Syntax errors are accepted: the parser still reads the rest.
fn declaration_rows(
    grammar: &GrammarSpec,
    language: &tree_sitter::Language,
    text: &str,
) -> Result<HashSet<usize>> {
    let mut parser = Parser::new();
    parser.set_language(language).map_err(|_| Error::Grammar(grammar.name))?;
    let tree = parser.parse(text, None).ok_or(Error::NoTree(grammar.name))?;
    let mut rows = HashSet::new();
    collect_rows(tree.root_node(), grammar, text.as_bytes(), &mut rows);
    Ok(rows)
}

/// Visits every node, not only the top level, so methods inside a large class are split points too.
fn collect_rows(root: Node<'_>, grammar: &GrammarSpec, source: &[u8], rows: &mut HashSet<usize>) {
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if is_declaration(node, grammar, source) {
            rows.insert(node.start_position().row);
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return;
            }
        }
    }
}

fn is_declaration(node: Node<'_>, grammar: &GrammarSpec, source: &[u8]) -> bool {
    if grammar.name == "vue" && is_template_element(node, source) {
        return true;
    }
    if !grammar.declarations.contains(&node.kind()) {
        return false;
    }
    let Some(keywords) = grammar.call_keywords else {
        return true;
    };
    node.child(0).is_some_and(|callee| {
        callee.kind() == "identifier"
            && callee.utf8_text(source).is_ok_and(|name| keywords.contains(&name))
    })
}

/// A `<template>` element at any depth. The TypeScript Vue grammar counts nested templates as declarations too.
fn is_template_element(node: Node<'_>, source: &[u8]) -> bool {
    if node.kind() != "element" {
        return false;
    }
    let Some(start) = node.child(0).filter(|child| child.kind() == "start_tag") else {
        return false;
    };
    let mut cursor = start.walk();
    start.children(&mut cursor).any(|child| {
        child.kind() == "tag_name"
            && child.utf8_text(source).is_ok_and(|name| name.eq_ignore_ascii_case("template"))
    })
}

/// One piece of a line: at most TARGET_CHARS units, never splitting a surrogate pair.
struct Piece {
    text: String,
    last: bool,
}

fn split_long_line(line: &str) -> Vec<Piece> {
    let units: Vec<u16> = line.encode_utf16().collect();
    let mut pieces = Vec::new();
    let mut start = 0;
    loop {
        let mut end = (start + TARGET_CHARS).min(units.len());
        if end < units.len() && is_high_surrogate(units[end - 1]) {
            end -= 1;
        }
        pieces.push(Piece {
            text: String::from_utf16_lossy(&units[start..end]),
            last: end == units.len(),
        });
        start = end;
        if start >= units.len() {
            return pieces;
        }
    }
}

fn is_high_surrogate(code: u16) -> bool {
    (0xd800..=0xdbff).contains(&code)
}

fn build_units(text: &str, declarations: &Declarations) -> Vec<Unit> {
    let mut lines: Vec<&str> = text.split('\n').collect();
    // A trailing newline must not create an extra, empty line.
    if lines.len() > 1 && lines.last() == Some(&"") {
        lines.pop();
    }
    let mut units = Vec::new();
    let mut previous = "";
    for (index, line) in lines.iter().enumerate() {
        let rank = boundary_rank(index, line, previous, declarations);
        for (piece_index, piece) in split_long_line(line).into_iter().enumerate() {
            units.push(Unit {
                size: piece.text.encode_utf16().count(),
                text: piece.text,
                line: index + 1,
                ends_line: piece.last,
                // Only the first piece of a line can start at a line boundary.
                rank: if piece_index == 0 { rank } else { 0 },
            });
        }
        previous = line;
    }
    units
}

fn boundary_rank(row: usize, line: &str, previous: &str, declarations: &Declarations) -> u8 {
    if declarations.starts_declaration(row, line) {
        2
    } else if is_js_blank(previous) && !is_js_blank(line) {
        1
    } else {
        0
    }
}

/// Greedy packing: each cut takes the best boundary inside the current chunk.
fn plan_ranges(units: &[Unit], sizes: &Sizes) -> Vec<Range> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for i in 0..units.len() {
        while start < i && sizes.span(start, i + 1) > TARGET_CHARS {
            let cut = best_cut(units, sizes, start, i);
            ranges.push(Range { from: start, to: cut });
            start = cut;
        }
    }
    if start < units.len() {
        ranges.push(Range { from: start, to: units.len() });
    }
    ranges
}

/// Picks a cut in (start, i]: the highest rank first, then the latest position.
fn best_cut(units: &[Unit], sizes: &Sizes, start: usize, i: usize) -> usize {
    let mut best = i;
    for cut in start + 1..=i {
        if sizes.span(start, cut) > MAX_CHARS {
            break;
        }
        let leaves_enough = cut == i || sizes.span(cut, i + 1) >= MIN_NEXT_CHARS;
        if leaves_enough && units[cut].rank >= units[best].rank {
            best = cut;
        }
    }
    best
}

/// Merges a chunk under the minimum into its neighbour when the result still fits.
fn merge_small_ranges(ranges: Vec<Range>, sizes: &Sizes) -> Vec<Range> {
    let mut merged: Vec<Range> = Vec::new();
    for range in ranges {
        let small = sizes.of(range) < MIN_CHUNK_CHARS
            || merged.last().is_some_and(|last| sizes.of(*last) < MIN_CHUNK_CHARS);
        if let Some(last) = merged.last_mut()
            && small
            && sizes.span(last.from, range.to) <= MAX_CHARS
        {
            last.to = range.to;
        } else {
            merged.push(range);
        }
    }
    merged
}

fn render_chunk(rel_path: &str, units: &[Unit], range: Range) -> Chunk {
    let mut text = String::new();
    for (offset, unit) in units[range.from..range.to].iter().enumerate() {
        text.push_str(&unit.text);
        if unit.ends_line && range.from + offset + 1 < range.to {
            text.push('\n');
        }
    }
    Chunk {
        path: rel_path.to_string(),
        start_line: units[range.from].line,
        end_line: units[range.to - 1].line,
        text,
    }
}
