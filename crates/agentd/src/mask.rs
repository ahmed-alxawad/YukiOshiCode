//! Masks secrets before anything is written. The patterns are data (`secrets.json`), carried over
//! from `packages/core/src/redact.ts`; the two have to be kept in step.

use std::{
    collections::HashSet,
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
        record.spec.prompt = self.text(&record.spec.prompt);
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
    /// Jobs whose streamed text is in the middle of a private key.
    in_key: Mutex<HashSet<JobId>>,
}

impl<S: Store> MaskingStore<S> {
    pub fn new(inner: S, masker: Arc<Masker>) -> Self {
        Self { inner, masker, in_key: Mutex::default() }
    }

    /// Streamed lines arrive one by one, so a key block has to be followed across events. True
    /// when `line` continues one.
    fn inside_key(&self, job: &str, line: &str) -> bool {
        let Ok(mut open) = self.in_key.lock() else { return true };
        let was_open = open.contains(job);
        // A header counts only at the start of a row: prose that quotes one must not hide the
        // rest of the job.
        for row in line.lines().map(str::trim_start) {
            if row.starts_with("-----BEGIN ") && row.contains("PRIVATE KEY") {
                open.insert(job.to_owned());
            } else if row.starts_with("-----END ") {
                open.remove(job);
            }
        }
        was_open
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
        let mut body: EventBody = self.masker.part(&event.body)?;
        // Looked for in the line as it came: the masked one has lost its first line.
        if let EventBody::Text { delta: line } | EventBody::Thinking { delta: line } = &event.body
            && self.inside_key(&event.job, line)
            && let EventBody::Text { delta } | EventBody::Thinking { delta } = &mut body
        {
            *delta = "[REDACTED:private-key]\n".into();
        }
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
