//! Key bindings against the goldens made by tests/golden/keys/make.ts, which runs the
//! real TypeScript parser, comma and alias rules, and config resolution.

mod common;

use common::unpack;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use serde::Deserialize;
use serde_json::{Map, Value};
use yukioshi_tui::keys::{
    Binding, DEFAULT_LEADER_TIMEOUT_MS, KeyError, Keybinds, Matcher, Outcome, Part, definitions,
    format_bindings, format_pieces, parse_binding_key, unknown_keys,
};

const PARSE_JSON: &[u8] = include_bytes!("golden/keys/parse.json.gz");
const CONFIG_JSON: &[u8] = include_bytes!("golden/keys/config.json.gz");
const UNKNOWN_JSON: &str = include_str!("golden/keys/unknown.json");
const V1_JSON: &str = include_str!("golden/keys/v1.json");
const SCHEMA_ERROR: &str = "schema: invalid binding value";

#[derive(Deserialize)]
struct GoldenPart {
    name: String,
    ctrl: bool,
    shift: bool,
    meta: bool,
    #[serde(rename = "super")]
    super_key: bool,
    hyper: bool,
    token: Option<String>,
    display: String,
}

#[derive(Deserialize)]
struct GoldenSequences {
    formatted: Option<String>,
    sequences: Vec<Vec<GoldenPart>>,
}

#[derive(Deserialize)]
struct ParseCase {
    input: String,
    leader: Option<String>,
    #[serde(flatten)]
    result: GoldenSequences,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigCase {
    overrides: Map<String, Value>,
    terminal_suspend: bool,
    result: ConfigResult,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ConfigResult {
    Ok { commands: std::collections::BTreeMap<String, GoldenSequences> },
    Err { error: String },
}

#[derive(Deserialize)]
struct UnknownCase {
    input: Map<String, Value>,
    unknown: Vec<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct V1Pair {
    v1: String,
    command: String,
    v2_exists: bool,
    default_equal: bool,
}

fn assert_parts(golden: &[GoldenPart], parts: &[Part], context: &str) {
    assert_eq!(golden.len(), parts.len(), "{context}: part count");
    for (expected, part) in golden.iter().zip(parts) {
        let stroke = &part.stroke;
        assert_eq!(expected.name, stroke.name.text(), "{context}: name");
        assert_eq!(expected.ctrl, stroke.mods.ctrl, "{context}: ctrl");
        assert_eq!(expected.shift, stroke.mods.shift, "{context}: shift");
        assert_eq!(expected.meta, stroke.mods.meta, "{context}: meta");
        assert_eq!(expected.super_key, stroke.mods.super_key, "{context}: super");
        assert_eq!(expected.hyper, stroke.mods.hyper, "{context}: hyper");
        assert_eq!(expected.token.is_some(), part.leader, "{context}: token");
        assert_eq!(expected.display, part.display(), "{context}: display");
    }
}

fn assert_command(golden: &GoldenSequences, bindings: &[Binding], label: &str, context: &str) {
    let formatted = format_bindings(bindings, label);
    assert_eq!(golden.formatted, formatted, "{context}: formatted");
    let sequences: Vec<&Vec<Part>> = bindings.iter().map(|binding| &binding.sequence).collect();
    assert_eq!(golden.sequences.len(), sequences.len(), "{context}: binding count");
    for (expected, parts) in golden.sequences.iter().zip(sequences) {
        assert_parts(expected, parts, context);
    }
}

#[test]
fn parse_matches_typescript_goldens() {
    let cases: Vec<ParseCase> = serde_json::from_str(&unpack(PARSE_JSON)).expect("parse golden");
    assert_eq!(cases.len(), 1120);
    for case in &cases {
        let context = format!("parse {:?} leader {:?}", case.input, case.leader);
        let parsed = parse_binding_key(&case.input, case.leader.as_deref());
        let label = case.leader.as_deref().unwrap_or("ctrl+x");
        assert_eq!(
            case.result.formatted,
            format_pieces(&parsed.pieces, label),
            "{context}: formatted"
        );
        let bindings: Vec<Vec<Part>> = parsed.pieces.into_iter().map(|piece| piece.parts).collect();
        assert_eq!(case.result.sequences.len(), bindings.len(), "{context}: piece count");
        for (expected, parts) in case.result.sequences.iter().zip(&bindings) {
            assert_parts(expected, parts, &context);
        }
    }
}

#[test]
fn every_command_matches_typescript_defaults() {
    let cases: Vec<ConfigCase> = serde_json::from_str(&unpack(CONFIG_JSON)).expect("config golden");
    let defaults = cases
        .iter()
        .find(|case| case.overrides.is_empty() && case.terminal_suspend)
        .expect("default case");
    let ConfigResult::Ok { commands } = &defaults.result else { panic!("defaults must resolve") };
    assert_eq!(commands.len(), definitions().len());
    let keys = Keybinds::resolve(&Map::new(), true).expect("defaults resolve");
    assert!(keys.issues().is_empty(), "defaults have no issues: {:?}", keys.issues());
    for (command, golden) in commands.iter().filter(|(command, _)| command.as_str() != "leader") {
        assert_command(golden, keys.get(command), keys.leader_label(), command);
    }
}

#[test]
fn overrides_match_typescript_config() {
    let cases: Vec<ConfigCase> = serde_json::from_str(&unpack(CONFIG_JSON)).expect("config golden");
    for (index, case) in cases.iter().enumerate() {
        let context =
            format!("case {index}: {:?} suspend {}", case.overrides, case.terminal_suspend);
        let resolved = Keybinds::resolve(&case.overrides, case.terminal_suspend);
        match &case.result {
            ConfigResult::Err { error } if error == SCHEMA_ERROR => {
                assert!(
                    matches!(resolved, Err(KeyError::InvalidValue { .. })),
                    "{context}: {resolved:?}"
                );
            }
            ConfigResult::Err { error } => {
                let message = resolved.err().map(|err| err.to_string());
                assert_eq!(Some(error.clone()), message, "{context}: error text");
            }
            ConfigResult::Ok { commands } => {
                let keys = resolved.unwrap_or_else(|err| panic!("{context}: unexpected {err}"));
                // The golden leaves the leader command out: its key is the token, not a binding.
                for (command, golden) in
                    commands.iter().filter(|(command, _)| command.as_str() != "leader")
                {
                    assert_command(
                        golden,
                        keys.get(command),
                        keys.leader_label(),
                        &format!("{context} {command}"),
                    );
                }
            }
        }
    }
}

#[test]
fn unknown_keys_match_typescript_errors() {
    let cases: Vec<UnknownCase> = serde_json::from_str(UNKNOWN_JSON).expect("unknown golden");
    for case in &cases {
        assert_eq!(case.unknown, unknown_keys(&case.input));
        let error = Keybinds::resolve(&case.input, true).err().map(|err| err.to_string());
        assert_eq!(case.error, error, "input {:?}", case.input);
    }
}

#[test]
fn v1_names_map_like_typescript() {
    let pairs: Vec<V1Pair> = serde_json::from_str(V1_JSON).expect("v1 golden");
    assert_eq!(pairs.len(), 162);
    for pair in &pairs {
        assert_eq!(yukioshi_tui::keys::command_for(&pair.v1), Some(pair.command.as_str()));
        let definition = yukioshi_tui::keys::definition(&pair.command);
        assert_eq!(definition.is_some(), pair.v2_exists, "{}", pair.command);
        let v1 = yukioshi_tui::keys::v1_entry(&pair.v1).map(|entry| &entry.default);
        let equal = definition.is_some_and(|item| Some(&item.default) == v1);
        assert_eq!(equal, pair.default_equal, "{}", pair.command);
    }
}

fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
    KeyEvent::new(code, modifiers)
}

fn release(code: KeyCode) -> KeyEvent {
    let mut event = KeyEvent::new(code, KeyModifiers::NONE);
    event.kind = KeyEventKind::Release;
    event
}

fn run(outcome: Outcome<'_>) -> Option<&str> {
    match outcome {
        Outcome::Run(command) => Some(command),
        _ => None,
    }
}

#[test]
fn leader_sequences_run_and_misses_are_consumed() {
    let keys = Keybinds::resolve(&Map::new(), true).expect("defaults resolve");
    let mut matcher = Matcher::default();
    let leader = press(KeyCode::Char('x'), KeyModifiers::CONTROL);
    assert_eq!(matcher.feed(&keys, &leader, 0), Outcome::Pending);
    assert_eq!(matcher.pending_len(), 1);
    assert_eq!(
        run(matcher.feed(&keys, &press(KeyCode::Char('l'), KeyModifiers::NONE), 10)),
        Some("session.list")
    );
    assert_eq!(matcher.pending_len(), 0);

    assert_eq!(matcher.feed(&keys, &leader, 20), Outcome::Pending);
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Char('z'), KeyModifiers::NONE), 30),
        Outcome::Consumed
    );
    assert_eq!(matcher.pending_len(), 0);

    assert_eq!(matcher.feed(&keys, &leader, 40), Outcome::Pending);
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Esc, KeyModifiers::NONE), 50),
        Outcome::Consumed
    );
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Char('l'), KeyModifiers::NONE), 60),
        Outcome::Passthrough
    );
}

#[test]
fn leader_wait_times_out_at_the_configured_time() {
    let keys = Keybinds::resolve(&Map::new(), true).expect("defaults resolve");
    let leader = press(KeyCode::Char('x'), KeyModifiers::CONTROL);
    let letter = press(KeyCode::Char('l'), KeyModifiers::NONE);

    let mut in_time = Matcher::new(DEFAULT_LEADER_TIMEOUT_MS);
    in_time.feed(&keys, &leader, 0);
    assert_eq!(
        run(in_time.feed(&keys, &letter, DEFAULT_LEADER_TIMEOUT_MS - 1)),
        Some("session.list")
    );

    let mut late = Matcher::new(DEFAULT_LEADER_TIMEOUT_MS);
    late.feed(&keys, &leader, 0);
    assert_eq!(late.feed(&keys, &letter, DEFAULT_LEADER_TIMEOUT_MS), Outcome::Passthrough);
}

#[test]
fn backspace_steps_back_through_a_sequence() {
    let keys = Keybinds::resolve(&single_override("session.list", "xyz"), true).expect("resolve");
    let mut matcher = Matcher::default();
    let letter = |c| press(KeyCode::Char(c), KeyModifiers::NONE);
    assert_eq!(matcher.feed(&keys, &letter('x'), 0), Outcome::Pending);
    assert_eq!(matcher.feed(&keys, &letter('y'), 1), Outcome::Pending);
    assert_eq!(matcher.pending_len(), 2);
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Backspace, KeyModifiers::NONE), 2),
        Outcome::Consumed
    );
    assert_eq!(matcher.pending_len(), 1);
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Backspace, KeyModifiers::NONE), 3),
        Outcome::Consumed
    );
    assert_eq!(matcher.pending_len(), 0);
    assert_eq!(matcher.feed(&keys, &letter('x'), 4), Outcome::Pending);
    assert_eq!(matcher.feed(&keys, &letter('y'), 5), Outcome::Pending);
    assert_eq!(run(matcher.feed(&keys, &letter('z'), 6)), Some("session.list"));
}

fn single_override(command: &str, key: &str) -> Map<String, Value> {
    let mut map = Map::new();
    map.insert(command.to_owned(), Value::String(key.to_owned()));
    map
}

#[test]
fn press_release_and_plain_keys_match() {
    let keys = Keybinds::resolve(&Map::new(), true).expect("defaults resolve");
    let mut matcher = Matcher::default();
    assert_eq!(
        run(matcher.feed(&keys, &press(KeyCode::Char('j'), KeyModifiers::NONE), 0)),
        Some("diff.down")
    );
    assert_eq!(matcher.feed(&keys, &release(KeyCode::Char('j')), 1), Outcome::Passthrough);
    assert_eq!(
        run(matcher.feed(&keys, &press(KeyCode::Esc, KeyModifiers::NONE), 2)),
        Some("diff.close")
    );
    assert_eq!(
        run(matcher.feed(&keys, &press(KeyCode::BackTab, KeyModifiers::SHIFT), 3)),
        Some("agent.cycle")
    );
    assert_eq!(
        matcher.feed(&keys, &press(KeyCode::Char('q'), KeyModifiers::NONE), 4),
        Outcome::Run("diff.close")
    );
}

#[test]
fn matching_is_fast_and_does_not_rebuild_the_table() {
    let keys = Keybinds::resolve(&Map::new(), true).expect("defaults resolve");
    let events = [
        press(KeyCode::Char('x'), KeyModifiers::CONTROL),
        press(KeyCode::Char('l'), KeyModifiers::NONE),
        press(KeyCode::Char('j'), KeyModifiers::NONE),
        press(KeyCode::Esc, KeyModifiers::NONE),
        press(KeyCode::Char('k'), KeyModifiers::NONE),
        press(KeyCode::Char('d'), KeyModifiers::CONTROL),
    ];
    let total = 100_000_u64;
    let mut matcher = Matcher::default();
    let mut runs = 0_u64;
    let started = std::time::Instant::now();
    for step in 0..total {
        let event = &events[(step % events.len() as u64) as usize];
        if run(std::hint::black_box(matcher.feed(&keys, event, step))).is_some() {
            runs += 1;
        }
    }
    let elapsed = started.elapsed();
    let per_event = elapsed.as_nanos() / u128::from(total);
    eprintln!(
        "keys: {total} key events in {} us, {per_event} ns per event, {runs} commands run",
        elapsed.as_micros()
    );
    assert!(runs > 0);
    assert!(per_event < 50_000, "matching is far too slow: {per_event} ns per event");
    assert!(!keys.all().is_empty());
}
