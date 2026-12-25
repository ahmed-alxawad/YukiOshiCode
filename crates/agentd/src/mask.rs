//! Masks secrets before anything is written. The patterns are data (`secrets.json`), carried over
//! from `packages/core/src/redact.ts`; the two have to be kept in step.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use regex::Regex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use yukioshi_agent_protocol::{
    Event, EventBody, JobId, JobRecord, Millis, Retention, Store, StoreError,
};

const PATTERNS: &str = include_str!("secrets.json");
/// The named groups of a rule that hold the secret.
const GROUPS: [&str; 3] = ["s", "s2", "s3"];
/// Top fields of an event or request that name things and hold no text of anyone.
const NAMES: [&str; 5] = ["type", "id", "path", "native_session_id", "state"];

#[derive(Deserialize)]
struct Patterns {
    secret_key: String,
    rules: Vec<Pattern>,
}

#[derive(Deserialize)]
struct Pattern {
    kind: String,
    regex: String,
    not_starting: Vec<String>,
}

pub struct Masker {
    secret_key: Regex,
    rules: Vec<(Pattern, Regex)>,
}

impl Masker {
    pub fn new() -> Result<Self, String> {
        let broken = |error: &dyn std::fmt::Display| format!("the secret patterns: {error}");
        let patterns: Patterns = serde_json::from_str(PATTERNS).map_err(|e| broken(&e))?;
        let secret_key = Regex::new(&patterns.secret_key).map_err(|e| broken(&e))?;
        let mut rules = Vec::new();
        for pattern in patterns.rules {
            let regex = Regex::new(&pattern.regex).map_err(|e| broken(&e))?;
            rules.push((pattern, regex));
        }
        Ok(Self { secret_key, rules })
    }

    pub fn text(&self, text: &str) -> String {
        let mut masked = text.to_owned();
        for (pattern, regex) in &self.rules {
            let spans: Vec<_> = regex
                .captures_iter(&masked)
                .filter_map(|found| GROUPS.iter().find_map(|group| found.name(group)))
                .filter(|s| !pattern.not_starting.iter().any(|no| s.as_str().starts_with(no)))
                .map(|secret| secret.range())
                .collect();
            // From the back, so that the earlier ranges stay right.
            for span in spans.into_iter().rev() {
                masked.replace_range(span, &format!("[REDACTED:{}]", pattern.kind));
            }
        }
        masked
    }

    fn value(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.text(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.value(item)),
            Value::Object(fields) => {
                fields.iter_mut().for_each(|(key, field)| self.field(key, field));
            }
            _ => {}
        }
    }

    fn field(&self, key: &str, value: &mut Value) {
        match value {
            // Whatever its shape, a string under such a key is a secret.
            Value::String(text) if text.len() >= 4 && self.secret_key.is_match(key) => {
                *text = "[REDACTED:secret]".into();
            }
            _ => self.value(value),
        }
    }

    /// The names at the top stay. Deeper down anything can hold anything.
    fn part<T: Serialize + DeserializeOwned>(&self, part: &T) -> Result<T, StoreError> {
        let unreadable = |error| StoreError::Io(std::io::Error::other(error));
        let mut value = serde_json::to_value(part).map_err(unreadable)?;
        match &mut value {
            Value::Object(fields) => {
                for (key, field) in fields {
                    if !NAMES.contains(&key.as_str()) {
                        self.field(key, field);
                    }
                }
            }
            other => self.value(other),
        }
        serde_json::from_value(value).map_err(unreadable)
    }

    /// Only the fields with text in them: a masked folder or session id could not be resumed.
    fn record(&self, record: &JobRecord) -> Result<JobRecord, StoreError> {
        let mut record = record.clone();
        let mask = |text: &mut Option<String>| *text = text.as_deref().map(|t| self.text(t));
        mask(&mut record.info.title);
        mask(&mut record.info.error);
        mask(&mut record.spec.title);
        let task = self.text(&record.spec.prompt);
        record.prompt_masked = Some(task != record.spec.prompt);
        record.spec.prompt = task;
        for request in &mut record.info.requests {
            *request = self.part(request)?;
        }
        if let Some(schema) = &mut record.spec.output_schema {
            self.value(schema);
        }
        Ok(record)
    }
}

/// A store that never sees a secret.
pub struct MaskingStore<S> {
    inner: S,
    masker: Arc<Masker>,
    /// Streamed text of each job that is not complete yet, and whether it is inside a key.
    in_key: Mutex<HashMap<JobId, KeyScan>>,
}

/// The longest unfinished row kept between chunks. A header is far shorter.
const ROW_CAP: usize = 4096;
const KEY_MARK: &str = "[REDACTED:private-key]\n";

#[derive(Default)]
struct KeyScan {
    inside: bool,
    /// The row that the last chunk ended in, without its end of line.
    row: String,
}

impl KeyScan {
    fn push(&mut self, piece: &str) {
        self.row.push_str(piece);
        if self.row.len() > ROW_CAP {
            let mut cut = self.row.len() - ROW_CAP;
            while !self.row.is_char_boundary(cut) {
                cut += 1;
            }
            self.row.drain(..cut);
        }
    }

    fn is_idle(&self) -> bool {
        !self.inside && self.row.is_empty()
    }
}

/// A PEM header or footer of a private key: it ends the row, so prose that quotes one is not one.
fn key_marker(row: &str, word: &str) -> bool {
    let needle = format!("-----{word} ");
    let Some(at) = row.find(&needle) else { return false };
    let tail = row[at + needle.len()..].trim_end();
    tail.contains("PRIVATE KEY") && tail.ends_with("-----")
}

/// Text that cannot be a line of a key: several words after a file viewer's line number, a diff
/// or quote mark, or a `name:` label.
fn reads_as_prose(row: &str) -> bool {
    if key_marker(row, "BEGIN") || key_marker(row, "END") {
        return false;
    }
    let text = row.trim_start_matches(|c: char| "+-> \t\"'|".contains(c));
    let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let label = !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit())
        || first.ends_with(':')
        || first.ends_with('|');
    let words = if label { rest } else { text };
    words.split_whitespace().count() >= 2
}

impl<S: Store> MaskingStore<S> {
    pub fn new(inner: S, masker: Arc<Masker>) -> Self {
        Self { inner, masker, in_key: Mutex::default() }
    }

    /// Streamed lines arrive one by one, so a key block has to be followed across events. True
    /// when `line` continues one.
    /// Replaces the rows of a private key in a chunk of streamed text. Rows are judged whole, so
    /// a chunk may end anywhere: an unfinished row waits for the next chunk.
    fn hide_keys(&self, job: &str, chunk: &str) -> String {
        let Ok(mut all) = self.in_key.lock() else { return KEY_MARK.into() };
        let scan = all.entry(job.to_owned()).or_default();
        let mut out = String::new();
        let mut hidden = false;
        for piece in chunk.split_inclusive('\n') {
            scan.push(piece);
            let whole = piece.ends_with('\n');
            let row = scan.row.trim_end().to_owned();
            if !scan.inside {
                if !whole {
                    out.push_str(piece);
                    hidden = false;
                    continue;
                }
                scan.row.clear();
                if key_marker(&row, "BEGIN") {
                    scan.inside = true;
                    hide_run(&mut out, &mut hidden);
                } else {
                    out.push_str(piece);
                    hidden = false;
                }
            } else if whole && key_marker(&row, "END") {
                scan.inside = false;
                scan.row.clear();
                hide_run(&mut out, &mut hidden);
            } else if reads_as_prose(&row) {
                scan.inside = false;
                out.push_str(&scan.row);
                hidden = false;
                scan.row.clear();
            } else if whole {
                scan.row.clear();
                hide_run(&mut out, &mut hidden);
            }
        }
        if scan.is_idle() {
            all.remove(job);
        }
        out
    }
}

fn hide_run(out: &mut String, hidden: &mut bool) {
    if !*hidden {
        out.push_str(KEY_MARK);
        *hidden = true;
    }
}

impl<S: Store> Store for MaskingStore<S> {
    fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
        self.inner.load()
    }

    fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        self.inner.save(&self.masker.record(record)?)
    }

    fn append(&self, event: &Event) -> Result<(), StoreError> {
        let hidden = match &event.body {
            EventBody::Text { delta } => {
                EventBody::Text { delta: self.hide_keys(&event.job, delta) }
            }
            EventBody::Thinking { delta } => {
                EventBody::Thinking { delta: self.hide_keys(&event.job, delta) }
            }
            other => other.clone(),
        };
        let body: EventBody = self.masker.part(&hidden)?;
        self.inner.append(&Event {
            seq: event.seq,
            job: event.job.clone(),
            time: event.time,
            parent_tool: event.parent_tool.clone(),
            body,
        })
    }

    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
        self.inner.events(job, after, limit)
    }

    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError> {
        self.inner.sweep(keep, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_shapes_of_secrets_are_masked() {
        let masker = Masker::new().unwrap();
        // Made up, and put together here so that no scanner takes this file for a leak.
        let fake = "abcdefghij".repeat(4);
        let cases = [
            format!("key ghp_{}", &fake[..36]),
            format!("sk-ant-{fake}"),
            format!("export API_TOKEN={fake}"),
            format!("run --password {fake}"),
            format!("Authorization: Bearer {fake}"),
            format!("postgres://me:{fake}@host/db"),
            format!("{{\"client_secret\": \"{fake}\"}}"),
            format!("curl -u me:{fake} x"),
            format!("-----BEGIN RSA PRIVATE KEY-----\n{fake}\n-----END RSA PRIVATE KEY-----"),
        ];
        for case in &cases {
            let masked = masker.text(case);
            assert!(masked.contains("[REDACTED:") && !masked.contains(&fake[..20]), "{masked}");
        }
    }

    #[test]
    fn references_and_plain_text_stay() {
        let masker = Masker::new().unwrap();
        for text in ["run TOKEN=$OTHER_TOKEN now", "the password is wrong", "git log -p src"] {
            assert_eq!(masker.text(text), text);
        }
    }

    #[test]
    fn a_secret_key_in_a_tool_input_is_masked() {
        let masker = Masker::new().unwrap();
        let mut input = serde_json::json!({"password": "hunter22", "path": "a"});
        masker.value(&mut input);
        assert_eq!(input, serde_json::json!({"password": "[REDACTED:secret]", "path": "a"}));

        let body = EventBody::Tool(
            serde_json::from_value(serde_json::json!({
                "id": "t", "name": "x", "title": null, "status": "done", "output": null,
                "input": {"state": {"token": "abcdefgh"}, "id": {"password": "abcdefgh"}},
            }))
            .unwrap(),
        );
        let masked = serde_json::to_string(&masker.part(&body).unwrap()).unwrap();
        assert!(!masked.contains("abcdefgh"), "{masked}");
    }

    #[test]
    fn the_record_says_whether_its_task_had_a_secret() {
        let masker = Masker::new().unwrap();
        // Made up, and put together here so that no scanner takes this file for a leak.
        let fake = "abcdefghij".repeat(4);
        let record = |prompt: &str| -> JobRecord {
            serde_json::from_value(serde_json::json!({
                "info": {
                    "id": "j", "client_id": null, "title": null, "agent": "claude", "model": null,
                    "state": "idle", "cwd": "/work", "worktree": null, "parent": null,
                    "native_session_id": null, "created": 1, "updated": 1, "last_seq": 0,
                    "turns": 0, "restarts": 0, "held_until": null, "error": null
                },
                "spec": { "prompt": prompt, "cwd": "/work" }
            }))
            .unwrap()
        };
        let masked = masker.record(&record(&format!("use sk-ant-{fake}"))).unwrap();
        assert_eq!(masked.prompt_masked, Some(true));
        assert!(!masked.spec.prompt.contains(&fake[..20]), "{}", masked.spec.prompt);
        let plain = masker.record(&record("see [REDACTED:token] in the log")).unwrap();
        assert_eq!(plain.prompt_masked, Some(false));
    }

    #[derive(Default, Clone)]
    struct Kept(Arc<Mutex<Vec<String>>>);

    impl Store for Kept {
        fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
            Ok((Vec::new(), 0))
        }
        fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
            self.0.lock().unwrap().push(serde_json::to_string(record).unwrap());
            Ok(())
        }
        fn append(&self, event: &Event) -> Result<(), StoreError> {
            self.0.lock().unwrap().push(serde_json::to_string(event).unwrap());
            Ok(())
        }
        fn events(&self, _: &str, _: u64, _: usize) -> Result<Vec<Event>, StoreError> {
            Ok(Vec::new())
        }
        fn sweep(&self, _: &Retention, _: Millis) -> Result<Vec<JobId>, StoreError> {
            Ok(Vec::new())
        }
    }

    #[test]
    fn a_key_streamed_line_by_line_never_reaches_the_store() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        let lines = [
            "-----BEGIN PRIVATE KEY-----\n",
            "c2VjcmV0\n",
            "-----END PRIVATE KEY-----\n",
            "after\n",
        ];
        for (seq, line) in lines.iter().enumerate() {
            let body = EventBody::Text { delta: (*line).into() };
            let seq = seq as u64;
            let event = Event { seq, job: "j".into(), time: 0, parent_tool: None, body };
            store.append(&event).unwrap();
        }
        let written = kept.0.lock().unwrap().join("\n");
        assert!(!written.contains("c2VjcmV0") && written.contains("after"), "{written}");
    }

    /// The text of all stored events, without the event framing.
    fn stored_text(kept: &Kept) -> String {
        let events = kept.0.lock().unwrap();
        events
            .iter()
            .filter_map(|json| serde_json::from_str::<Value>(json).ok())
            .filter_map(|event| event["delta"].as_str().map(str::to_owned))
            .collect()
    }

    fn append_chunks(store: &MaskingStore<Kept>, job: &str, chunks: &[&str]) {
        for (seq, chunk) in chunks.iter().enumerate() {
            let body = EventBody::Text { delta: (*chunk).into() };
            let event =
                Event { seq: seq as u64, job: job.into(), time: 0, parent_tool: None, body };
            store.append(&event).unwrap();
        }
    }

    #[test]
    fn a_key_body_in_the_header_chunk_never_reaches_the_store() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(
            &store,
            "j",
            &["-----BEGIN PRIVATE KEY-----\nc2VjcmV0\n", "-----END PRIVATE KEY-----\n"],
        );
        let written = kept.0.lock().unwrap().join("\n");
        assert!(!written.contains("c2VjcmV0"), "{written}");
    }

    #[test]
    fn a_header_mentioned_in_prose_does_not_hide_the_rest_of_the_job() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(
            &store,
            "j",
            &["Use the -----BEGIN PRIVATE KEY----- header.\n", "The next answer stays.\n"],
        );
        let written = kept.0.lock().unwrap().join("\n");
        assert!(written.contains("The next answer stays."), "{written}");
    }

    /// Row prefixes that a file viewer, diff, quote, grep or config file puts in front of a key.
    const PREFIXES: [&str; 10] =
        ["", "  1\t", "1: ", "1| ", "+", "> ", "id_rsa:", "key: \"", "KEY='", "2\t"];

    fn key_rows(prefix: &str) -> Vec<String> {
        vec![
            format!("{prefix}-----BEGIN PRIVATE KEY-----\n"),
            format!("{prefix}c2VjcmV0\n"),
            format!("{prefix}-----END PRIVATE KEY-----\n"),
            "after the key\n".into(),
        ]
    }

    #[test]
    fn a_key_behind_any_prefix_stays_hidden_row_by_row() {
        for prefix in PREFIXES {
            let kept = Kept::default();
            let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
            let rows = key_rows(prefix);
            let chunks: Vec<&str> = rows.iter().map(String::as_str).collect();
            append_chunks(&store, "j", &chunks);
            let written = kept.0.lock().unwrap().join("\n");
            assert!(
                !written.contains("c2VjcmV0") && written.contains("after the key"),
                "{prefix:?}: {written}"
            );
        }
    }

    #[test]
    fn a_key_behind_any_prefix_stays_hidden_in_one_chunk() {
        for prefix in PREFIXES {
            let kept = Kept::default();
            let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
            let text = key_rows(prefix).concat();
            append_chunks(&store, "j", &[&text]);
            let written = kept.0.lock().unwrap().join("\n");
            assert!(
                !written.contains("c2VjcmV0") && written.contains("after the key"),
                "{prefix:?}: {written}"
            );
        }
    }

    #[test]
    fn a_key_cut_at_any_byte_stays_hidden() {
        let text = key_rows("1: ").concat();
        for cut in 1..text.len() {
            let kept = Kept::default();
            let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
            append_chunks(&store, "j", &[&text[..cut], &text[cut..]]);
            let written = stored_text(&kept);
            assert!(
                !written.contains("c2VjcmV0") && written.contains("after the key"),
                "cut {cut}: {written}"
            );
        }
    }

    #[test]
    fn an_encrypted_key_keeps_its_headers_hidden() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(
            &store,
            "j",
            &[
                "-----BEGIN RSA PRIVATE KEY-----\n",
                "Proc-Type: 4,ENCRYPTED\n",
                "DEK-Info: AES-128-CBC,0123456789ABCDEF\n",
                "\n",
                "c2VjcmV0\n",
                "-----END RSA PRIVATE KEY-----\n",
                "after the key\n",
            ],
        );
        let written = kept.0.lock().unwrap().join("\n");
        assert!(
            !written.contains("c2VjcmV0")
                && !written.contains("DEK-Info")
                && !written.contains("Proc-Type"),
            "{written}"
        );
        assert!(written.contains("after the key"), "{written}");
    }

    #[test]
    fn a_header_at_the_end_of_a_prose_row_hides_until_normal_text() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(
            &store,
            "j",
            &[
                "Here is the key: -----BEGIN PRIVATE KEY-----\n",
                "c2VjcmV0\n",
                "1: The next answer stays.\n",
            ],
        );
        let written = kept.0.lock().unwrap().join("\n");
        assert!(
            !written.contains("c2VjcmV0") && written.contains("The next answer stays."),
            "{written}"
        );
    }

    #[test]
    fn a_record_keeps_what_a_resume_needs() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        let token = format!("ghp_{}", "a1".repeat(18));
        let record: JobRecord = serde_json::from_value(serde_json::json!({
            "info": {"id": "j", "client_id": null, "title": token, "agent": "claude",
                "model": null, "state": "queued", "cwd": "/work/token=abcdefgh", "worktree": null,
                "parent": null, "native_session_id": "n-1", "created": 0, "updated": 0,
                "last_seq": 0, "turns": 0, "restarts": 0, "held_until": null, "error": null},
            "spec": {"client_id": null, "prompt": format!("use {token}"),
                "cwd": "/work/token=abcdefgh", "model": null, "effort": null,
                "output_schema": null, "parent": null, "resume": null, "title": null},
        }))
        .unwrap();
        store.save(&record).unwrap();
        let written = kept.0.lock().unwrap().join("");
        assert!(!written.contains(&token), "{written}");
        assert!(written.contains("/work/token=abcdefgh") && written.contains("n-1"));
    }
}
