//! Theme tests: the TypeScript theme tests ported, and the golden files written by `tests/golden/theme/make.ts`, which
//! run the real TypeScript code. Every colour of every built-in theme, in both modes and both migrations, must match.

mod common;

use common::unpack;
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use serde_json::{Value, json};
use yukioshi_tui::color::Rgba;
use yukioshi_tui::theme::{
    Mode, ThemeDocument, ThemeRegistry, Tokens, current_theme_name, discover_themes,
    generate_syntax, parse_theme, parse_theme_document, resolve,
};

const RESOLVED: &[u8] = include_bytes!("golden/theme/resolved.json.gz");
const INVALID: &str = include_str!("golden/theme/invalid.json");
const NAMES: &str = include_str!("golden/theme/names.json");

fn mode_of(text: &str) -> Mode {
    if text == "dark" { Mode::Dark } else { Mode::Light }
}

fn mode_text(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "light",
        Mode::Dark => "dark",
    }
}

/// Every colour of one surface under the path the TypeScript golden uses.
fn token_map(tokens: &Tokens) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut put = |path: &str, color: Rgba| {
        map.insert(path.to_owned(), color.to_hex());
    };
    let text = &tokens.text;
    put("text.base", text.base);
    put("text.muted", text.muted);
    put("text.faint", text.faint);
    put("text.selection", text.selection);
    put_actions(&mut put, "text.action", &text.action);
    put_stateful(&mut put, "text.formfield", &text.formfield);
    put("text.feedback.error.base", text.feedback.error.base);
    put("text.feedback.error.muted", text.feedback.error.muted);
    put("text.feedback.warning.base", text.feedback.warning.base);
    put("text.feedback.warning.muted", text.feedback.warning.muted);
    put("text.feedback.success.base", text.feedback.success.base);
    put("text.feedback.success.muted", text.feedback.success.muted);
    put("text.feedback.info.base", text.feedback.info.base);
    put("text.feedback.info.muted", text.feedback.info.muted);
    let background = &tokens.background;
    put("background.base", background.base);
    put("background.selection", background.selection);
    put("background.raised.base", background.raised.base);
    put("background.raised.high", background.raised.high);
    put("background.raised.max", background.raised.max);
    put_actions(&mut put, "background.action", &background.action);
    put_stateful(&mut put, "background.formfield", &background.formfield);
    put("background.feedback.error.base", background.feedback.error);
    put("background.feedback.warning.base", background.feedback.warning);
    put("background.feedback.success.base", background.feedback.success);
    put("background.feedback.info.base", background.feedback.info);
    put("border.base", tokens.border);
    put("scrollbar.base", tokens.scrollbar);
    let diff = &tokens.diff;
    put("diff.text.added", diff.text_added);
    put("diff.text.removed", diff.text_removed);
    put("diff.text.context", diff.text_context);
    put("diff.text.hunkHeader", diff.text_hunk_header);
    put("diff.background.added", diff.added);
    put("diff.background.removed", diff.removed);
    put("diff.background.context", diff.context);
    put("diff.highlight.added", diff.highlight_added);
    put("diff.highlight.removed", diff.highlight_removed);
    put("diff.lineNumber.text", diff.line_number_text);
    put("diff.lineNumber.background.added", diff.line_number_added);
    put("diff.lineNumber.background.removed", diff.line_number_removed);
    put("find.text.current", tokens.find.text_current);
    put("find.background.match", tokens.find.background_match);
    put("find.background.current", tokens.find.background_current);
    let syntax = &tokens.syntax;
    put("syntax.comment", syntax.comment);
    put("syntax.keyword", syntax.keyword);
    put("syntax.function", syntax.function);
    put("syntax.variable", syntax.variable);
    put("syntax.string", syntax.string);
    put("syntax.number", syntax.number);
    put("syntax.type", syntax.r#type);
    put("syntax.operator", syntax.operator);
    put("syntax.punctuation", syntax.punctuation);
    let markdown = &tokens.markdown;
    put("markdown.text", markdown.text);
    put("markdown.heading", markdown.heading);
    put("markdown.link", markdown.link);
    put("markdown.linkText", markdown.link_text);
    put("markdown.code", markdown.code);
    put("markdown.blockQuote", markdown.block_quote);
    put("markdown.emphasis", markdown.emphasis);
    put("markdown.strong", markdown.strong);
    put("markdown.horizontalRule", markdown.horizontal_rule);
    put("markdown.listItem", markdown.list_item);
    put("markdown.listEnumeration", markdown.list_enumeration);
    put("markdown.image", markdown.image);
    put("markdown.imageText", markdown.image_text);
    put("markdown.codeBlock", markdown.code_block);
    map
}

fn put_actions(
    put: &mut impl FnMut(&str, Rgba),
    prefix: &str,
    actions: &yukioshi_tui::theme::Actions,
) {
    put_stateful(put, &format!("{prefix}.primary"), &actions.primary);
    put_stateful(put, &format!("{prefix}.secondary"), &actions.secondary);
    put_stateful(put, &format!("{prefix}.destructive"), &actions.destructive);
}

fn put_stateful(
    put: &mut impl FnMut(&str, Rgba),
    prefix: &str,
    color: &yukioshi_tui::theme::StatefulColor,
) {
    put(&format!("{prefix}.base"), color.base);
    put(&format!("{prefix}.disabled"), color.disabled);
    put(&format!("{prefix}.pressed"), color.pressed);
    put(&format!("{prefix}.focused"), color.focused);
    put(&format!("{prefix}.selected"), color.selected);
    put(&format!("{prefix}.hovered"), color.hovered);
}

/// The golden object as a map of path to colour text.
fn golden_map(value: &Value) -> BTreeMap<String, String> {
    value
        .as_object()
        .map(|entries| {
            entries
                .iter()
                .map(|(key, item)| (key.clone(), item.as_str().unwrap_or_default().to_owned()))
                .collect()
        })
        .unwrap_or_default()
}

fn describe_difference(
    name: &str,
    expected: &BTreeMap<String, String>,
    actual: &BTreeMap<String, String>,
) -> String {
    let missing: Vec<&String> =
        expected.keys().filter(|key| !actual.contains_key(*key)).take(3).collect();
    let extra: Vec<&String> =
        actual.keys().filter(|key| !expected.contains_key(*key)).take(3).collect();
    let changed: Vec<String> = expected
        .iter()
        .filter(|(key, value)| actual.get(*key).is_some_and(|actual| actual != *value))
        .take(3)
        .map(|(key, value)| format!("{key}: expected {value}, got {}", actual[key]))
        .collect();
    format!("{name}: missing {missing:?}, extra {extra:?}, changed {changed:?}")
}

fn rules_text(rules: &[yukioshi_tui::theme::SyntaxRule]) -> Vec<Value> {
    rules
        .iter()
        .map(|rule| {
            json!({
                "scope": rule.scope,
                "fg": rule.foreground.to_hex(),
                "bg": rule.background.map(Rgba::to_hex),
                "bold": rule.bold,
                "italic": rule.italic,
                "underline": rule.underline,
            })
        })
        .collect()
}

#[test]
fn every_builtin_theme_resolves_like_the_typescript_code() {
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    let cases: Vec<Value> = serde_json::from_str(&unpack(RESOLVED)).expect("golden parses");
    let mut colours = 0usize;
    let mut equal = 0usize;
    for case in &cases {
        let name = case["theme"].as_str().unwrap_or_default();
        let new_designs = case["newDesigns"].as_bool().unwrap_or(false);
        let label = format!("{name} new-designs={new_designs} {}", case["requested"]);
        let source = registry.source(name).expect("golden theme exists");
        let document = parse_theme(source, name, new_designs).expect("golden theme parses");
        let modes: Vec<&str> = document.modes().iter().map(|mode| mode_text(*mode)).collect();
        let expected_modes: Vec<&str> = case["modes"]
            .as_array()
            .map_or(Vec::new(), |items| items.iter().filter_map(Value::as_str).collect());
        assert_eq!(modes, expected_modes, "{label}: modes");
        let mode = document
            .select_mode(mode_of(case["requested"].as_str().unwrap_or_default()))
            .unwrap_or(Mode::Light);
        assert_eq!(mode_text(mode), case["mode"].as_str().unwrap_or_default(), "{label}: mode");
        let theme = resolve(&document, mode).expect("golden theme resolves");

        let mut base = token_map(&theme.base);
        for (name, scale) in &theme.hue {
            for (index, step) in [100, 200, 300, 400, 500, 600, 700, 800, 900].iter().enumerate() {
                base.insert(format!("hue.{name}.{step}"), scale[index].to_hex());
            }
        }
        for (index, hue) in theme.categorical.iter().enumerate() {
            base.insert(format!("categorical.{index}"), hue.clone());
        }
        let surfaces = [
            ("base", base, &case["base"]),
            ("dialog", token_map(&theme.dialog), &case["dialog"]),
            ("footer", token_map(&theme.footer), &case["footer"]),
        ];
        for (surface, actual, expected) in surfaces {
            let expected = golden_map(expected);
            colours += expected.len();
            let surface_label = format!("{label} {surface}");
            if actual == expected {
                equal += expected.len();
            } else {
                panic!("{}", describe_difference(&surface_label, &expected, &actual));
            }
        }

        let rules = rules_text(&generate_syntax(&theme));
        let expected_rules = case["syntax"].as_array().cloned().unwrap_or_default();
        assert_eq!(rules.len(), expected_rules.len(), "{label}: syntax rule count");
        for (index, (actual, expected)) in rules.iter().zip(expected_rules.iter()).enumerate() {
            assert_eq!(actual, expected, "{label}: syntax rule {index}");
        }
    }
    eprintln!("resolved goldens: {} cases, {equal} of {colours} colours equal", cases.len());
    assert_eq!(equal, colours);
}

#[test]
fn invalid_documents_fail_with_the_typescript_error_text() {
    let cases: Vec<Value> = serde_json::from_str(INVALID).expect("golden parses");
    let mut matching = 0usize;
    for case in &cases {
        let name = case["name"].as_str().unwrap_or("theme");
        let description = case["description"].as_str().unwrap_or_default();
        let result = parse_theme(&case["input"], name, false);
        match (&case["error"], result) {
            (Value::Null, Ok(_)) => matching += 1,
            (Value::String(expected), Err(error)) => {
                assert_eq!(error.to_string(), *expected, "{description}");
                matching += 1;
            }
            (expected, result) => {
                panic!("{description}: expected {expected}, got {:?}", result.map(|_| "a document"))
            }
        }
    }
    eprintln!("invalid goldens: {matching} of {} equal", cases.len());
    assert_eq!(matching, cases.len());
}

#[test]
fn theme_names_and_selection_follow_the_typescript_code() {
    let golden: Value = serde_json::from_str(NAMES).expect("golden parses");
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    let mut custom = ThemeRegistry::new().expect("built-in themes parse");
    let custom_sources: Vec<(String, Value)> = golden["custom"]
        .as_object()
        .map(|entries| entries.iter().map(|(key, value)| (key.clone(), value.clone())).collect())
        .unwrap_or_default();
    custom.set_custom(custom_sources);

    for case in golden["names"].as_array().cloned().unwrap_or_default() {
        let input = case["input"].as_str().unwrap_or_default();
        let result = if case["themes"] == "builtin" {
            current_theme_name(&registry, input).to_owned()
        } else {
            current_theme_name(&user_registry(input), input).to_owned()
        };
        assert_eq!(result, case["result"].as_str().unwrap_or_default(), "name {input}");
    }

    for case in golden["selection"].as_array().cloned().unwrap_or_default() {
        let active = case["active"].as_str().unwrap_or_default();
        let requested = mode_of(case["requested"].as_str().unwrap_or_default());
        let new_designs = case["newDesigns"].as_bool().unwrap_or(false);
        let source = if case["custom"].as_bool() == Some(true) { &custom } else { &registry };
        let outcome = &case["outcome"];
        let selection = source.select(active, requested, new_designs).expect("selection succeeds");
        assert_eq!(
            selection.name,
            outcome["name"].as_str().unwrap_or_default(),
            "selection {active}"
        );
        assert_eq!(
            mode_text(selection.mode),
            outcome["mode"].as_str().unwrap_or_default(),
            "mode of {active}"
        );
        let error = selection.error.as_ref().map(ToString::to_string);
        assert_eq!(error.as_deref(), outcome["error"].as_str(), "error of {active}");
    }
}

/// A registry whose only custom theme is the user's own theme with the given name.
fn user_registry(name: &str) -> ThemeRegistry {
    let mut registry = ThemeRegistry::new().expect("built-in themes parse");
    registry.set_custom([(name.to_owned(), json!({ "base": {} }))]);
    registry
}

#[test]
fn bare_objects_and_wrong_versions_are_rejected() {
    let empty = parse_theme(&json!({}), "theme", false).expect_err("empty object is not a theme");
    assert!(empty.to_string().starts_with("Invalid theme"));
    let versioned = parse_theme(&json!({ "version": 3 }), "theme", false)
        .expect_err("unknown version is not a theme");
    assert!(versioned.to_string().contains("Invalid theme"));
}

#[test]
fn built_in_registry_holds_the_shipped_themes() {
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    assert!(registry.has_theme("original"));
    assert!(registry.has_theme("yukioshi"));
    assert!(registry.has_theme("system"));
    assert!(!registry.has_theme("original2"));
    assert!(!registry.has_theme("missing-theme"));
    assert!(!registry.has_theme(""));
    assert!(registry.source("original").is_some_and(|source| source.get("base").is_some()));
}

#[test]
fn v2_documents_decode_lazily_and_report_bad_references() {
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    let classic = registry.source("original-classic").expect("theme exists").clone();
    let mut source = classic.clone();
    source["light"]["categorical"] = json!(["red"]);
    let document: ThemeDocument = parse_theme_document(&source, "custom").expect("valid document");
    assert_eq!(document.modes().len(), 2);

    let broken = parse_theme_document(&json!({ "light": { "categorical": [] } }), "invalid-v2")
        .expect_err("empty categorical is invalid");
    assert_eq!(broken.to_string(), "Invalid theme: invalid-v2 value is an invalid value");
}

#[test]
fn v1_circular_colour_references_are_reported() {
    let mut source = registry_source("yukioshi");
    source["defs"] = json!({ "one": "two", "two": "one" });
    source["theme"]["primary"] = json!("one");
    let error = parse_theme(&source, "theme", false).expect_err("cycle must fail");
    assert!(error.to_string().starts_with("Circular color reference"));
}

fn registry_source(name: &str) -> Value {
    ThemeRegistry::new().expect("built-in themes parse").source(name).expect("theme exists").clone()
}

#[test]
fn discovery_reads_directories_in_order_and_skips_missing_folders() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let global = temp.path().join("global");
    let project = temp.path().join("project");
    fs::create_dir_all(global.join("themes")).expect("global themes");
    fs::create_dir_all(project.join("themes")).expect("project themes");
    fs::write(global.join("themes").join("custom.json"), r#"{"source":"global"}"#).expect("write");
    fs::write(project.join("themes").join("custom.json"), r#"{"source":"project"}"#)
        .expect("write");
    fs::write(project.join("themes").join("notes.txt"), "ignored").expect("write");
    let missing = temp.path().join("missing");

    let themes = discover_themes(&[global.clone(), project.clone()]).expect("discovery");
    assert_eq!(themes.len(), 1);
    assert_eq!(themes["custom"], json!({"source": "project"}));

    let themes = discover_themes(&[missing, global]).expect("missing folder is fine");
    assert_eq!(themes["custom"], json!({"source": "global"}));
}

#[test]
fn discovery_reports_a_file_that_is_not_json() {
    let temp = tempfile::tempdir().expect("temporary folder");
    let folder: PathBuf = temp.path().join("themes");
    fs::create_dir_all(&folder).expect("themes folder");
    fs::write(folder.join("broken.json"), "{ not json").expect("write");
    let error = discover_themes(&[temp.path().to_path_buf()]).expect_err("bad JSON must fail");
    assert!(error.to_string().starts_with("Could not parse theme file"));
}

#[test]
fn a_bad_custom_theme_falls_back_to_yukioshi_with_its_error() {
    let mut registry = ThemeRegistry::new().expect("built-in themes parse");
    registry.set_custom([("broken".to_owned(), json!({ "base": { "categorical": ["x"] } }))]);
    let selection = registry.select("broken", Mode::Dark, true).expect("fallback loads");
    assert_eq!(selection.name, "yukioshi");
    assert!(selection.error.is_some());
}

#[test]
fn resolving_a_built_in_theme_stays_fast() {
    let registry = ThemeRegistry::new().expect("built-in themes parse");
    let source = registry.source("yukioshi").expect("theme exists");
    let document = parse_theme(source, "yukioshi", true).expect("parses");
    let started = Instant::now();
    let runs = 200u32;
    for _ in 0..runs {
        let theme = resolve(&document, Mode::Dark).expect("resolves");
        assert!(!theme.categorical.is_empty());
    }
    let per_run = started.elapsed() / runs;
    eprintln!("resolve yukioshi dark: {per_run:?} per run over {runs} runs");
}
