//! The only path to the store. One thread does all calls in order, so an event is on disk before a
//! subscriber sees it and a read sees every write that was asked for before it.

use std::{sync::Arc, thread};

use tokio::sync::{broadcast, mpsc, oneshot};
use yukioshi_agent_protocol::{Event, JobId, JobRecord, Millis, Retention, Store, StoreError};

/// Events a subscriber can fall behind before it is told that it missed some.
const BUS_EVENTS: usize = 1024;
const QUEUED_WRITES: usize = 1024;

type Reply<T> = oneshot::Sender<Result<T, StoreError>>;

enum Op {
    Save(Box<JobRecord>, Reply<()>),
    Append(Arc<Event>),
    Events { job: JobId, after: u64, limit: usize, reply: Reply<Vec<Event>> },
    Sweep(Millis, Reply<Vec<JobId>>),
}

#[derive(Clone)]
pub struct Journal {
    ops: mpsc::Sender<Op>,
    bus: broadcast::Sender<Arc<Event>>,
}

fn closed() -> StoreError {
    StoreError::Io(std::io::Error::other("the store is closed"))
}

impl Journal {
    pub fn start(store: Arc<dyn Store>) -> std::io::Result<Self> {
        let (ops, mut queue) = mpsc::channel(QUEUED_WRITES);
        let (bus, _) = broadcast::channel(BUS_EVENTS);
        let publish = bus.clone();
        thread::Builder::new().name("journal".into()).spawn(move || {
            while let Some(op) = queue.blocking_recv() {
                run(&*store, op, &publish);
            }
        })?;
        Ok(Self { ops, bus })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Arc<Event>> {
        self.bus.subscribe()
    }

    async fn send(&self, op: Op) {
        if self.ops.send(op).await.is_err() {
            tracing::error!("the store thread has ended, nothing is written any more");
        }
    }

    /// Returns once the record is on disk. Whatever depends on it may only happen afterwards.
    pub async fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Save(Box::new(record.clone()), reply)).await;
        done.await.map_err(|_| closed())?
    }

    pub async fn append(&self, event: Event) {
        self.send(Op::Append(Arc::new(event))).await;
    }

    pub async fn events(
        &self,
        job: &str,
        after: u64,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        let (reply, done) = oneshot::channel();
        let job = job.to_owned();
        self.send(Op::Events { job, after, limit, reply }).await;
        done.await.map_err(|_| closed())?
    }

    pub async fn sweep(&self, now: Millis) -> Result<Vec<JobId>, StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Sweep(now, reply)).await;
        done.await.map_err(|_| closed())?
    }

    /// Returns when everything asked for before has been written.
    pub async fn flush(&self) {
        let _ = self.events("", u64::MAX, 0).await;
    }
}

fn run(store: &dyn Store, op: Op, bus: &broadcast::Sender<Arc<Event>>) {
    match op {
        Op::Save(record, reply) => drop(reply.send(store.save(&record))),
        Op::Append(event) => match store.append(&event) {
            // Subscribers only see what is on disk, so that a replay shows the same events.
            // Fails only when nobody is subscribed.
            Ok(()) => {
                let _ = bus.send(event);
            }
            Err(error) => tracing::error!(job = %event.job, %error, "cannot store an event"),
        },
        Op::Events { job, after, limit, reply } => {
            let result = if limit == 0 { Ok(Vec::new()) } else { store.events(&job, after, limit) };
            drop(reply.send(result));
        }
        Op::Sweep(now, reply) => drop(reply.send(store.sweep(&Retention::default(), now))),
    }
}

#[cfg(test)]
mod tests {
    use yukioshi_agent_protocol::{EventBody, Level};

    use super::*;

    /// A store whose disk is full: every append fails.
    struct FullDisk;

    impl Store for FullDisk {
        fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
            Ok((Vec::new(), 0))
        }
        fn save(&self, _: &JobRecord) -> Result<(), StoreError> {
            Ok(())
        }
        fn append(&self, _: &Event) -> Result<(), StoreError> {
            Err(closed())
        }
        fn events(&self, _: &str, _: u64, _: usize) -> Result<Vec<Event>, StoreError> {
            Ok(Vec::new())
        }
        fn sweep(&self, _: &Retention, _: Millis) -> Result<Vec<JobId>, StoreError> {
            Ok(Vec::new())
        }
    }

    fn event() -> Event {
        Event {
            seq: 1,
            job: "job".into(),
            time: 0,
            parent_tool: None,
            body: EventBody::Notice { level: Level::Warning, text: "hello".into() },
        }
    }

    #[tokio::test]
    async fn an_event_that_could_not_be_stored_is_not_sent_to_subscribers() {
        let journal = Journal::start(Arc::new(FullDisk)).unwrap();
        let mut live = journal.subscribe();
        journal.append(event()).await;
        journal.flush().await;
        assert!(live.try_recv().is_err());
    }
}
