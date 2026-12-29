//! Runs independent work on several cores while keeping the input order of the results.
//!
//! The workers are plain standard-library threads. At most half of the available cores are used, so the rest stay free
//! for the person and for other programs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

/// Number of workers: half of the available cores, and at least one.
pub fn worker_count() -> usize {
    thread::available_parallelism().map(|n| n.get() / 2).unwrap_or(1).max(1)
}

/// Applies `work` to every item and returns the results in the order of the items.
///
/// Items are taken one at a time from a shared counter, so a few large files do not leave other workers idle.
pub fn map_in_order<T, R, F>(items: &[T], work: F) -> Vec<R>
where
    T: Sync,
    R: Send,
    F: Fn(&T) -> R + Sync,
{
    let workers = worker_count().min(items.len());
    if workers <= 1 {
        return items.iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let slots: Vec<Mutex<Option<R>>> = items.iter().map(|_| Mutex::new(None)).collect();
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(item) = items.get(index) else { break };
                    let result = work(item);
                    store(&slots[index], result);
                }
            });
        }
    });
    // A slot stays empty only if its worker panicked, and that panic has already reached the caller above.
    slots.into_iter().filter_map(take).collect()
}

/// Puts a result into its slot. A poisoned lock still holds the slot, so the value is stored anyway.
fn store<R>(slot: &Mutex<Option<R>>, value: R) {
    let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    *guard = Some(value);
}

fn take<R>(slot: Mutex<Option<R>>) -> Option<R> {
    slot.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_input_order() {
        let items: Vec<usize> = (0..500).collect();
        let doubled = map_in_order(&items, |n| n * 2);
        let expected: Vec<usize> = (0..500).map(|n| n * 2).collect();
        assert_eq!(doubled, expected);
    }

    #[test]
    fn empty_input_gives_empty_output() {
        let items: Vec<u8> = Vec::new();
        assert!(map_in_order(&items, |n| *n).is_empty());
    }

    #[test]
    fn uses_at_most_half_the_cores() {
        let cores = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        assert!(worker_count() <= (cores / 2).max(1));
    }
}
