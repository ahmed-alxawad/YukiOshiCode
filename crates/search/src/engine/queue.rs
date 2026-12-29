//! Runs the engine's work one job at a time, in the order the jobs were submitted.
//!
//! The TypeScript engine chains its work on one promise, so a file is never embedded twice at once and watch
//! batches run in the order they arrived. One worker thread and one channel give the same order here.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use crate::error::{Error, Result};

type Job = Box<dyn FnOnce() + Send>;

pub struct Queue {
    sender: Sender<Job>,
}

impl Queue {
    pub fn start() -> Result<Self> {
        let (sender, receiver) = mpsc::channel::<Job>();
        thread::Builder::new()
            .name("code-search-queue".to_string())
            .spawn(move || run_jobs(receiver))
            .map_err(|_| Error::Engine("could not start the code search thread".to_string()))?;
        Ok(Self { sender })
    }

    /// Runs `task` after the jobs queued before it, and waits for its result.
    pub fn run<T: Send + 'static>(&self, task: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let (reply, answer) = mpsc::channel();
        self.sender
            .send(Box::new(move || {
                let _ = reply.send(task());
            }))
            .map_err(|_| stopped())?;
        answer.recv().map_err(|_| stopped())
    }

    /// Queues `task` after the jobs queued before it, and returns at once.
    pub fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        let _ = self.sender.send(Box::new(task));
    }
}

fn run_jobs(receiver: Receiver<Job>) {
    for job in receiver {
        job();
    }
}

fn stopped() -> Error {
    Error::Engine("the code search thread has stopped".to_string())
}
