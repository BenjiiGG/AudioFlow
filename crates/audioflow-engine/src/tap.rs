//! Recording taps: a lock-free ring per input, written by the engine thread.
//!
//! The engine pushes each block of a channel's post-fader audio while the tap is
//! armed; the recorder thread pulls it. Everything is atomics (no `unsafe`, no
//! locks, no allocation after construction). If the reader falls more than the
//! ring's capacity behind, the oldest audio is lost and counted, never blocking
//! the engine.
//!
//! Positions are frames of the engine's own clock, shared by every tap, so the
//! audio of different channels lines up exactly no matter when each one was
//! armed.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Capacity in seconds of interleaved stereo audio kept for the reader.
const SECONDS: usize = 4;
/// Frames skipped after arming: the block the engine was processing at that
/// moment may not have been copied. Larger than any engine block.
const ARM_GUARD: u64 = 2048;

#[derive(Debug)]
pub struct TapSlot {
    buf: Box<[AtomicU32]>,
    /// End of the last block, in samples (2 per frame) of the engine clock.
    written: AtomicU64,
    armed: AtomicBool,
    /// Samples the reader lost because it was too slow.
    pub dropped: AtomicU64,
}

/// Reader position, owned by the single consumer.
#[derive(Debug, Default, Clone, Copy)]
pub struct TapCursor {
    /// Next sample to read; `None` until the engine has written something.
    read: Option<u64>,
}

impl TapSlot {
    pub fn new(sample_rate: u32) -> Self {
        let cap = (sample_rate.max(8_000) as usize * 2 * SECONDS).next_power_of_two();
        Self {
            buf: (0..cap).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            armed: AtomicBool::new(false),
            dropped: AtomicU64::new(0),
        }
    }

    /// Starts delivering audio, from just after the present.
    pub fn arm(&self) -> TapCursor {
        self.armed.store(true, Ordering::SeqCst);
        let w = self.written.load(Ordering::SeqCst);
        TapCursor {
            read: (w > 0).then_some(w + ARM_GUARD * 2),
        }
    }

    pub fn disarm(&self) {
        self.armed.store(false, Ordering::Release);
    }

    pub fn is_armed(&self) -> bool {
        self.armed.load(Ordering::Acquire)
    }

    /// Engine clock (frames) at the end of the last block.
    pub fn clock(&self) -> u64 {
        self.written.load(Ordering::Acquire) / 2
    }

    /// Engine thread: one block of interleaved stereo starting at `clock`
    /// frames. Never blocks or allocates.
    #[inline]
    pub fn push(&self, clock: u64, data: &[f32]) {
        let w = clock * 2;
        if self.armed.load(Ordering::Relaxed) {
            let mask = self.buf.len() as u64 - 1;
            for (i, s) in data.iter().enumerate() {
                self.buf[((w + i as u64) & mask) as usize].store(s.to_bits(), Ordering::Relaxed);
            }
        }
        self.written.store(w + data.len() as u64, Ordering::Release);
    }

    /// Reader: appends everything available since `cur` to `out` and returns the
    /// engine-clock frame of the first sample appended.
    pub fn pull(&self, cur: &mut TapCursor, out: &mut Vec<f32>) -> u64 {
        let cap = self.buf.len() as u64;
        let w = self.written.load(Ordering::Acquire);
        let Some(mut read) = cur.read else {
            cur.read = (w > 0).then_some(w + ARM_GUARD * 2);
            return w / 2;
        };
        if w <= read {
            return read / 2;
        }
        if w - read > cap {
            self.dropped.fetch_add(w - read - cap, Ordering::Relaxed);
            read = w - cap;
        }
        let mask = cap - 1;
        let start = out.len();
        for pos in read..w {
            out.push(f32::from_bits(
                self.buf[(pos & mask) as usize].load(Ordering::Relaxed),
            ));
        }
        // If the producer lapped us while copying, the head of what we read is
        // garbage: drop it.
        let w2 = self.written.load(Ordering::Acquire);
        if w2.saturating_sub(read) > cap {
            let bad = ((w2 - read - cap) as usize).min(out.len() - start);
            out.drain(start..start + bad);
            self.dropped.fetch_add(bad as u64, Ordering::Relaxed);
            read += bad as u64;
        }
        cur.read = Some(w);
        read / 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unarmed_tap_keeps_no_audio_and_armed_tap_delivers_in_order() {
        let t = TapSlot::new(8_000);
        t.push(0, &[1.0, 2.0]);
        let mut c = t.arm();
        let mut out = Vec::new();
        // The block in progress when arming is skipped.
        t.push(1, &[9.0, 9.0]);
        t.pull(&mut c, &mut out);
        assert!(out.is_empty());
        let at = 1 + ARM_GUARD;
        t.push(at, &[1.0, 2.0, 3.0, 4.0]);
        t.push(at + 2, &[5.0, 6.0]);
        assert_eq!(t.pull(&mut c, &mut out), at);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(t.clock(), at + 3);
        out.clear();
        t.disarm();
        t.push(at + 3, &[7.0, 7.0]);
        assert!(!t.is_armed());
    }

    #[test]
    fn slow_reader_loses_oldest_audio_without_corruption() {
        let t = TapSlot::new(8_000);
        // Armed before the engine ever touched it.
        let mut c = t.arm();
        let mut out = Vec::new();
        t.push(1_000_000, &[0.0, 0.0]);
        t.pull(&mut c, &mut out);
        assert!(out.is_empty() && t.dropped.load(Ordering::Relaxed) == 0);
        let base = 1_000_001 + ARM_GUARD;
        let cap = t.buf.len();
        let block: Vec<f32> = (0..cap).map(|i| i as f32).collect();
        t.push(base, &block);
        t.push(base + cap as u64 / 2, &block[..10]);
        assert_eq!(t.pull(&mut c, &mut out), base + 5);
        assert_eq!(out.len(), cap);
        assert_eq!(t.dropped.load(Ordering::Relaxed), 10);
        assert_eq!(*out.last().expect("last"), 9.0);
    }
}
