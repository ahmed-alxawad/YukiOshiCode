//! Masks secrets before anything is written. The patterns are data (`secrets.json`), carried over
//! from `packages/core/src/redact.ts`; the two have to be kept in step.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
};

use regex::Regex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use yukioshi_agent_protocol::{
    Event, EventBody, JobId, JobRecord, Millis, PageQuery, Retention, SessionMemory, Store,
    StoreError, SweepMark,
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
    streams: Mutex<HashMap<JobId, Stream>>,
}

/// Streamed text of one job that is not written yet. See `release`.
#[derive(Default)]
struct Stream {
    /// The last text event, held because its last word may continue in the next chunk. It keeps
    /// its own sequence number, which nothing else has used.
    pending: Option<Event>,
    keys: KeyScan,
}

/// The most text held back for a word that is not finished. A longer word is written as it is.
const HOLD_CAP: usize = 8 * 1024;

/// The longest unfinished row kept between chunks. A header is far shorter.
const ROW_CAP: usize = 4096;
const KEY_MARK: &str = "[REDACTED:private-key]\n";

#[derive(Default, Clone)]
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
        Self { inner, masker, streams: Mutex::default() }
    }

    /// The event as it is stored, with its secrets masked. `keys` is the key scan that goes on
    /// with it: a copy is enough to read an event that is not written yet.
    fn masked(&self, keys: &mut KeyScan, event: &Event) -> Result<Event, StoreError> {
        let body = match &event.body {
            EventBody::Text { delta } => EventBody::Text { delta: hide_keys(keys, delta) },
            EventBody::Thinking { delta } => EventBody::Thinking { delta: hide_keys(keys, delta) },
            other => other.clone(),
        };
        let body: EventBody = self.masker.part(&body)?;
        Ok(Event {
            seq: event.seq,
            job: event.job.clone(),
            time: event.time,
            parent_tool: event.parent_tool.clone(),
            body,
        })
    }

    fn write(&self, keys: &mut KeyScan, event: &Event) -> Result<(), StoreError> {
        self.inner.append(&self.masked(keys, event)?)
    }
}

/// The text of a text or thinking event.
fn text_of(event: &Event) -> Option<&str> {
    match &event.body {
        EventBody::Text { delta } | EventBody::Thinking { delta } => Some(delta),
        _ => None,
    }
}

fn same_kind(a: &Event, b: &Event) -> bool {
    matches!(
        (&a.body, &b.body),
        (EventBody::Text { .. }, EventBody::Text { .. })
            | (EventBody::Thinking { .. }, EventBody::Thinking { .. })
    )
}

/// The same event with other text. Only text events are passed in.
fn with_text(event: &Event, delta: String) -> Event {
    let body = match &event.body {
        EventBody::Thinking { .. } => EventBody::Thinking { delta },
        _ => EventBody::Text { delta },
    };
    Event {
        seq: event.seq,
        job: event.job.clone(),
        time: event.time,
        parent_tool: event.parent_tool.clone(),
        body,
    }
}

/// The byte after the last whitespace: text before it ends in a whole word. A longer unfinished
/// word is released whole, so that holding back stays bounded.
fn boundary(text: &str) -> usize {
    let after_space = text
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
        .map_or(0, |(at, c)| at + c.len_utf8());
    if text.len() - after_space > HOLD_CAP { text.len() } else { after_space }
}

/// What the store writes for one event, in order. A token can be split over two events, so the
/// last word of streamed text is held until the next event shows whether it goes on. Every event
/// keeps its own sequence number: a held event is written only before a newer one, and it has no
/// number of its own that a newer event could have taken.
fn release(stream: &mut Stream, event: Event) -> Vec<Event> {
    let Some(delta) = text_of(&event).map(str::to_owned) else {
        let mut writes: Vec<Event> = stream.pending.take().into_iter().collect();
        writes.push(event);
        return writes;
    };
    let held = match stream.pending.take() {
        Some(held) if same_kind(&held, &event) => held,
        other => {
            let mut writes: Vec<Event> = other.into_iter().collect();
            if boundary(&delta) == delta.len() {
                writes.push(event);
            } else {
                stream.pending = Some(event);
            }
            return writes;
        }
    };
    let joined = format!("{}{delta}", text_of(&held).unwrap_or_default());
    let cut = boundary(&joined);
    let mut writes = vec![with_text(&held, joined[..cut].to_owned())];
    if cut == joined.len() {
        writes.push(with_text(&event, String::new()));
    } else {
        stream.pending = Some(with_text(&event, joined[cut..].to_owned()));
    }
    writes
}

/// Replaces the rows of a private key in a chunk of streamed text. Rows are judged whole, so a
/// chunk may end anywhere: an unfinished row waits for the next chunk.
fn hide_keys(scan: &mut KeyScan, chunk: &str) -> String {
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
    out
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

    fn masked_text(&self, text: &str) -> String {
        self.masker.text(text)
    }

    fn page(&self, query: &PageQuery) -> Result<Vec<JobRecord>, StoreError> {
        self.inner.page(query)
    }

    fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        self.inner.save(&self.masker.record(record)?)
    }

    fn append(&self, event: &Event) -> Result<(), StoreError> {
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        let stream = streams.entry(event.job.clone()).or_default();
        for write in release(stream, event.clone()) {
            self.write(&mut stream.keys, &write)?;
        }
        if stream.pending.is_none() && stream.keys.is_idle() {
            streams.remove(&event.job);
        }
        Ok(())
    }

    /// A held event is newer than every stored event of its job. A reader must see it, or the
    /// reader's position would move past it for good.
    fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
        let mut events = self.inner.events(job, after, limit)?;
        let streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(stream) = streams.get(job)
            && let Some(held) = &stream.pending
            && held.seq > after
            && events.len() < limit
        {
            let mut keys = stream.keys.clone();
            events.push(self.masked(&mut keys, held)?);
        }
        Ok(events)
    }

    fn release_held(&self) -> Result<(), StoreError> {
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        for stream in streams.values_mut() {
            if let Some(held) = stream.pending.take() {
                self.write(&mut stream.keys, &held)?;
            }
        }
        // Nothing comes after the shutdown, so no scan is needed any more.
        streams.clear();
        Ok(())
    }

    fn sweep(&self, keep: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError> {
        let swept = self.inner.sweep(keep, now)?;
        // A stream that ended inside a key is never idle, so its scan would stay in memory.
        let mut streams = self.streams.lock().unwrap_or_else(PoisonError::into_inner);
        for job in &swept {
            streams.remove(job);
        }
        Ok(swept)
    }

    fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
        self.inner.sessions()
    }

    fn save_sessions(&self, sessions: &[SessionMemory]) -> Result<(), StoreError> {
        self.inner.save_sessions(sessions)
    }

    fn queue_paused(&self) -> Result<bool, StoreError> {
        self.inner.queue_paused()
    }

    fn save_queue_paused(&self, paused: bool) -> Result<(), StoreError> {
        self.inner.save_queue_paused(paused)
    }

    fn usage_notices(&self) -> Result<Vec<String>, StoreError> {
        self.inner.usage_notices()
    }

    fn save_usage_notices(&self, keys: &[String]) -> Result<(), StoreError> {
        self.inner.save_usage_notices(keys)
    }

    fn sweep_mark(&self) -> Result<Option<SweepMark>, StoreError> {
        self.inner.sweep_mark()
    }

    fn save_sweep_mark(&self, mark: SweepMark) -> Result<(), StoreError> {
        self.inner.save_sweep_mark(mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yukioshi_agent_protocol::Level;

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
            // The job that the test below sweeps away.
            Ok(vec!["j".into()])
        }
        fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
            Ok(Vec::new())
        }
        fn save_sessions(&self, _: &[SessionMemory]) -> Result<(), StoreError> {
            Ok(())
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

    #[test]
    fn a_swept_job_leaves_no_key_scan_behind() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept, Arc::new(Masker::new().unwrap()));
        // The stream ends inside a key, so its scan stays open until the job is swept.
        let body = EventBody::Text { delta: "-----BEGIN PRIVATE KEY-----\n".into() };
        store.append(&Event { seq: 0, job: "j".into(), time: 0, parent_tool: None, body }).unwrap();
        assert!(store.streams.lock().unwrap().contains_key("j"));
        let keep = Retention { finished_jobs: 0, finished_days: 0, log_bytes_per_job: 0 };
        store.sweep(&keep, 0).unwrap();
        assert!(store.streams.lock().unwrap().is_empty());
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

    /// Stored text of one job, with each event's sequence number, in the order written.
    fn stored_pieces(kept: &Kept) -> Vec<(u64, String)> {
        let events = kept.0.lock().unwrap();
        events
            .iter()
            .filter_map(|json| serde_json::from_str::<Value>(json).ok())
            .map(|event| {
                let text = event["delta"].as_str().unwrap_or_default().to_owned();
                (event["seq"].as_u64().unwrap_or_default(), text)
            })
            .collect()
    }

    /// Stored text with the sequence numbers left out, for checks on what a reader sees.
    fn stored_all(kept: &Kept) -> String {
        stored_pieces(kept).into_iter().map(|(_, text)| text).collect()
    }

    #[test]
    fn a_token_split_at_any_byte_is_masked_in_every_position() {
        let token = "token ghp_abcdefghijklmnopqrstuvwxyz0123456789 end\n";
        let masker = Arc::new(Masker::new().unwrap());
        for cut in 1..token.len() {
            let kept = Kept::default();
            let store = MaskingStore::new(kept.clone(), masker.clone());
            append_chunks(&store, "j", &[&token[..cut], &token[cut..]]);
            let written = stored_all(&kept);
            assert!(!written.contains("abcdefghij"), "cut at {cut}: {written}");
            assert!(written.ends_with("end\n"), "cut at {cut}: {written}");
        }
    }

    #[test]
    fn a_key_split_at_any_byte_is_hidden_in_every_position() {
        let key = "-----BEGIN PRIVATE KEY-----\nc2VjcmV0\n-----END PRIVATE KEY-----\nafter\n";
        let masker = Arc::new(Masker::new().unwrap());
        for cut in 1..key.len() {
            let kept = Kept::default();
            let store = MaskingStore::new(kept.clone(), masker.clone());
            append_chunks(&store, "j", &[&key[..cut], &key[cut..]]);
            let written = stored_all(&kept);
            assert!(!written.contains("c2VjcmV0"), "cut at {cut}: {written}");
            assert!(written.ends_with("after\n"), "cut at {cut}: {written}");
        }
    }

    #[test]
    fn a_split_token_is_masked_across_three_chunks() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(&store, "j", &["key ghp_abcdefgh", "ijklmnopqrstuvwxyz0123456789", " end "]);
        let written = stored_all(&kept);
        assert!(!written.contains("abcdefgh") && !written.contains("ijklmn"), "{written}");
    }

    #[test]
    fn every_event_keeps_its_own_sequence_number_in_order() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(&store, "j", &["ab", "cd ", "ef\n", "gh"]);
        let seqs: Vec<u64> = stored_pieces(&kept).into_iter().map(|(seq, _)| seq).collect();
        assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]), "{seqs:?}");
        assert_eq!(stored_all(&kept), "abcd ef\n");
    }

    #[test]
    fn a_held_word_is_read_back_masked_before_it_is_written() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        let token = "ghp_abcdefghijklmnopqrstuvwxyz0123456789";
        // Numbers start at 1: a reader that has read up to 0 asks for everything after it.
        let body = EventBody::Text { delta: format!("the key is {token}") };
        store.append(&Event { seq: 1, job: "j".into(), time: 0, parent_tool: None, body }).unwrap();
        assert!(stored_all(&kept).is_empty(), "held text is not written yet");
        let read = store.events("j", 0, 10).unwrap();
        let text: Vec<String> = read.iter().map(|e| serde_json::to_string(e).unwrap()).collect();
        assert_eq!(read.len(), 1, "{text:?}");
        assert_eq!(read[0].seq, 1);
        assert!(!text[0].contains("abcdefgh") && text[0].contains("REDACTED"), "{text:?}");
    }

    #[test]
    fn releasing_at_shutdown_writes_the_held_text() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(&store, "j", &["the answer is"]);
        assert!(stored_all(&kept).is_empty(), "held text is not written yet");
        store.release_held().unwrap();
        assert_eq!(stored_all(&kept), "the answer is");
        assert!(store.streams.lock().unwrap().is_empty());
    }

    #[test]
    fn a_non_text_event_writes_the_held_word_before_itself() {
        let kept = Kept::default();
        let store = MaskingStore::new(kept.clone(), Arc::new(Masker::new().unwrap()));
        append_chunks(&store, "j", &["the key is ghp_abcdefghijklmnopqrstuvwxyz0123456789"]);
        let notice = EventBody::Notice { level: Level::Info, text: "done".into() };
        let event = Event { seq: 1, job: "j".into(), time: 0, parent_tool: None, body: notice };
        store.append(&event).unwrap();
        let pieces = stored_pieces(&kept);
        assert_eq!(pieces[0].0, 0, "the held text keeps its own number");
        assert!(pieces[0].1.starts_with("the key is [REDACTED"), "{pieces:?}");
        assert_eq!(pieces.len(), 2, "the held text, then the notice");
    }
}
