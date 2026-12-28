//! Input typed by clients, on its way to the program.
//!
//! A write to the program can wait for ever: a program that never reads its input fills the
//! pseudo-terminal, and on Windows nothing can interrupt the blocked write. So the bytes are
//! written by one writer thread, and a client's thread only queues them. That thread waits for
//! room while its input is still wanted, and ends when it is not.
use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

/// Bytes that may wait in the queue before a client has to wait for room.
pub const CAPACITY: usize = 256 * 1024;
/// Longest a waiting client sleeps before it checks again whether its input is still wanted.
const WAKE: Duration = Duration::from_millis(250);

/// The queue of input waiting for the program. Bytes leave in the order they arrived.
pub struct Input {
    state: Mutex<Queue>,
    changed: Condvar,
    capacity: usize,
}

#[derive(Default)]
struct Queue {
    chunks: VecDeque<Vec<u8>>,
    queued: usize,
    /// Nothing more is taken or queued; set when the terminal ends or a write fails.
    closed: bool,
}

impl Input {
    pub fn new() -> Arc<Self> {
        Self::with_capacity(CAPACITY)
    }

    pub fn with_capacity(capacity: usize) -> Arc<Self> {
        Arc::new(Self { state: Mutex::default(), changed: Condvar::new(), capacity })
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `bytes` after what is already waiting. While the queue is full, the caller waits,
    /// checking `wanted` between waits. Returns `false` without queuing when `wanted` no longer
    /// holds or the input is closed, so the caller can stop.
    pub fn push(&self, bytes: &[u8], wanted: impl Fn() -> bool) -> bool {
        loop {
            if !wanted() {
                return false;
            }
            let mut queue = self.lock();
            if queue.closed {
                return false;
            }
            // A chunk larger than the capacity still goes in when the queue is empty, so it
            // cannot wait for ever.
            if queue.chunks.is_empty() || queue.queued + bytes.len() <= self.capacity {
                queue.queued += bytes.len();
                queue.chunks.push_back(bytes.to_vec());
                drop(queue);
                self.changed.notify_all();
                return true;
            }
            let _ = self.changed.wait_timeout(queue, WAKE);
        }
    }

    /// Takes the oldest chunk, waiting for one. Returns `None` once the input is closed.
    pub fn take(&self) -> Option<Vec<u8>> {
        let mut queue = self.lock();
        loop {
            if queue.closed {
                return None;
            }
            if let Some(chunk) = queue.chunks.pop_front() {
                queue.queued -= chunk.len();
                drop(queue);
                self.changed.notify_all();
                return Some(chunk);
            }
            queue = self.changed.wait(queue).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Drops what is waiting and refuses everything after. Waiting clients and the writer end.
    pub fn close(&self) {
        let mut queue = self.lock();
        queue.closed = true;
        queue.chunks.clear();
        queue.queued = 0;
        drop(queue);
        self.changed.notify_all();
    }
}

/// Starts the thread that writes the queued input with `write`. `write` must write all the bytes
/// or fail. The thread ends when the input is closed, or when a write fails; a failed write
/// closes the input, so that clients stop queuing.
pub fn spawn_writer(
    input: Arc<Input>,
    mut write: impl FnMut(&[u8]) -> io::Result<()> + Send + 'static,
) -> io::Result<()> {
    thread::Builder::new()
        .name("terminal-input".into())
        .spawn(move || {
            while let Some(chunk) = input.take() {
                if write(&chunk).is_err() {
                    break;
                }
            }
            input.close();
        })
        .map(drop)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    use super::*;

    /// Runs `work` on its own thread and returns its result, or `None` if it does not finish in
    /// time. A caller that waits for good would otherwise hang the test run.
    fn finishes<T: Send + 'static>(
        within: Duration,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let _ = sender.send(work());
        });
        receiver.recv_timeout(within).ok()
    }

    #[test]
    fn a_writer_that_never_returns_does_not_hold_a_client_that_is_no_longer_wanted() {
        let input = Input::with_capacity(4);
        // The writer's first write blocks until `release` is dropped, as a program that never
        // reads its input does.
        let (release, blocked) = mpsc::channel::<()>();
        let (entered, first_write) = mpsc::channel();
        spawn_writer(input.clone(), move |_| {
            let _ = entered.send(());
            let _ = blocked.recv();
            Ok(())
        })
        .expect("a writer");
        let wanted = Arc::new(AtomicBool::new(true));
        assert!(input.push(b"abcd", || true), "the first chunk is queued");
        first_write.recv_timeout(Duration::from_secs(5)).expect("the writer is blocked");
        // The second chunk fills the queue, so the third has to wait for room.
        assert!(input.push(b"efgh", || true), "the second chunk fits");
        let waiting = {
            let (input, wanted) = (input.clone(), wanted.clone());
            move || input.push(b"ijkl", move || wanted.load(Ordering::SeqCst))
        };
        let client = {
            let wanted = wanted.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                wanted.store(false, Ordering::SeqCst);
            });
            finishes(Duration::from_secs(5), waiting)
        };
        assert_eq!(client, Some(false), "the waiting client ends once its input is not wanted");
        input.close();
        drop(release);
    }

    #[test]
    fn a_closed_input_refuses_new_bytes_and_hands_out_nothing() {
        let input = Input::with_capacity(4);
        assert!(input.push(b"ab", || true));
        input.close();
        assert!(!input.push(b"cd", || true), "a closed input takes nothing");
        assert!(input.take().is_none(), "the bytes waiting at the close are dropped");
    }

    #[test]
    fn a_healthy_writer_gets_every_byte_in_order_while_clients_wait_for_room() {
        // A small capacity makes most pushes wait for the slow writer.
        let input = Input::with_capacity(8);
        let written = Arc::new(Mutex::new(Vec::new()));
        let recorded = written.clone();
        spawn_writer(input.clone(), move |bytes| {
            thread::sleep(Duration::from_millis(1));
            recorded.lock().expect("the record").extend_from_slice(bytes);
            Ok(())
        })
        .expect("a writer");
        let sent: Vec<u8> = (0..200u8).collect();
        for chunk in sent.chunks(5) {
            assert!(input.push(chunk, || true), "a healthy program takes every chunk");
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while written.lock().expect("the record").len() < sent.len() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(*written.lock().expect("the record"), sent, "no byte is lost or reordered");
        input.close();
    }

    #[test]
    fn a_chunk_larger_than_the_capacity_is_taken_when_the_queue_is_empty() {
        let input = Input::with_capacity(4);
        let big = vec![7u8; 64];
        let pushed = finishes(Duration::from_secs(5), {
            let input = input.clone();
            let big = big.clone();
            move || input.push(&big, || true)
        });
        assert_eq!(pushed, Some(true));
        assert_eq!(input.take(), Some(big));
    }
}
