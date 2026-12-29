//! The resolved key bindings: every command with its sequences, indexed by the first
//! stroke so that matching one key event never scans the whole table.

use std::collections::HashMap;
use std::ops::Range;

use serde_json::{Map, Value};

use super::defaults::{definition, definitions, leader_default};
use super::error::{KeyError, unrecognized};
use super::format::{format_bindings, format_part, format_sequence};
use super::parse::{CLASH_ISSUE, clashes, parse_single_stroke, parse_with_leader};
use super::stroke::{Event, KeyName, Mods, Part, Stroke};
use super::value::{BindingSpec, BindingValue, KeyInput, decode};

/// The command whose key is the leader. The leader is a token, not a command, so the
/// matcher never runs it.
const LEADER: &str = "leader";

/// One resolved binding: a command, the strokes that trigger it, and when.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub command: &'static str,
    pub sequence: Vec<Part>,
    pub event: Event,
}

/// The leader key: the stroke the token matches and the text shown for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Leader {
    pub stroke: Stroke,
    pub label: String,
}

/// The resolved bindings of every command.
#[derive(Debug, Default)]
pub struct Keybinds {
    bindings: Vec<Binding>,
    ranges: HashMap<&'static str, Range<usize>>,
    first: HashMap<Stroke, Vec<usize>>,
    leader: Option<Leader>,
    issues: Vec<String>,
}

impl Keybinds {
    /// Resolves the overrides of the config (`keybinds` in the file) with the defaults.
    /// `terminal_suspend` tells whether the terminal can be suspended; when it cannot,
    /// suspend is off and `ctrl+z` also undoes.
    pub fn resolve(
        overrides: &Map<String, Value>,
        terminal_suspend: bool,
    ) -> Result<Self, KeyError> {
        let values = effective_overrides(overrides, terminal_suspend);
        let unknown: Vec<String> =
            values.keys().filter(|key| definition(key).is_none()).cloned().collect();
        if !unknown.is_empty() {
            return Err(unrecognized(&unknown));
        }
        let mut decoded = Vec::with_capacity(definitions().len());
        for item in definitions() {
            let raw = values.get(&item.name).unwrap_or(&item.default);
            decoded.push((item.name.as_str(), decode(&item.name, raw)?));
        }
        let leader = leader_from(&decoded);
        let mut keybinds = Self { leader: leader.clone(), ..Self::default() };
        let leader_stroke = leader.as_ref().map(|leader| &leader.stroke);
        for (command, value) in &decoded {
            keybinds.add_command(command, value, leader_stroke);
        }
        keybinds.index();
        Ok(keybinds)
    }

    fn add_command(
        &mut self,
        command: &'static str,
        value: &BindingValue,
        leader: Option<&Stroke>,
    ) {
        let BindingValue::Items(items) = value else { return };
        let start = self.bindings.len();
        for spec in items {
            self.add_spec(command, spec, leader);
        }
        if self.bindings.len() > start {
            self.ranges.insert(command, start..self.bindings.len());
        }
    }

    fn add_spec(&mut self, command: &'static str, spec: &BindingSpec, leader: Option<&Stroke>) {
        match &spec.key {
            KeyInput::Text(text) => {
                let parsed = parse_with_leader(text, leader.cloned());
                self.issues.extend(parsed.issues);
                for piece in parsed.pieces {
                    self.add_piece(command, piece.parts, spec.event);
                }
            }
            KeyInput::Stroke { name, mods } => {
                if name.trim().is_empty() {
                    self.issues.push("Invalid key name: key name cannot be empty".to_owned());
                    return;
                }
                let stroke = Stroke::new(KeyName::from_text(name), *mods);
                self.bindings.push(Binding {
                    command,
                    sequence: vec![Part::key(stroke)],
                    event: spec.event,
                });
            }
        }
    }

    /// Adds one sequence unless it clashes with a press binding of the same layer; the
    /// later one is dropped, as the keymap does.
    fn add_piece(&mut self, command: &'static str, sequence: Vec<Part>, event: Event) {
        let clash = event == Event::Press
            && self.bindings.iter().any(|existing| {
                existing.event == Event::Press
                    && existing.command != LEADER
                    && clashes(&existing.sequence, &sequence)
            });
        if clash {
            self.issues.push(CLASH_ISSUE.to_owned());
            return;
        }
        self.bindings.push(Binding { command, sequence, event });
    }

    fn index(&mut self) {
        for (position, binding) in self.bindings.iter().enumerate() {
            if binding.command == LEADER {
                continue;
            }
            if let Some(first) = binding.sequence.first() {
                self.first.entry(first.stroke.clone()).or_default().push(position);
            }
        }
    }

    /// Every binding, in TypeScript order.
    pub fn all(&self) -> &[Binding] {
        &self.bindings
    }

    /// The bindings of one command; empty when it has none.
    pub fn get(&self, command: &str) -> &[Binding] {
        self.ranges.get(command).map_or(&[], |range| &self.bindings[range.clone()])
    }

    /// Whether the command has at least one binding.
    pub fn has(&self, command: &str) -> bool {
        self.ranges.contains_key(command)
    }

    /// The leader key, if one is set and valid.
    pub fn leader(&self) -> Option<&Leader> {
        self.leader.as_ref()
    }

    /// The text shown for the leader token; the default when there is no leader.
    pub fn leader_label(&self) -> &str {
        self.leader.as_ref().map_or(leader_default(), |leader| leader.label.as_str())
    }

    /// The display text of one command's bindings, e.g. `ctrl+c, ctrl+d`.
    pub fn format_command(&self, command: &str) -> Option<String> {
        format_bindings(self.get(command), self.leader_label())
    }

    /// The display text of one sequence, e.g. `<leader> q` shown as `ctrl+x q`.
    pub fn format_sequence(&self, parts: &[Part]) -> String {
        format_sequence(parts, self.leader_label())
    }

    /// The display text of one stroke.
    pub fn format_part(&self, part: &Part) -> String {
        format_part(part, self.leader_label())
    }

    /// Strokes that bindings could not use, with the reason; the rest still works.
    pub fn issues(&self) -> &[String] {
        &self.issues
    }

    /// Bindings whose first stroke is `stroke`, in TypeScript order. Used by the matcher.
    pub(crate) fn starting_with(&self, stroke: &Stroke) -> &[usize] {
        self.first.get(stroke).map_or(&[], Vec::as_slice)
    }
}

/// The leader from the first binding of `leader`, as the timed-leader addon reads it.
fn leader_from(decoded: &[(&str, BindingValue)]) -> Option<Leader> {
    let (_, value) = decoded.iter().find(|(command, _)| *command == LEADER)?;
    let BindingValue::Items(items) = value else { return None };
    match &items.first()?.key {
        KeyInput::Text(text) => {
            let first = parse_with_leader(text, None).pieces.into_iter().next()?;
            let stroke = parse_single_stroke(&first.raw)?;
            Some(Leader { stroke, label: first.raw })
        }
        KeyInput::Stroke { name, mods } => {
            let stroke = Stroke::new(KeyName::from_text(name), *mods);
            let label = canonical_label(&stroke);
            Some(Leader { stroke, label })
        }
    }
}

/// The text of a stroke as an object key is spelled, e.g. `ctrl+a`.
fn canonical_label(stroke: &Stroke) -> String {
    let Mods { ctrl, shift, meta, super_key, hyper } = stroke.mods;
    let mut out = String::new();
    for (on, label) in
        [(ctrl, "ctrl"), (shift, "shift"), (meta, "meta"), (super_key, "super"), (hyper, "hyper")]
    {
        if on {
            out.push_str(label);
            out.push('+');
        }
    }
    let name = stroke.name.text();
    out.push_str(if name == "return" { "enter" } else { &name });
    out
}

/// Applies the adjustments of the config: a key that the user gave to another command
/// keeps it, and undo takes `ctrl+z` when suspend is unavailable.
fn effective_overrides(
    overrides: &Map<String, Value>,
    terminal_suspend: bool,
) -> Map<String, Value> {
    let mut values = overrides.clone();
    let stop_all = "agent.jobs.stop_all";
    if !values.contains_key(stop_all)
        && mentions_key(
            &serde_json::to_string(&overrides.values().collect::<Vec<_>>()).unwrap_or_default(),
            "ctrl+alt+x",
        )
    {
        values.insert(stop_all.to_owned(), Value::String("none".to_owned()));
    }
    if !terminal_suspend {
        values.insert("terminal.suspend".to_owned(), Value::String("none".to_owned()));
        if !values.contains_key("input.undo") {
            values.insert("input.undo".to_owned(), Value::String(undo_without_suspend()));
        }
    }
    values
}

/// `ctrl+z` followed by the default undo keys, without repeats.
fn undo_without_suspend() -> String {
    let default =
        definition("input.undo").and_then(|item| item.default.as_str()).unwrap_or_default();
    let mut keys: Vec<&str> = vec!["ctrl+z"];
    for key in default.split(',') {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys.join(",")
}

/// Whether `key` appears in `text` as a whole item: at the start or after `"` or `,`,
/// and at the end or before `"` or `,`. Case does not matter.
fn mentions_key(text: &str, key: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.match_indices(key).any(|(start, found)| {
        let end = start + found.len();
        let before = lower[..start].chars().next_back();
        let after = lower[end..].chars().next();
        before.is_none_or(|c| c == '"' || c == ',') && after.is_none_or(|c| c == '"' || c == ',')
    })
}

/// The names in the overrides that no command has, sorted.
pub fn unknown_keys(overrides: &Map<String, Value>) -> Vec<String> {
    overrides.keys().filter(|key| definition(key).is_none()).cloned().collect()
}
