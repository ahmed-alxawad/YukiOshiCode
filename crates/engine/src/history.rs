//! What a job did, read back from its events.

use yukioshi_agent_protocol::{
    ChangeKind, Event, EventBody, FileChange, JobInfo, JobResult, StoreError,
};

use crate::journal::Journal;

const PAGE: usize = 500;

#[derive(Default)]
pub struct History {
    text: Option<String>,
    structured: Option<serde_json::Value>,
    files: Vec<FileChange>,
    pub last_seq: u64,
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
            EventBody::Message { text } if own => self.text = Some(text),
            EventBody::TurnEnd(end) if own => self.structured = end.structured,
            EventBody::FileChange(change) => self.add_file(change),
            _ => {}
        }
    }

    fn add_file(&mut self, change: FileChange) {
        let Some(position) = self.files.iter().position(|file| file.path == change.path) else {
            self.files.push(change);
            return;
        };
        match (self.files[position].kind, change.kind) {
            // Made and removed again: the job left nothing behind.
            (ChangeKind::Added, ChangeKind::Deleted) => {
                self.files.remove(position);
            }
            // A new file that was edited afterwards is still new.
            (ChangeKind::Added, ChangeKind::Changed) => {}
            // It was there before the job, so it changed.
            (ChangeKind::Deleted, ChangeKind::Added) => {
                self.files[position].kind = ChangeKind::Changed;
            }
            _ => self.files[position] = change,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn file_event(seq: u64, path: &str, kind: ChangeKind) -> Event {
        let change = FileChange { path: path.into(), kind };
        Event {
            seq,
            job: "job".into(),
            time: 0,
            parent_tool: None,
            body: EventBody::FileChange(change),
        }
    }

    #[test]
    fn a_file_made_and_removed_in_the_job_is_not_reported() {
        let mut history = History::default();
        history.add(file_event(1, "a.txt", ChangeKind::Added));
        history.add(file_event(2, "a.txt", ChangeKind::Deleted));
        assert!(history.files.is_empty());
    }

    #[test]
    fn a_file_removed_and_made_again_is_reported_as_changed() {
        let mut history = History::default();
        history.add(file_event(1, "a.txt", ChangeKind::Deleted));
        history.add(file_event(2, "a.txt", ChangeKind::Added));
        assert_eq!(history.files.len(), 1);
        assert_eq!(history.files[0].kind, ChangeKind::Changed);
    }
}
