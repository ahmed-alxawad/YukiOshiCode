//! The last output of a terminal, addressed by absolute byte offsets.
//!
//! A reader keeps its own offset. When the bytes it still needs have been dropped from the front,
//! the offset says how many were lost, so a slow reader can skip ahead instead of holding memory.

use std::collections::VecDeque;

pub struct Ring {
    bytes: VecDeque<u8>,
    /// Offset of the first byte still kept.
    start: u64,
    capacity: usize,
}

impl Ring {
    pub fn new(capacity: usize) -> Self {
        Self { bytes: VecDeque::new(), start: 0, capacity }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.bytes.extend(data);
        let excess = self.bytes.len().saturating_sub(self.capacity);
        self.bytes.drain(..excess);
        self.start += excess as u64;
    }

    pub fn start(&self) -> u64 {
        self.start
    }

    /// Offset just after the last byte.
    pub fn end(&self) -> u64 {
        self.start + self.bytes.len() as u64
    }

    /// Up to `max` bytes from `offset`, which must lie between `start()` and `end()`.
    pub fn read_from(&self, offset: u64, max: usize) -> Vec<u8> {
        let skip = offset.saturating_sub(self.start) as usize;
        let stop = skip.saturating_add(max).min(self.bytes.len());
        self.bytes.range(skip.min(stop)..stop).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Ring;

    #[test]
    fn keeps_the_newest_bytes_and_counts_the_dropped_ones() {
        let mut ring = Ring::new(4);
        ring.push(b"abc");
        ring.push(b"def");
        assert_eq!(ring.start(), 2);
        assert_eq!(ring.end(), 6);
        assert_eq!(ring.read_from(2, 10), b"cdef");
    }

    #[test]
    fn reads_from_the_middle_in_pieces() {
        let mut ring = Ring::new(16);
        ring.push(b"0123456789");
        assert_eq!(ring.read_from(3, 4), b"3456");
        assert_eq!(ring.read_from(10, 4), b"");
    }
}
