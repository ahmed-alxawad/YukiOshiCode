//! The only path to the store. One thread does all calls in order, so an event is on disk before a
//! subscriber sees it and a read sees every write that was asked for before it.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::Arc,
    thread,
};

use tokio::sync::{broadcast, mpsc, oneshot};
use yukioshi_agent_protocol::{
    Event, EventBody, JobId, JobRecord, Level, Millis, PageQuery, Retention, SessionMemory, Store,
    StoreError, SweepMark,
};

/// Events a subscriber can fall behind before it is told that it missed some.
const BUS_EVENTS: usize = 1024;
const QUEUED_WRITES: usize = 1024;
const EVENTS_LOST: &str =
    "some of this job's output could not be stored and is lost; check the free space on the disk";

/// The jobs that lost events, each with the warning that is still to be stored.
type Lost = HashMap<JobId, Event>;

type Reply<T> = oneshot::Sender<Result<T, StoreError>>;

enum Op {
    Save(Box<JobRecord>, Reply<()>),
    Append(Arc<Event>),
    Events { job: JobId, after: u64, limit: usize, reply: Reply<Vec<Event>> },
    Sweep(Millis, Reply<Vec<JobId>>),
    SweepMark(SweepMark, oneshot::Sender<Result<(), StoreError>>),
    Record(String, Reply<Option<JobRecord>>),
    Page(Box<PageQuery>, Reply<Vec<JobRecord>>),
    Sessions(Vec<SessionMemory>, Reply<()>),
    ReleaseHeld(Reply<()>),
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
            let mut lost = Lost::new();
            while let Some(op) = queue.blocking_recv() {
                run(&*store, op, &publish, &mut lost);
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

    pub async fn save_sessions(&self, sessions: Vec<SessionMemory>) -> Result<(), StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Sessions(sessions, reply)).await;
        done.await.map_err(|_| closed())?
    }

    /// A job's record as the store holds it, for a job that has left memory.
    pub async fn record(&self, job: &str) -> Result<Option<JobRecord>, StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Record(job.to_owned(), reply)).await;
        done.await.map_err(|_| closed())?
    }

    /// One page of records that match the query, see `Store::page`.
    pub async fn page(&self, query: PageQuery) -> Result<Vec<JobRecord>, StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Page(Box::new(query), reply)).await;
        done.await.map_err(|_| closed())?
    }

    pub async fn sweep(&self, now: Millis) -> Result<Vec<JobId>, StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::Sweep(now, reply)).await;
        done.await.map_err(|_| closed())?
    }

    pub async fn save_sweep_mark(&self, mark: SweepMark) -> Result<(), StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::SweepMark(mark, reply)).await;
        done.await.map_err(|_| closed())?
    }

    /// Writes the text that the store holds back. Only at shutdown: no later event will come for it.
    pub async fn release_held(&self) -> Result<(), StoreError> {
        let (reply, done) = oneshot::channel();
        self.send(Op::ReleaseHeld(reply)).await;
        done.await.map_err(|_| closed())?
    }

    /// Returns when everything asked for before has been written.
    pub async fn flush(&self) {
        let _ = self.events("", u64::MAX, 0).await;
    }
}

/// The warning cannot wait for the store, which has just refused a write: it goes to the live
/// subscribers directly, once, under the number of the first lost event.
fn warn_of_loss(event: &Event, bus: &broadcast::Sender<Arc<Event>>, lost: &mut Lost) {
    let Entry::Vacant(entry) = lost.entry(event.job.clone()) else { return };
    let body = EventBody::Notice { level: Level::Warning, text: EVENTS_LOST.into() };
    let warning = entry.insert(Event { body, parent_tool: None, ..event.clone() });
    // Fails only when nobody is subscribed.
    let _ = bus.send(Arc::new(warning.clone()));
}

/// Puts the warning into the log once the store takes writes again, ahead of the event that
/// follows the gap, so that a replay shows the gap too.
fn store_warning(store: &dyn Store, job: &str, lost: &mut Lost) {
    if lost.get(job).is_some_and(|warning| store.append(warning).is_ok()) {
        lost.remove(job);
    }
}

fn append(store: &dyn Store, event: &Event, bus: &broadcast::Sender<Arc<Event>>, lost: &mut Lost) {
    match store.append(event) {
        // Subscribers only see what is on disk, so that a replay shows the same events. The store
        // may write a masked copy, so the subscribers get what the store returns for this event.
        Ok(()) => {
            let after = event.seq.saturating_sub(1);
            match store.events(&event.job, after, 1) {
                Ok(found) => {
                    if let Some(stored) = found.into_iter().find(|stored| stored.seq == event.seq) {
                        // Fails only when nobody is subscribed.
                        let _ = bus.send(Arc::new(stored));
                    }
                }
                Err(error) => {
                    tracing::error!(job = %event.job, %error, "cannot read back a stored event");
                }
            }
        }
        Err(error) => {
            tracing::error!(job = %event.job, %error, "cannot store an event");
            warn_of_loss(event, bus, lost);
        }
    }
}

fn run(store: &dyn Store, op: Op, bus: &broadcast::Sender<Arc<Event>>, lost: &mut Lost) {
    match op {
        Op::Save(record, reply) => drop(reply.send(store.save(&record))),
        Op::Append(event) => {
            store_warning(store, &event.job, lost);
            append(store, &event, bus, lost);
        }
        Op::Events { job, after, limit, reply } => {
            let result = if limit == 0 { Ok(Vec::new()) } else { store.events(&job, after, limit) };
            drop(reply.send(result));
        }
        Op::Sweep(now, reply) => drop(reply.send(store.sweep(&Retention::default(), now))),
        Op::SweepMark(mark, reply) => drop(reply.send(store.save_sweep_mark(mark))),
        Op::Record(job, reply) => drop(reply.send(store.record(&job))),
        Op::Page(query, reply) => drop(reply.send(store.page(&query))),
        Op::Sessions(sessions, reply) => drop(reply.send(store.save_sessions(&sessions))),
        Op::ReleaseHeld(reply) => drop(reply.send(store.release_held())),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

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
        fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
            Ok(Vec::new())
        }
        fn save_sessions(&self, _: &[SessionMemory]) -> Result<(), StoreError> {
            Ok(())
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

    /// A store that holds text back: it counts the releases it is asked for.
    struct Holding(Arc<AtomicUsize>);

    impl Store for Holding {
        fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
            Ok((Vec::new(), 0))
        }
        fn save(&self, _: &JobRecord) -> Result<(), StoreError> {
            Ok(())
        }
        fn append(&self, _: &Event) -> Result<(), StoreError> {
            Ok(())
        }
        fn events(&self, _: &str, _: u64, _: usize) -> Result<Vec<Event>, StoreError> {
            Ok(Vec::new())
        }
        fn sweep(&self, _: &Retention, _: Millis) -> Result<Vec<JobId>, StoreError> {
            Ok(Vec::new())
        }
        fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
            Ok(Vec::new())
        }
        fn save_sessions(&self, _: &[SessionMemory]) -> Result<(), StoreError> {
            Ok(())
        }
        fn release_held(&self) -> Result<(), StoreError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    #[tokio::test]
    async fn the_held_text_is_released_at_shutdown() {
        let released = Arc::new(AtomicUsize::new(0));
        let journal = Journal::start(Arc::new(Holding(released.clone()))).unwrap();
        journal.release_held().await.unwrap();
        assert_eq!(released.load(Ordering::SeqCst), 1);
    }

    /// A store that writes a masked copy of every text: the live subscribers must get that copy.
    #[derive(Default)]
    struct Masking(std::sync::Mutex<Vec<Event>>);

    impl Store for Masking {
        fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
            Ok((Vec::new(), 0))
        }
        fn save(&self, _: &JobRecord) -> Result<(), StoreError> {
            Ok(())
        }
        fn append(&self, event: &Event) -> Result<(), StoreError> {
            let mut copy = event.clone();
            if let EventBody::Text { delta } = &mut copy.body {
                *delta = delta.replace("hunter2", "[hidden]");
            }
            self.0.lock().unwrap().push(copy);
            Ok(())
        }
        fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
            let stored = self.0.lock().unwrap();
            Ok(stored
                .iter()
                .filter(|event| event.job == job && event.seq > after)
                .take(limit)
                .cloned()
                .collect())
        }
        fn sweep(&self, _: &Retention, _: Millis) -> Result<Vec<JobId>, StoreError> {
            Ok(Vec::new())
        }
        fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
            Ok(Vec::new())
        }
        fn save_sessions(&self, _: &[SessionMemory]) -> Result<(), StoreError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn live_subscribers_get_the_masked_text_the_store_holds() {
        let journal = Journal::start(Arc::new(Masking::default())).unwrap();
        let mut live = journal.subscribe();
        let mut event = event();
        event.body = EventBody::Text { delta: "the password is hunter2".into() };
        journal.append(event).await;
        journal.flush().await;
        let seen = live.try_recv().expect("the stored event is sent");
        match &seen.body {
            EventBody::Text { delta } => assert_eq!(delta, "the password is [hidden]"),
            other => panic!("unexpected body {other:?}"),
        }
    }

    #[tokio::test]
    async fn subscribers_are_told_once_of_events_that_could_not_be_stored() {
        let journal = Journal::start(Arc::new(FullDisk)).unwrap();
        let mut live = journal.subscribe();
        journal.append(event()).await;
        journal.append(Event { seq: 2, ..event() }).await;
        journal.flush().await;
        let seen = live.try_recv().expect("a warning is sent");
        assert_eq!((seen.seq, seen.job.as_str()), (1, "job"));
        assert!(matches!(&seen.body, EventBody::Notice { text, .. } if text == EVENTS_LOST));
        assert!(live.try_recv().is_err(), "the lost events are not sent, the warning only once");
    }

    /// A disk that is full until it is freed.
    #[derive(Default)]
    struct Freed {
        full: AtomicBool,
        log: Masking,
    }

    impl Store for Freed {
        fn load(&self) -> Result<(Vec<JobRecord>, u64), StoreError> {
            self.log.load()
        }
        fn save(&self, record: &JobRecord) -> Result<(), StoreError> {
            self.log.save(record)
        }
        fn append(&self, event: &Event) -> Result<(), StoreError> {
            if self.full.load(Ordering::SeqCst) {
                return Err(closed());
            }
            self.log.append(event)
        }
        fn events(&self, job: &str, after: u64, limit: usize) -> Result<Vec<Event>, StoreError> {
            self.log.events(job, after, limit)
        }
        fn sweep(&self, retention: &Retention, now: Millis) -> Result<Vec<JobId>, StoreError> {
            self.log.sweep(retention, now)
        }
        fn sessions(&self) -> Result<Vec<SessionMemory>, StoreError> {
            self.log.sessions()
        }
        fn save_sessions(&self, sessions: &[SessionMemory]) -> Result<(), StoreError> {
            self.log.save_sessions(sessions)
        }
    }

    #[tokio::test]
    async fn the_log_shows_the_gap_once_the_store_takes_writes_again() {
        let store = Arc::new(Freed::default());
        let journal = Journal::start(store.clone()).unwrap();
        store.full.store(true, Ordering::SeqCst);
        journal.append(event()).await;
        journal.flush().await;
        store.full.store(false, Ordering::SeqCst);
        journal.append(Event { seq: 2, ..event() }).await;
        let log = journal.events("job", 0, 10).await.unwrap();
        assert_eq!(log.iter().map(|event| event.seq).collect::<Vec<_>>(), [1, 2]);
        assert!(matches!(&log[0].body, EventBody::Notice { text, .. } if text == EVENTS_LOST));
    }
}
