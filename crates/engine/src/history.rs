//! What a job did, read back from its events.

use yukioshi_agent_protocol::{
    ChangeKind, Event, EventBody, FileChange, JobInfo, JobResult, JobState, Millis, StoreError,
};

use crate::journal::Journal;

const PAGE: usize = 500;

#[derive(Default)]
pub struct History {
    text: Option<String>,
    structured: Option<serde_json::Value>,
    files: Vec<FileChange>,
    /// Time the job spent working, which counts against its limit.
    pub active: Millis,
    pub last_seq: u64,
    working_since: Option<Millis>,
}

impl History {
    pub async fn read(journal: &Journal, job: &str) -> Result<Self, StoreError> {
        let mut history = Self::default();
        loop {
            let page = journal.events(job, history.last_seq, PAGE).await?;
            let Some(last) = page.last() else {
                return Ok(history);
            };
            history.last_seq = last.seq;
            page.into_iter().for_each(|event| history.add(event));
        }
    }

    fn add(&mut self, event: Event) {
        let own = event.parent_tool.is_none();
        match event.body {
            EventBody::State { state } => {
                if let Some(since) = self.working_since.take() {
                    self.active += event.time.saturating_sub(since);
                }
                if state == JobState::Working {
                    self.working_since = Some(event.time);
                }
            }
            EventBody::Message { text } if own => self.text = Some(text),
            EventBody::TurnEnd(end) if own => self.structured = end.structured,
            EventBody::FileChange(change) => self.add_file(change),
            _ => {}
        }
    }

    fn add_file(&mut self, change: FileChange) {
        match self.files.iter_mut().find(|file| file.path == change.path) {
            // A new file that was edited afterwards is still new.
            Some(file) if file.kind == ChangeKind::Added && change.kind == ChangeKind::Changed => {}
            Some(file) => *file = change,
            None => self.files.push(change),
        }
    }

    pub fn result(self, info: &JobInfo) -> JobResult {
        JobResult {
            job: info.id.clone(),
            state: info.state,
            text: self.text,
            structured: self.structured,
            files: self.files,
            tokens: info.tokens,
            error: info.error.clone(),
        }
    }
}
