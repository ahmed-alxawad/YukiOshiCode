//! The default key bindings, generated from the TypeScript definitions by
//! tests/golden/keys/make.ts into defaults.json. Order is the TypeScript order.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

const DEFAULTS_JSON: &str = include_str!("defaults.json");

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Raw {
    leader_default: String,
    commands: Vec<RawDefinition>,
    v1: Vec<RawV1>,
}

#[derive(Debug, Deserialize)]
struct RawDefinition {
    name: String,
    default: Value,
    description: String,
}

#[derive(Debug, Deserialize)]
struct RawV1 {
    name: String,
    default: Value,
    description: String,
    command: Option<String>,
}

/// A command with its default binding: a key string, `false`, or `"none"`.
#[derive(Debug)]
pub struct Definition {
    pub name: String,
    pub default: Value,
    pub description: String,
}

/// An option name of the previous config format and the command it maps to.
#[derive(Debug)]
pub struct V1Definition {
    pub name: String,
    pub default: Value,
    pub description: String,
    pub command: Option<String>,
}

struct Table {
    leader: String,
    commands: Vec<Definition>,
    v1: Vec<V1Definition>,
}

static TABLE: OnceLock<Table> = OnceLock::new();

fn table() -> &'static Table {
    TABLE.get_or_init(|| {
        let raw: Raw = serde_json::from_str(DEFAULTS_JSON).unwrap_or_default();
        Table {
            leader: raw.leader_default,
            commands: raw
                .commands
                .into_iter()
                .map(|item| Definition {
                    name: item.name,
                    default: item.default,
                    description: item.description,
                })
                .collect(),
            v1: raw
                .v1
                .into_iter()
                .map(|item| V1Definition {
                    name: item.name,
                    default: item.default,
                    description: item.description,
                    command: item.command,
                })
                .collect(),
        }
    })
}

/// All command definitions in TypeScript order.
pub fn definitions() -> &'static [Definition] {
    &table().commands
}

/// The definition of one command, if it exists.
pub fn definition(name: &str) -> Option<&'static Definition> {
    table().commands.iter().find(|item| item.name == name)
}

/// The key of the leader token when no override sets it.
pub fn leader_default() -> &'static str {
    &table().leader
}

/// All option names of the previous config format, in TypeScript order.
pub fn v1_definitions() -> &'static [V1Definition] {
    &table().v1
}
