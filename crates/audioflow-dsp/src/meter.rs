//! Lock-free level meters shared between the audio thread (writer) and the UI (reader).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// Atomic meter slot. The audio thread accumulates block peaks with `fetch_max`
/// (non-negative `f32` bit patterns order like `u32`) so the UI never misses a
/// transient between two repaints; the UI resets the peak when reading.
#[derive(Debug, Default)]
pub struct MeterSlot {
    peak: [AtomicU32; 2],
    rms: [AtomicU32; 2],
    gain_reduction_db: AtomicU32,
    clip: AtomicBool,
    clip_count: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MeterReading {
    pub peak: [f32; 2],
    pub rms: [f32; 2],
    pub gain_reduction_db: f32,
    pub clipped: bool,
    pub clip_count: u64,
}

impl MeterSlot {
    pub fn new() -> Self {
        Self::default()
    }

    /// Audio thread: record one stereo block. `rms_state` keeps the per-channel
    /// mean-square integrator owned by the caller (no shared mutable state here).
    #[inline]
    pub fn record(&self, buf: &[f32], rms_state: &mut RmsState) {
        let mut peak = [0f32; 2];
        let mut sum = [0f32; 2];
        let mut frames = 0usize;
        for f in buf.chunks_exact(2) {
            for c in 0..2 {
                let a = f[c].abs();
                if a > peak[c] {
                    peak[c] = a;
                }
                sum[c] += f[c] * f[c];
            }
            frames += 1;
        }
        if frames == 0 {
            return;
        }
        let mut clipped = false;
        for c in 0..2 {
            let ms = sum[c] / frames as f32;
            rms_state.ms[c] += rms_state.coeff * (ms - rms_state.ms[c]);
            self.peak[c].fetch_max(peak[c].to_bits(), Ordering::Relaxed);
            self.rms[c].store(rms_state.ms[c].max(0.0).sqrt().to_bits(), Ordering::Relaxed);
            if peak[c] >= 1.0 {
                clipped = true;
            }
        }
        if clipped {
            self.clip.store(true, Ordering::Relaxed);
            self.clip_count.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn set_gain_reduction(&self, db: f32) {
        self.gain_reduction_db
            .store(db.max(0.0).to_bits(), Ordering::Relaxed);
    }

    /// UI thread: read and reset the accumulated peak. Clip flag is sticky until
    /// [`MeterSlot::reset_clip`].
    pub fn take(&self) -> MeterReading {
        MeterReading {
            peak: [
                f32::from_bits(self.peak[0].swap(0, Ordering::Relaxed)),
                f32::from_bits(self.peak[1].swap(0, Ordering::Relaxed)),
            ],
            rms: [
                f32::from_bits(self.rms[0].load(Ordering::Relaxed)),
                f32::from_bits(self.rms[1].load(Ordering::Relaxed)),
            ],
            gain_reduction_db: f32::from_bits(self.gain_reduction_db.load(Ordering::Relaxed)),
            clipped: self.clip.load(Ordering::Relaxed),
            clip_count: self.clip_count.load(Ordering::Relaxed),
        }
    }

    pub fn reset_clip(&self) {
        self.clip.store(false, Ordering::Relaxed);
    }

    /// Called when a node goes silent / is removed so stale values do not linger.
    pub fn clear(&self) {
        for c in 0..2 {
            self.peak[c].store(0, Ordering::Relaxed);
            self.rms[c].store(0, Ordering::Relaxed);
        }
        self.gain_reduction_db.store(0, Ordering::Relaxed);
    }
}

/// Exponential mean-square integrator state (~300 ms time constant).
#[derive(Debug, Clone)]
pub struct RmsState {
    ms: [f32; 2],
    coeff: f32,
}

impl RmsState {
    pub fn new(sample_rate: u32, block_frames: usize) -> Self {
        let blocks_per_sec = sample_rate as f32 / block_frames.max(1) as f32;
        let tau_blocks = 0.3 * blocks_per_sec;
        Self {
            ms: [0.0; 2],
            coeff: (1.0 / tau_blocks.max(1.0)).min(1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_accumulates_peak_until_read() {
        let m = MeterSlot::new();
        let mut st = RmsState::new(48_000, 128);
        m.record(&[0.5, -0.25, 0.1, 0.1], &mut st);
        m.record(&[0.1, 0.1, 0.1, 0.1], &mut st);
        let r = m.take();
        assert_eq!(r.peak, [0.5, 0.25]);
        assert!(!r.clipped);
        assert_eq!(m.take().peak, [0.0, 0.0]);
    }

    #[test]
    fn meter_flags_clipping() {
        let m = MeterSlot::new();
        let mut st = RmsState::new(48_000, 128);
        m.record(&[1.2, 0.0], &mut st);
        assert!(m.take().clipped);
        m.reset_clip();
        assert!(!m.take().clipped);
    }

    #[test]
    fn rms_of_full_scale_square_converges_to_one() {
        let m = MeterSlot::new();
        let mut st = RmsState::new(48_000, 128);
        let block: Vec<f32> = (0..256)
            .map(|i| if (i / 2) % 2 == 0 { 1.0 } else { -1.0 })
            .collect();
        for _ in 0..2000 {
            m.record(&block, &mut st);
        }
        let r = m.take();
        assert!((r.rms[0] - 1.0).abs() < 1e-3);
    }
}
