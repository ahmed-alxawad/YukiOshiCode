//! Reasoning summaries and raw reasoning text. A provider sends both channels for one item, and
//! the stream keeps one live block per summary part, so a late final for either channel corrects
//! the saved text without repeating it.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::stream::ResponsesDecoder;
use crate::event::Event;
use crate::types::Native;

/// Where a summary part stands in the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    CanConclude,
    Concluded,
}

/// Which channel a final text came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Raw,
    Summary,
}

/// One reasoning item while it streams.
#[derive(Debug, Clone, Default)]
pub struct ReasoningItem {
    pub encrypted: Option<String>,
    /// Keyed by the wire's `summary_index`.
    pub parts: BTreeMap<u64, Status>,
    pub summary: Option<String>,
    /// Raw text by content index; `Some` once the raw channel has spoken.
    pub raw: Option<BTreeMap<u64, String>>,
    pub final_channel: Option<Channel>,
    pub corrected: bool,
}

/// The item's reasoning text, in the order the stream sent it.
fn join(parts: &[&str]) -> String {
    parts.join("\n\n")
}

/// Joins the parts when any of them has text; `None` otherwise.
fn join_present(parts: &[Option<String>]) -> Option<String> {
    let any = parts.iter().flatten().any(|part| !part.is_empty());
    any.then(|| join(&parts.iter().flatten().map(String::as_str).collect::<Vec<_>>()))
}

/// The text a reasoning item has so far, preferring what the stream finished with.
pub fn text_of_item(item: Option<&ReasoningItem>, content: Option<String>) -> Option<String> {
    if content.is_some() {
        return content;
    }
    let item = item?;
    let Some(raw) = &item.raw else {
        return item.corrected.then(|| item.summary.clone()).flatten();
    };
    if let Some(summary) = item.summary.as_ref().filter(|s| !s.is_empty())
        && item.final_channel != Some(Channel::Raw)
    {
        return Some(summary.clone());
    }
    let parts: Vec<&str> = raw.values().map(String::as_str).collect();
    let has_summary = item.summary.as_deref().is_some_and(|s| !s.is_empty());
    (has_summary || item.corrected || parts.len() > 1).then(|| join(&parts))
}

impl ResponsesDecoder {
    /// The provider data a reasoning block carries: its item id and the encrypted content.
    pub(super) fn reasoning_native(&self, item_id: &str, encrypted: Option<&str>) -> Native {
        self.native(json!({
            "itemId": item_id,
            "reasoningEncryptedContent": encrypted,
        }))
    }

    /// The provider data of a reasoning item, for the blocks that end it.
    pub(super) fn item_native(&self, item_id: &str) -> Native {
        self.native(json!({ "itemId": item_id }))
    }

    /// A reasoning delta, for one summary part or for the raw text.
    pub(super) fn reasoning_text_event(
        &mut self,
        event: &Value,
        item_id: &str,
        out: &mut Vec<Event>,
    ) {
        let kind = super::stream::kind_of(event);
        let done = kind.ends_with(".done");
        let text_field = if done { "text" } else { "delta" };
        let Some(text) = event.get(text_field).and_then(Value::as_str) else {
            return;
        };
        if !self.reasoning_items.contains_key(item_id) {
            return;
        }
        if text.is_empty() && kind != "response.reasoning_text.done" {
            return;
        }
        let raw = kind == "response.reasoning_text.delta" || kind == "response.reasoning_text.done";
        let index =
            if raw { 0 } else { event.get("summary_index").and_then(Value::as_u64).unwrap_or(0) };
        let concluded = self.reasoning_items.get(item_id).and_then(|i| i.parts.get(&index))
            == Some(&Status::Concluded);
        if concluded {
            return;
        }
        self.start_summary_part(item_id, index, out);
        let content = event.get("content_index").and_then(Value::as_u64).unwrap_or(0);
        let Some(current) = self.reasoning_items.get(item_id) else {
            return;
        };
        let previous: Option<String> = if raw {
            current.raw.as_ref().and_then(|r| r.get(&content)).cloned()
        } else {
            current.summary.clone()
        };
        if text.is_empty() && previous.is_none() {
            return;
        }
        let other_present = if raw { current.summary.is_some() } else { current.raw.is_some() };
        let emit = !done || (previous.is_none() && !other_present);
        let corrected = current.corrected || (!emit && previous.as_deref() != Some(text));
        let value = if done {
            text.to_owned()
        } else {
            let mut joined = previous.unwrap_or_default();
            joined.push_str(text);
            joined
        };
        let final_channel = if !done || current.final_channel == Some(Channel::Summary) {
            current.final_channel
        } else if raw {
            Some(Channel::Raw)
        } else {
            Some(Channel::Summary)
        };
        let mut next = current.clone();
        if raw {
            next.raw.get_or_insert_with(BTreeMap::new).insert(content, value);
        } else {
            next.summary = Some(value);
        }
        next.final_channel = final_channel;
        next.corrected = corrected;
        self.reasoning_items.insert(item_id.to_owned(), next);
        if emit && !text.is_empty() {
            self.delta_reasoning(out, &format!("{item_id}:{index}"), text);
        }
    }

    /// Starts summary part `index` of an item, closing the parts before it.
    pub(super) fn start_summary_part(&mut self, item_id: &str, index: u64, out: &mut Vec<Event>) {
        let Some(item) = self.reasoning_items.get(item_id) else {
            return;
        };
        if index == 0 || item.parts.contains_key(&index) {
            return;
        }
        let open: Vec<u64> =
            item.parts.iter().filter(|(_, s)| **s != Status::Concluded).map(|(k, _)| *k).collect();
        let closing_text = (item.raw.is_some() || item.corrected)
            .then(|| item.summary.clone().unwrap_or_default());
        let encrypted = item.encrypted.clone();
        let mut parts: BTreeMap<u64, Status> =
            item.parts.keys().map(|key| (*key, Status::Concluded)).collect();
        parts.insert(index, Status::Active);
        for key in open {
            let native = self.item_native(item_id);
            self.close_reasoning(
                out,
                &format!("{item_id}:{key}"),
                Some(native),
                closing_text.clone(),
            );
        }
        let native = self.reasoning_native(item_id, encrypted.as_deref());
        self.open_reasoning(out, &format!("{item_id}:{index}"), Some(native));
        self.reasoning_items.insert(
            item_id.to_owned(),
            ReasoningItem { encrypted, parts, ..ReasoningItem::default() },
        );
    }

    /// A summary part finished streaming; it may conclude once the next one starts.
    pub(super) fn summary_part_done(&mut self, item_id: &str, index: u64) {
        let Some(item) = self.reasoning_items.get_mut(item_id) else {
            return;
        };
        if item.parts.get(&index) == Some(&Status::Active) {
            item.parts.insert(index, Status::CanConclude);
        }
    }

    /// A reasoning item was added: its first summary part opens.
    pub(super) fn reasoning_added(&mut self, item: &Value, out: &mut Vec<Event>) {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            return;
        };
        if self.reasoning_items.contains_key(id) {
            return;
        }
        let encrypted = item.get("encrypted_content").and_then(Value::as_str).map(str::to_owned);
        let native = self.reasoning_native(id, encrypted.as_deref());
        self.open_reasoning(out, &format!("{id}:0"), Some(native));
        self.reasoning_items.insert(
            id.to_owned(),
            ReasoningItem {
                encrypted,
                parts: BTreeMap::from([(0, Status::Active)]),
                ..ReasoningItem::default()
            },
        );
    }

    /// A reasoning item is done: its open parts end with the text it finished with.
    pub(super) fn reasoning_done(&mut self, item: &Value, out: &mut Vec<Event>) {
        let Some(id) = item.get("id").and_then(Value::as_str) else {
            return;
        };
        let encrypted = item.get("encrypted_content").and_then(Value::as_str).map(str::to_owned);
        let native = self.reasoning_native(id, encrypted.as_deref());
        let summary: Vec<Option<String>> =
            array_of(item, "summary").iter().map(|part| part_text(part, "summary_text")).collect();
        let content: Vec<String> = array_of(item, "content")
            .iter()
            .filter_map(|part| part_text(part, "reasoning_text"))
            .collect();
        let state = self.reasoning_items.get(id).cloned();
        let content_text = join_present(&content.into_iter().map(Some).collect::<Vec<_>>());
        let item_text =
            join_present(&summary).or_else(|| text_of_item(state.as_ref(), content_text));
        let Some(state) = state else {
            self.lifecycle.start();
            out.push(Event::ReasoningStart { id: id.to_owned(), native: Some(native.clone()) });
            out.push(Event::ReasoningEnd {
                id: id.to_owned(),
                text: item_text,
                native: Some(native),
            });
            return;
        };
        let count = state.parts.len();
        for (index, status) in &state.parts {
            if *status == Status::Concluded {
                continue;
            }
            let final_text = if count == 1 {
                item_text.clone()
            } else {
                summary
                    .get(*index as usize)
                    .cloned()
                    .flatten()
                    .filter(|s| !s.is_empty())
                    .or_else(|| item_text_of(&state))
            };
            self.close_reasoning(out, &format!("{id}:{index}"), Some(native.clone()), final_text);
        }
        self.reasoning_items.remove(id);
    }

    /// At the end of a response, open summary parts close with the text they have.
    pub(super) fn reconcile_reasoning(&mut self, out: &mut Vec<Event>) {
        let items: Vec<(String, ReasoningItem)> =
            self.reasoning_items.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        for (id, item) in items {
            let Some(text) = text_of_item(Some(&item), None) else {
                continue;
            };
            for (index, status) in &item.parts {
                if *status != Status::Concluded {
                    self.close_reasoning(out, &format!("{id}:{index}"), None, Some(text.clone()));
                }
            }
        }
    }
}

fn item_text_of(state: &ReasoningItem) -> Option<String> {
    text_of_item(Some(state), None)
}

fn array_of<'a>(item: &'a Value, key: &str) -> &'a [Value] {
    item.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default()
}

/// The text of a summary or reasoning part of the given type.
fn part_text(part: &Value, kind: &str) -> Option<String> {
    if part.get("type").and_then(Value::as_str) != Some(kind) {
        return None;
    }
    part.get("text").and_then(Value::as_str).map(str::to_owned)
}
