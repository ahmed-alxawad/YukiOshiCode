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
    Save(Box<JobRecord>, Option<Reply<()>>),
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

    /// Writes a record without waiting. A failure is logged.
    pub async fn save(&self, record: &JobRecord) {
        self.send(Op::Save(Box::new(record.clone()), None)).await;
    }

    /// Writes a record and reports whether it is on disk.
    pub async fn save_now(&self, record: &JobRecord) -> Result<(), StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Save(Box::new(record.clone()), Some(reply))).await;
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
        Op::Save(record, reply) => {
            let result = store.save(&record);
            match reply {
                Some(reply) => drop(reply.send(result)),
                None => {
                    if let Err(error) = result {
                        tracing::error!(job = %record.info.id, %error, "cannot save the job");
                    }
                }
            }
        }
        Op::Append(event) => {
            if let Err(error) = store.append(&event) {
                tracing::error!(job = %event.job, %error, "cannot store an event");
            }
            // Fails only when nobody is subscribed.
            let _ = bus.send(event);
        }
        Op::Events { job, after, limit, reply } => {
            let result = if limit == 0 { Ok(Vec::new()) } else { store.events(&job, after, limit) };
            drop(reply.send(result));
        }
        Op::Sweep(now, reply) => drop(reply.send(store.sweep(&Retention::default(), now))),
    }
}
