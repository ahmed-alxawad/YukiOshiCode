//! Code highlighting with tree-sitter, the way OpenTUI draws a `<code>` block:
//! the same queries, and the captures over one piece of text merged into one
//! style from the theme's syntax rules.

use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::OnceLock;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, StreamingIterator, Tree};

use crate::text::grammars::{GRAMMARS, Grammar};
use crate::text::markdown::style;
use crate::theme::{CodeColors, SyntaxRule, code_rules};

/// The file type a fence's info string stands for.
pub fn filetype_for(info: &str) -> String {
    let token = info.split_whitespace().next().unwrap_or_default();
    let token = token.to_lowercase();
    if let Some(known) = basename_filetype(&token) {
        return known.to_owned();
    }
    let token = token.strip_prefix('.').unwrap_or(&token);
    let base = token.rsplit(['/', '\\']).next().unwrap_or(token);
    if let Some(known) = basename_filetype(base) {
        return known.to_owned();
    }
    let extension = base.rsplit_once('.').map_or(token, |(_, extension)| extension);
    extension_filetype(extension).unwrap_or(token).to_owned()
}

fn basename_filetype(name: &str) -> Option<&'static str> {
    Some(match name {
        ".bash_aliases" | ".bash_logout" | ".bash_profile" | ".bashrc" | ".kshrc" | ".profile"
        | ".zlogin" | ".zlogout" | ".zprofile" | ".zshenv" | ".zshrc" => "bash",
        ".vimrc" | "gvimrc" => "vim",
        "appfile" | "berksfile" | "brewfile" | "cheffile" | "fastfile" | "gemfile"
        | "guardfile" | "podfile" | "rakefile" | "thorfile" | "vagrantfile" => "ruby",
        "containerfile" | "dockerfile" => "dockerfile",
        "gnumakefile" | "makefile" => "make",
        _ => return None,
    })
}

/// Only the extensions that differ from the name of their file type.
fn extension_filetype(extension: &str) -> Option<&'static str> {
    Some(match extension {
        "cjs" | "js" | "mjs" => "javascript",
        "jsx" => "javascriptreact",
        "cts" | "mts" | "ts" => "typescript",
        "ctsx" | "mtsx" | "tsx" => "typescriptreact",
        "cc" | "cxx" | "hpp" | "hxx" | "h++" | "hh" | "c++" => "cpp",
        "h" => "c",
        "cs" => "csharp",
        "clj" | "cljs" | "cljc" | "edn" => "clojure",
        "gemspec" | "rake" | "rb" | "ru" => "ruby",
        "hs" => "haskell",
        "htm" => "html",
        "jl" => "julia",
        "ksh" | "sh" | "zsh" => "bash",
        "kt" | "kts" => "kotlin",
        "md" | "mdown" | "mkd" => "markdown",
        "ml" | "mli" => "ocaml",
        "patch" => "diff",
        "py" | "pyi" => "python",
        "rs" => "rust",
        "sc" => "scala",
        "yml" => "yaml",
        "zon" => "zig",
        "exs" | "ex" => "elixir",
        "fs" | "fsx" | "fsscript" | "fsi" => "fsharp",
        _ => return None,
    })
}

struct Loaded {
    language: Language,
    query: Query,
}

/// The grammar of a file type with its compiled query. Compiling takes a
/// while, so it is done once, when the file type is first shown.
fn loaded(filetype: &str) -> Option<&'static Loaded> {
    static LOADED: [OnceLock<Option<Loaded>>; GRAMMARS.len()] =
        [const { OnceLock::new() }; GRAMMARS.len()];
    let name = match filetype {
        "javascriptreact" => "javascript",
        "udiff" => "diff",
        other => other,
    };
    let at = GRAMMARS.iter().position(|grammar| grammar.name == name)?;
    LOADED.get(at)?.get_or_init(|| load(GRAMMARS.get(at)?).ok()).as_ref()
}

fn load(grammar: &Grammar) -> Result<Loaded, tree_sitter::QueryError> {
    let language = Language::new(grammar.language);
    let (query, _) = compile(&language, grammar.query)?;
    Ok(Loaded { language, query })
}

/// Compiles a query. Some were written for another release of their grammar
/// than the one linked here; the patterns that do not fit are left out, one at
/// a time, and counted.
fn compile(language: &Language, source: &str) -> Result<(Query, usize), tree_sitter::QueryError> {
    let mut source = translate_lua_match(source);
    let mut dropped = 0;
    loop {
        let error = match Query::new(language, &source) {
            Ok(query) => return Ok((query, dropped)),
            Err(error) => error,
        };
        let starts = pattern_starts(&source);
        let from = starts.iter().rev().find(|&&start| start <= error.offset);
        let Some(&from) = from else { return Err(error) };
        let to = starts.iter().find(|&&start| start > error.offset);
        source.replace_range(from..to.copied().unwrap_or(source.len()), "");
        dropped += 1;
    }
}

/// OpenTUI turns the simple `#lua-match?` predicates of a query into
/// `#match?` before it compiles it; other Lua patterns stay and filter nothing.
fn translate_lua_match(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    let mut rest = query;
    while let Some(found) = rest.find("lua-match?") {
        let (before, after) = rest.split_at(found);
        out.push_str(before);
        out.push_str("lua-match?");
        rest = &after["lua-match?".len()..];
        let Some(open) = rest.find('"') else { continue };
        let Some((capture, tail)) = rest.split_at_checked(open) else { continue };
        let Some(end) = tail.get(1..).and_then(|tail| tail.find('"')) else { continue };
        let Some(pattern) = tail.get(1..=end) else { continue };
        let capture_only = capture.trim().starts_with('@') && !capture.trim().contains(' ');
        if capture_only && is_simple_lua(pattern) && out.ends_with("lua-match?") {
            out.truncate(out.len() - "lua-match?".len());
            let regex = pattern.replace("%d", "0-9").replace('.', "(?s:.)");
            out.push_str(&format!("match?{capture}\"{regex}\""));
            rest = &tail[end + 2..];
        }
    }
    out.push_str(rest);
    out
}

/// Whether a Lua pattern means the same as a regular expression: plain
/// characters and classes, each repeated at will, and the two anchors.
fn is_simple_lua(pattern: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_/!:#.".contains(c);
    let inside = |c: char| c.is_ascii_alphanumeric() || "_*-".contains(c);
    let body = pattern.strip_prefix('^').unwrap_or(pattern);
    let mut rest = body.strip_suffix('$').unwrap_or(body);
    while let Some(first) = rest.chars().next() {
        if first == '[' {
            let Some(close) = rest.find(']') else { return false };
            let class = &rest[1..close];
            let class = class.strip_prefix('^').unwrap_or(class).replace("%d", "0");
            if class.is_empty() || !class.chars().all(inside) {
                return false;
            }
            rest = &rest[close + 1..];
        } else if plain(first) {
            rest = &rest[1..];
        } else {
            return false;
        }
        rest = rest.strip_prefix(['*', '+']).unwrap_or(rest);
    }
    true
}

/// Where each top-level pattern of a query begins.
fn pattern_starts(source: &str) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut depth = 0_usize;
    let (mut quoted, mut escaped, mut comment) = (false, false, false);
    for (at, byte) in source.bytes().enumerate() {
        if comment {
            comment = byte != b'\n';
        } else if quoted {
            quoted = escaped || byte != b'"';
            escaped = !escaped && byte == b'\\';
        } else {
            if depth == 0 && matches!(byte, b'(' | b'[' | b'"') {
                starts.push(at);
            }
            match byte {
                b'"' => quoted = true,
                b';' => comment = true,
                b'(' | b'[' => depth += 1,
                b')' | b']' => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    starts
}

/// The file types whose query did not fit whole, with the number of patterns
/// left out. `None` means the file type has no highlighting at all.
pub fn incomplete_queries() -> Vec<(&'static str, Option<usize>)> {
    GRAMMARS
        .iter()
        .filter_map(|grammar| {
            let language = Language::new(grammar.language);
            let dropped = compile(&language, grammar.query).ok().map(|(_, dropped)| dropped);
            (dropped != Some(0)).then_some((grammar.name, dropped))
        })
        .collect()
}

/// One capture of the query over a range of bytes.
#[derive(Clone, Copy)]
struct Capture {
    start: usize,
    end: usize,
    name: &'static str,
    injected: bool,
}

fn parse(loaded: &Loaded, code: &str) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(&loaded.language).ok()?;
    parser.parse(code, None)
}

fn captures(
    loaded: &'static Loaded,
    root: Node<'_>,
    code: &str,
    offset: usize,
    injected: bool,
    out: &mut Vec<Capture>,
) {
    let names = loaded.query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut found = cursor.captures(&loaded.query, root, code.as_bytes());
    while let Some((matched, index)) = found.next() {
        let Some(capture) = matched.captures().get(*index) else { continue };
        let Some(name) = names.get(capture.index as usize) else { continue };
        let range = capture.node.byte_range();
        if !range.is_empty() {
            let (start, end) = (range.start + offset, range.end + offset);
            out.push(Capture { start, end, name, injected });
        }
    }
}

/// Markdown highlights its inline text and its fenced blocks with their own
/// grammars. Returns the ranges that were handed on.
fn inject(root: Node<'_>, code: &str, out: &mut Vec<Capture>) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut nodes = vec![root];
    while let Some(node) = nodes.pop() {
        let language = match node.kind() {
            "inline" | "pipe_table_cell" => Some("markdown_inline".to_owned()),
            "code_fence_content" => fence_language(node, code),
            _ => None,
        };
        let range = node.byte_range();
        if let (Some(language), Some(text)) = (language, code.get(range.clone()))
            && let Some(loaded) = loaded(&language)
            && let Some(tree) = parse(loaded, text)
        {
            captures(loaded, tree.root_node(), text, range.start, true, out);
            ranges.push(range);
        }
        let mut cursor = node.walk();
        nodes.extend(node.children(&mut cursor));
    }
    ranges
}

fn fence_language(content: Node<'_>, code: &str) -> Option<String> {
    let block = content.parent()?;
    let mut cursor = block.walk();
    let info = block.children(&mut cursor).find(|child| child.kind() == "info_string")?;
    let mut cursor = info.walk();
    let language = info.children(&mut cursor).find(|child| child.kind() == "language")?;
    code.get(language.byte_range()).map(filetype_for)
}

/// The rules of a theme, found by scope name.
struct Styles(HashMap<&'static str, SyntaxRule>, Style);

impl Styles {
    fn new(colors: &CodeColors) -> Self {
        let mut map = HashMap::new();
        for rule in code_rules(colors) {
            for scope in rule.scope {
                map.insert(*scope, rule.clone());
            }
        }
        Self(map, style(colors.text))
    }

    fn rule(&self, name: &str) -> Option<&SyntaxRule> {
        let base = || self.0.get(name.split('.').next().unwrap_or(name));
        self.0.get(name).or_else(base)
    }

    /// Merges the captures over one piece of text: general names first,
    /// detailed names over them.
    fn merged(&self, active: &[&Capture]) -> Style {
        let mut ordered = active.to_vec();
        // The sort is stable, so equally detailed names keep their order.
        ordered.sort_by_key(|capture| capture.name.split('.').count());
        let mut merged = None;
        for capture in ordered {
            let Some(rule) = self.rule(capture.name) else { continue };
            let base: Style = merged.unwrap_or_default();
            merged = Some(base.patch(rule_style(rule)));
        }
        merged.unwrap_or(self.1)
    }
}

fn rule_style(rule: &SyntaxRule) -> Style {
    let mut modifiers = Modifier::empty();
    modifiers.set(Modifier::BOLD, rule.bold);
    modifiers.set(Modifier::ITALIC, rule.italic);
    modifiers.set(Modifier::UNDERLINED, rule.underline);
    let mut result = style(rule.foreground).add_modifier(modifiers);
    if let Some(background) = rule.background {
        result.bg = style(background).fg;
    }
    result
}

/// Highlights `code` as `language`. Returns `None` when no grammar is known,
/// so that the caller can show the text plainly.
pub fn highlight_code(
    language: &str,
    code: &str,
    colors: &CodeColors,
) -> Option<Vec<Line<'static>>> {
    let filetype = filetype_for(language);
    let loaded = loaded(&filetype)?;
    let tree = parse(loaded, code)?;
    let mut found = Vec::new();
    captures(loaded, tree.root_node(), code, 0, false, &mut found);
    let injected = if filetype == "markdown" {
        inject(tree.root_node(), code, &mut found)
    } else {
        Vec::new()
    };
    found.sort_by_key(|capture| capture.start);
    Some(paint(code, &found, &injected, &Styles::new(colors)))
}

/// Cuts the text where a capture starts or ends and styles each piece.
fn paint(
    code: &str,
    found: &[Capture],
    injected: &[Range<usize>],
    styles: &Styles,
) -> Vec<Line<'static>> {
    let mut edges: Vec<(usize, bool, usize)> = Vec::with_capacity(found.len() * 2);
    for (index, capture) in found.iter().enumerate() {
        edges.push((capture.start, true, index));
        edges.push((capture.end, false, index));
    }
    // Ends sort before starts at the same place.
    edges.sort_unstable();
    let mut lines = vec![Vec::new()];
    let mut active = BTreeSet::new();
    let mut at = 0;
    for (offset, starts, index) in edges {
        if at < offset {
            let in_injection = injected.iter().any(|range| range.contains(&at));
            let here: Vec<&Capture> = active
                .iter()
                .filter_map(|&index: &usize| found.get(index))
                // A fenced block's own colour would hide the colours inside it.
                .filter(|c| !(in_injection && !c.injected && c.name == "markup.raw.block"))
                .collect();
            push(&mut lines, code.get(at..offset), styles.merged(&here));
            at = offset;
        }
        if starts {
            active.insert(index);
        } else {
            active.remove(&index);
        }
    }
    push(&mut lines, code.get(at..), styles.1);
    lines.into_iter().map(Line::from).collect()
}

/// Adds `text` to the last line, starting a new line at each newline.
fn push(lines: &mut Vec<Vec<Span<'static>>>, text: Option<&str>, style: Style) {
    for (number, piece) in text.unwrap_or_default().split('\n').enumerate() {
        if number > 0 {
            lines.push(Vec::new());
        }
        if let Some(line) = lines.last_mut()
            && !piece.is_empty()
        {
            line.push(Span::styled(piece.to_owned(), style));
        }
    }
}
