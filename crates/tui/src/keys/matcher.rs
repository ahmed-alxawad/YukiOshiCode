//! Matches key events against the bindings, with the pending state of multi-key
//! sequences and of the leader. Time is passed in, so tests need no sleeping.

use crossterm::event::KeyEvent;

use super::stroke::{Event, KeyName, Part, Stroke};
use super::table::Keybinds;

/// How long the leader waits for the next key, in milliseconds, when the config has no value.
pub const DEFAULT_LEADER_TIMEOUT_MS: u64 = 2000;

/// What a key event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome<'a> {
    /// No binding took the key; it goes on to the focused widget.
    Passthrough,
    /// The key is part of a sequence that is not complete yet.
    Pending,
    /// The key was used to cancel or to step back in a pending sequence.
    Consumed,
    /// The key completed a binding; the command runs.
    Run(&'a str),
}

#[derive(Debug, Clone)]
struct Pending {
    prefix: Vec<Stroke>,
    /// Indexes of the bindings that still match the prefix and are longer than it.
    candidates: Vec<usize>,
    since_ms: u64,
    /// The first key is the leader key, so the timeout applies.
    armed: bool,
    /// The first key is the leader token, so a miss does not reach the focused widget.
    leader_token: bool,
}

/// Matches key events one at a time. Keep one matcher per keyboard focus.
#[derive(Debug, Clone)]
pub struct Matcher {
    timeout_ms: u64,
    pending: Option<Pending>,
}

impl Default for Matcher {
    fn default() -> Self {
        Self::new(DEFAULT_LEADER_TIMEOUT_MS)
    }
}

impl Matcher {
    pub fn new(leader_timeout_ms: u64) -> Self {
        Self { timeout_ms: leader_timeout_ms, pending: None }
    }

    /// The number of strokes waiting for the rest of a sequence.
    pub fn pending_len(&self) -> usize {
        self.pending.as_ref().map_or(0, |pending| pending.prefix.len())
    }

    /// Feeds one key event at `now_ms`, a monotonic clock in milliseconds.
    pub fn feed<'a>(&mut self, keys: &'a Keybinds, event: &KeyEvent, now_ms: u64) -> Outcome<'a> {
        self.feed_where(keys, event, now_ms, |_| Some(0))
    }

    /// Like `feed`, for commands that are not always on. `rank` gives `None` for
    /// a command whose layer is off now; of several commands on one key, the one
    /// with the highest rank runs, and the first of equals.
    pub fn feed_where<'a>(
        &mut self,
        keys: &'a Keybinds,
        event: &KeyEvent,
        now_ms: u64,
        rank: impl Fn(&str) -> Option<u8>,
    ) -> Outcome<'a> {
        self.expire(now_ms);
        let Some((stroke, kind)) = Stroke::from_crossterm(event) else {
            return Outcome::Passthrough;
        };
        match kind {
            Event::Press => self.press(keys, stroke, now_ms, &rank),
            Event::Release => self.release(keys, &stroke, &rank),
        }
    }

    /// Drops a leader wait that ran out. The leader timer starts at the last change of
    /// the pending sequence.
    fn expire(&mut self, now_ms: u64) {
        let timed_out = self.pending.as_ref().is_some_and(|pending| {
            pending.armed && now_ms.saturating_sub(pending.since_ms) >= self.timeout_ms
        });
        if timed_out {
            self.pending = None;
        }
    }

    fn press<'a>(
        &mut self,
        keys: &'a Keybinds,
        stroke: Stroke,
        now_ms: u64,
        rank: &dyn Fn(&str) -> Option<u8>,
    ) -> Outcome<'a> {
        if self.pending.is_none() {
            return self.start(keys, stroke, now_ms, rank);
        }
        if stroke.name == KeyName::named("escape") {
            self.pending = None;
            return Outcome::Consumed;
        }
        if stroke.name == KeyName::named("backspace") {
            return self.step_back(keys, now_ms);
        }
        self.advance(keys, stroke, now_ms, rank)
    }

    /// A key with no pending sequence: it runs a single-stroke binding, or starts a sequence.
    fn start<'a>(
        &mut self,
        keys: &'a Keybinds,
        stroke: Stroke,
        now_ms: u64,
        rank: &dyn Fn(&str) -> Option<u8>,
    ) -> Outcome<'a> {
        let mut run: Option<(u8, &'a str)> = None;
        let mut longer = Vec::new();
        for &position in keys.starting_with(&stroke) {
            let binding = &keys.all()[position];
            let Some(level) = rank(binding.command) else { continue };
            if binding.event != Event::Press {
                continue;
            }
            if binding.sequence.len() == 1 {
                if run.is_none_or(|(best, _)| level > best) {
                    run = Some((level, binding.command));
                }
            } else {
                longer.push(position);
            }
        }
        if longer.is_empty() {
            return run.map_or(Outcome::Passthrough, |(_, command)| Outcome::Run(command));
        }
        let armed = keys.leader().is_some_and(|leader| leader.stroke == stroke);
        let leader_token = longer.iter().any(|&position| keys.all()[position].sequence[0].leader);
        self.pending = Some(Pending {
            prefix: vec![stroke],
            candidates: longer,
            since_ms: now_ms,
            armed,
            leader_token,
        });
        Outcome::Pending
    }

    /// The next key of a pending sequence.
    fn advance<'a>(
        &mut self,
        keys: &'a Keybinds,
        stroke: Stroke,
        now_ms: u64,
        rank: &dyn Fn(&str) -> Option<u8>,
    ) -> Outcome<'a> {
        let Some(pending) = self.pending.as_mut() else {
            return Outcome::Passthrough;
        };
        let depth = pending.prefix.len();
        let next: Vec<usize> = pending
            .candidates
            .iter()
            .copied()
            .filter(|&position| {
                keys.all()[position].sequence.get(depth).is_some_and(|part| part.stroke == stroke)
            })
            .collect();
        if next.is_empty() {
            let consumed = pending.leader_token;
            self.pending = None;
            return if consumed { Outcome::Consumed } else { Outcome::Passthrough };
        }
        let depth = depth + 1;
        let longer: Vec<usize> = next
            .iter()
            .copied()
            .filter(|&position| keys.all()[position].sequence.len() > depth)
            .collect();
        if !longer.is_empty() {
            pending.prefix.push(stroke);
            pending.candidates = longer;
            pending.since_ms = now_ms;
            return Outcome::Pending;
        }
        self.pending = None;
        next.iter()
            .map(|&position| &keys.all()[position])
            .filter(|binding| binding.event == Event::Press)
            .filter_map(|binding| Some((rank(binding.command)?, binding.command)))
            .reduce(|best, other| if other.0 > best.0 { other } else { best })
            .map_or(Outcome::Consumed, |(_, command)| Outcome::Run(command))
    }

    /// Backspace removes the last stroke of the pending sequence; with one stroke it cancels.
    fn step_back<'a>(&mut self, keys: &'a Keybinds, now_ms: u64) -> Outcome<'a> {
        let Some(pending) = self.pending.as_mut() else {
            return Outcome::Passthrough;
        };
        if pending.prefix.len() <= 1 {
            self.pending = None;
            return Outcome::Consumed;
        }
        pending.prefix.pop();
        pending.since_ms = now_ms;
        pending.candidates = candidates_for(keys, &pending.prefix);
        Outcome::Consumed
    }

    /// A release runs a single-stroke release binding; it never extends a sequence.
    fn release<'a>(
        &self,
        keys: &'a Keybinds,
        stroke: &Stroke,
        rank: &dyn Fn(&str) -> Option<u8>,
    ) -> Outcome<'a> {
        if self.pending.is_some() {
            return Outcome::Passthrough;
        }
        keys.starting_with(stroke)
            .iter()
            .map(|&position| &keys.all()[position])
            .find(|binding| {
                binding.event == Event::Release
                    && binding.sequence.len() == 1
                    && rank(binding.command).is_some()
            })
            .map_or(Outcome::Passthrough, |binding| Outcome::Run(binding.command))
    }
}

/// The press bindings that start with `prefix` and are longer than it.
fn candidates_for(keys: &Keybinds, prefix: &[Stroke]) -> Vec<usize> {
    let Some(first) = prefix.first() else {
        return Vec::new();
    };
    keys.starting_with(first)
        .iter()
        .copied()
        .filter(|&position| {
            let sequence: &[Part] = &keys.all()[position].sequence;
            sequence.len() > prefix.len()
                && keys.all()[position].event == Event::Press
                && sequence.iter().zip(prefix).all(|(part, stroke)| part.stroke == *stroke)
        })
        .collect()
}
