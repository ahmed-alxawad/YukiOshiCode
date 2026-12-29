//! Ids for tool calls Gemini sent without one, or with one it already used.

use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};

static CALLS: AtomicU64 = AtomicU64::new(0);

/// `tool_` and 32 hex digits. Each call bumps a process-wide counter and hashes it with a fresh
/// random hasher, so two calls never share an id, even across requests.
pub fn fresh_call_id() -> String {
    let count = CALLS.fetch_add(1, Ordering::Relaxed);
    format!("tool_{:016x}{:016x}", hashed(count, 0), hashed(count, 1))
}

fn hashed(count: u64, lane: u64) -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(count);
    hasher.write_u64(lane);
    hasher.finish()
}
