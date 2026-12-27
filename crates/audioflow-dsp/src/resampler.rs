//! Streaming adaptive-ratio resampler and the drift controller that steers it.
//!
//! Every physical device runs on its own clock. The engine runs on the system
//! monotonic clock; each device adapter converts between the two with an
//! [`AdaptiveResampler`] whose ratio is nudged by a [`DriftController`] that keeps
//! the ring buffer between them at a target fill level. This keeps latency bounded
//! and buffers from growing indefinitely, without any device being "master".
//!
//! Interpolation is 4-point cubic Hermite: transparent at ratio 1.0 (exact sample
//! reproduction), low-cost, and good enough for the small corrections drift needs.
//! Large fixed-ratio conversions (e.g. 44.1 kHz ↔ 48 kHz) also go through it;
//! a higher-quality sinc stage is tracked in ROADMAP.md.

/// Stereo interleaved streaming resampler. Allocates only in [`AdaptiveResampler::new`].
#[derive(Debug, Clone)]
pub struct AdaptiveResampler {
    buf: Vec<f32>,
    len: usize,
    cap: usize,
    pos: f64,
    step: f64,
}

impl AdaptiveResampler {
    /// `capacity_frames` bounds how much input can be queued before `push_input`
    /// starts refusing frames.
    pub fn new(capacity_frames: usize, step: f64) -> Self {
        let cap = capacity_frames.max(16);
        let mut r = Self {
            buf: vec![0.0; cap * 2],
            len: 1, // one frame of silent history so interpolation can start at once
            cap,
            pos: 1.0,
            step: 1.0,
        };
        r.set_step(step);
        r
    }

    /// Input frames consumed per output frame (= in_rate / out_rate × correction).
    pub fn set_step(&mut self, step: f64) {
        if step.is_finite() && step > 0.01 && step < 100.0 {
            self.step = step;
        }
    }

    pub fn step(&self) -> f64 {
        self.step
    }

    /// Frames of input still waiting to be consumed.
    pub fn buffered_frames(&self) -> f64 {
        (self.len as f64 - self.pos).max(0.0)
    }

    pub fn free_frames(&self) -> usize {
        self.cap - self.len
    }

    /// Queues interleaved stereo input; returns the number of frames accepted.
    pub fn push_input(&mut self, input: &[f32]) -> usize {
        let frames = (input.len() / 2).min(self.cap - self.len);
        let start = self.len * 2;
        self.buf[start..start + frames * 2].copy_from_slice(&input[..frames * 2]);
        self.len += frames;
        frames
    }

    /// Produces as many output frames as possible into `out`; returns frames written.
    pub fn pull_output(&mut self, out: &mut [f32]) -> usize {
        let want = out.len() / 2;
        let mut produced = 0;
        while produced < want {
            let i = self.pos as usize;
            if i + 2 >= self.len {
                break;
            }
            let t = (self.pos - i as f64) as f32;
            let base = (i - 1) * 2;
            for c in 0..2 {
                let y0 = self.buf[base + c];
                let y1 = self.buf[base + 2 + c];
                let y2 = self.buf[base + 4 + c];
                let y3 = self.buf[base + 6 + c];
                let c1 = 0.5 * (y2 - y0);
                let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
                let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
                out[produced * 2 + c] = ((c3 * t + c2) * t + c1) * t + y1;
            }
            produced += 1;
            self.pos += self.step;
        }
        self.compact();
        produced
    }

    fn compact(&mut self) {
        let i = self.pos as usize;
        if i >= 2 {
            let drop = (i - 1).min(self.len);
            self.buf.copy_within(drop * 2..self.len * 2, 0);
            self.len -= drop;
            self.pos -= drop as f64;
        }
    }

    /// Drops all queued audio (used after a device restart / large discontinuity).
    pub fn reset(&mut self) {
        self.buf[..2].fill(0.0);
        self.len = 1;
        self.pos = 1.0;
    }
}

/// PI controller on ring-buffer fill level. Returns a relative correction to
/// apply to the resampler step: positive when the buffer is fuller than target.
#[derive(Debug, Clone)]
pub struct DriftController {
    target: f64,
    smoothed: f64,
    integral: f64,
    kp: f64,
    ki: f64,
    max_dev: f64,
    initialised: bool,
}

impl DriftController {
    pub fn new(target_fill_frames: f64) -> Self {
        Self {
            target: target_fill_frames.max(1.0),
            smoothed: 0.0,
            integral: 0.0,
            kp: 5e-4,
            ki: 2e-7,
            max_dev: 0.005,
            initialised: false,
        }
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    /// Changes the target fill (adaptive jitter buffer) keeping the integrator.
    pub fn set_target(&mut self, target_fill_frames: f64) {
        self.target = target_fill_frames.max(1.0);
    }

    /// Smoothed fill level (frames), for diagnostics.
    pub fn smoothed_fill(&self) -> f64 {
        self.smoothed
    }

    /// Current correction in parts-per-million, for diagnostics.
    pub fn correction_ppm(&self) -> f64 {
        self.output() * 1e6
    }

    fn output(&self) -> f64 {
        let err = (self.smoothed - self.target) / self.target;
        (self.kp * err + self.integral).clamp(-self.max_dev, self.max_dev)
    }

    /// Feed one fill-level observation; returns the relative correction.
    pub fn update(&mut self, fill_frames: f64) -> f64 {
        if !self.initialised {
            self.smoothed = fill_frames;
            self.initialised = true;
        } else {
            self.smoothed += 0.01 * (fill_frames - self.smoothed);
        }
        let err = (self.smoothed - self.target) / self.target;
        self.integral = (self.integral + self.ki * err).clamp(-self.max_dev, self.max_dev);
        self.output()
    }

    pub fn reset(&mut self) {
        self.initialised = false;
        self.integral = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_ratio_is_transparent_after_latency() {
        let mut r = AdaptiveResampler::new(1024, 1.0);
        let input: Vec<f32> = (0..200).flat_map(|i| [i as f32, -(i as f32)]).collect();
        r.push_input(&input);
        let mut out = vec![0.0; 400];
        let n = r.pull_output(&mut out);
        // Zero added latency: output frame k is input frame k.
        assert!(n >= 190);
        for k in 0..n {
            assert!((out[k * 2] - k as f32).abs() < 1e-4, "frame {k}");
        }
    }

    #[test]
    fn ratio_two_halves_output_length() {
        let mut r = AdaptiveResampler::new(8192, 2.0);
        let input = vec![0.25f32; 2000 * 2];
        r.push_input(&input);
        let mut out = vec![0.0; 4000];
        let n = r.pull_output(&mut out);
        assert!((n as i64 - 1000).abs() <= 2, "{n}");
    }

    #[test]
    fn streaming_in_chunks_produces_continuous_sine() {
        let sr = 48_000.0f32;
        let step = 44_100.0 / 48_000.0;
        let mut r = AdaptiveResampler::new(4096, step);
        let mut out_all = Vec::new();
        let mut out = vec![0.0; 512];
        let mut n_in = 0usize;
        for _ in 0..200 {
            let chunk: Vec<f32> = (0..441)
                .flat_map(|i| {
                    let v =
                        (2.0 * std::f32::consts::PI * 440.0 * (n_in + i) as f32 / 44_100.0).sin();
                    [v, v]
                })
                .collect();
            n_in += 441;
            r.push_input(&chunk);
            loop {
                let n = r.pull_output(&mut out);
                if n == 0 {
                    break;
                }
                out_all.extend_from_slice(&out[..n * 2]);
            }
        }
        // Compare to an ideal 440 Hz sine at 48 kHz.
        let mut max_err = 0f32;
        for k in 100..(out_all.len() / 2 - 10) {
            let t = k as f32 * (step as f32) / 44_100.0;
            let ideal = (2.0 * std::f32::consts::PI * 440.0 * t).sin();
            max_err = max_err.max((out_all[k * 2] - ideal).abs());
        }
        let _ = sr;
        assert!(max_err < 1e-3, "max error {max_err}");
    }

    #[test]
    fn drift_controller_is_bounded_and_signed() {
        let mut d = DriftController::new(512.0);
        for _ in 0..10_000 {
            d.update(4096.0);
        }
        let full = d.update(4096.0);
        assert!(full > 0.0 && full <= 0.005);
        let mut d = DriftController::new(512.0);
        for _ in 0..10_000 {
            d.update(0.0);
        }
        assert!(d.update(0.0) < 0.0);
    }

    #[test]
    fn closed_loop_tracks_clock_skew() {
        // Producer runs 300 ppm fast relative to consumer; controller must keep the
        // queue bounded around target instead of letting it grow.
        let target = 960.0;
        let mut d = DriftController::new(target);
        let mut fill = target;
        let produce_per_tick = 480.0 * (1.0 + 300e-6);
        for _ in 0..200_000 {
            let adj = d.update(fill);
            fill += produce_per_tick - 480.0 * (1.0 + adj);
        }
        assert!(
            (fill - target).abs() < target * 0.5,
            "fill drifted to {fill}"
        );
    }
}
