//! `events.subscribe`: replay from a sequence number, then live.

use std::collections::HashSet;

use serde_json::Value;
use tokio::sync::{
    broadcast::{self, error::RecvError},
    mpsc,
};
use yukioshi_agent_protocol::{Event, EventBody, JobId, Level, RpcError};

use crate::table::Table;

const PAGE: usize = 200;
/// Events waiting for one client.
const QUEUED: usize = 256;
/// Replays before a subscriber that cannot keep up is told so.
const CATCH_UPS: usize = 3;

pub async fn start(
    table: Table,
    after: u64,
    jobs: Option<HashSet<JobId>>,
) -> Result<mpsc::Receiver<Value>, RpcError> {
    let (out, incoming) = mpsc::channel(QUEUED);
    let mut feed = Feed { table, jobs, cursor: after, out };
    tokio::spawn(async move {
        // Ends when the client hangs up or the backend shuts down.
        let _ = feed.run().await;
    });
    Ok(incoming)
}

struct Feed {
    table: Table,
    jobs: Option<HashSet<JobId>>,
    /// Everything up to here has been sent or did not concern this subscriber.
    cursor: u64,
    out: mpsc::Sender<Value>,
}

struct Closed;

impl Feed {
    async fn run(&mut self) -> Result<(), Closed> {
        let mut live = self.catch_up().await?;
        let mut catch_ups = 0;
        let mut waited = false;
        loop {
            let received = tokio::select! {
                received = live.recv() => received,
                () = self.out.closed() => return Err(Closed),
            };
            match received {
                Ok(event) => {
                    waited = true;
                    if event.seq > self.cursor && self.wants(&event.job) {
                        self.send(&event).await?;
                    }
                }
                // Falling behind during the replay is no loss: the store still has everything.
                Err(RecvError::Lagged(_)) if !waited && catch_ups < CATCH_UPS => {
                    catch_ups += 1;
                    live = self.catch_up().await?;
                }
                Err(RecvError::Lagged(_)) => return self.report_missed().await,
                Err(RecvError::Closed) => return Ok(()),
            }
        }
    }

    fn wants(&self, job: &str) -> bool {
        self.jobs.as_ref().is_none_or(|jobs| jobs.contains(job))
    }

    async fn send(&mut self, event: &Event) -> Result<(), Closed> {
        let value = serde_json::to_value(event).map_err(|_| Closed)?;
        self.out.send(value).await.map_err(|_| Closed)?;
        self.cursor = event.seq;
        Ok(())
    }

    /// An event of no job, numbered like the last one that was delivered.
    async fn report_missed(&mut self) -> Result<(), Closed> {
        let marker = Event {
            seq: self.cursor,
            job: String::new(),
            time: self.table.now(),
            parent_tool: None,
            body: EventBody::Notice {
                level: Level::Warning,
                text: format!(
                    "events were missed; call events.subscribe again with after = {}",
                    self.cursor
                ),
            },
        };
        self.send(&marker).await
    }

    /// Sends what the store holds and returns the live channel that continues from there.
    async fn catch_up(&mut self) -> Result<broadcast::Receiver<std::sync::Arc<Event>>, Closed> {
        let live = self.table.journal().subscribe();
        let (head, mut jobs) = self.table.heads().await.map_err(|_| Closed)?;
        jobs.retain(|(job, last)| *last > self.cursor && self.wants(job));
        while self.cursor < head {
            let mut page = Vec::new();
            // Beyond this number a job may have events that are not read yet.
            let mut complete = head;
            for (job, _) in &jobs {
                let read = self.table.journal().events(job, self.cursor, PAGE).await;
                let events = match read {
                    Ok(events) => events,
                    Err(error) => {
                        tracing::warn!(%job, %error, "cannot replay the events of a job");
                        self.report_missed().await?;
                        return Err(Closed);
                    }
                };
                if events.len() == PAGE {
                    complete = complete.min(events[PAGE - 1].seq);
                }
                page.extend(events);
            }
            page.sort_by_key(|event| event.seq);
            for event in page.iter().take_while(|event| event.seq <= complete) {
                self.send(event).await?;
            }
            self.cursor = complete;
        }
        Ok(live)
    }
}
