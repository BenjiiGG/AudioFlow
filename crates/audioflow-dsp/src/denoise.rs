//! RNNoise-based noise suppression (via `nnnoiseless`, pure Rust).
//!
//! RNNoise works on 480-sample frames at 48 kHz, so this processor adds exactly
//! 10 ms of latency. At other engine rates it is a transparent bypass (the UI
//! says so). All buffers are allocated at construction.

use nnnoiseless::DenoiseState;

use crate::resampler::AdaptiveResampler;

pub const FRAME: usize = nnnoiseless::DenoiseState::FRAME_SIZE;

pub struct Denoiser {
    states: [Box<DenoiseState<'static>>; 2],
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    scratch: Vec<f32>,
    pos: usize,
    active: bool,
    amount: f32,
    /// Voice-activity probability of the last frame (0..1), for the UI.
    pub vad: f32,
}

impl std::fmt::Debug for Denoiser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Denoiser")
            .field("active", &self.active)
            .field("amount", &self.amount)
            .finish()
    }
}

impl Clone for Denoiser {
    /// Fresh state with the same settings (RNNoise state is not clonable).
    fn clone(&self) -> Self {
        let mut d = Self::new(if self.active { 48_000 } else { 0 });
        d.amount = self.amount;
        d
    }
}

impl Denoiser {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            states: [DenoiseState::new(), DenoiseState::new()],
            input: [vec![0.0; FRAME], vec![0.0; FRAME]],
            output: [vec![0.0; FRAME], vec![0.0; FRAME]],
            scratch: vec![0.0; FRAME],
            pos: 0,
            active: sample_rate == 48_000,
            amount: 1.0,
            vad: 0.0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    /// 0 = dry only, 1 = fully denoised.
    pub fn set_amount(&mut self, amount: f32) {
        self.amount = amount.clamp(0.0, 1.0);
    }

    pub fn process(&mut self, buf: &mut [f32]) {
        if !self.active {
            return;
        }
        for frame in buf.chunks_exact_mut(2) {
            for (c, s) in frame.iter_mut().enumerate() {
                self.input[c][self.pos] = *s;
                *s = self.output[c][self.pos];
            }
            self.pos += 1;
            if self.pos == FRAME {
                self.pos = 0;
                let mut vad = 0f32;
                for c in 0..2 {
                    // RNNoise expects 16-bit sample scale.
                    for (d, s) in self.scratch.iter_mut().zip(self.input[c].iter()) {
                        *d = *s * 32_768.0;
                    }
                    let (out, state) = (&mut self.output[c], &mut self.states[c]);
                    vad = vad.max(state.process_frame(out, &self.scratch));
                    let a = self.amount;
                    for (o, dry) in out.iter_mut().zip(self.input[c].iter()) {
                        let wet = *o / 32_768.0;
                        let v = wet * a + dry * (1.0 - a);
                        *o = if v.is_finite() { v } else { 0.0 };
                    }
                }
                self.vad = vad;
            }
        }
    }
}

/// Speech detector (RNNoise's voice-activity output) for control threads; it
/// allocates and is not meant for the engine thread. Singing or speech in a
/// video count as speech.
pub struct VoiceActivity {
    state: Box<DenoiseState<'static>>,
    resampler: Option<AdaptiveResampler>,
    pending: Vec<f32>,
    probability: f32,
}

impl VoiceActivity {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            state: DenoiseState::new(),
            resampler: (sample_rate != 48_000)
                .then(|| AdaptiveResampler::new(1 << 14, f64::from(sample_rate.max(1)) / 48_000.0)),
            pending: Vec::with_capacity(FRAME * 2),
            probability: 0.0,
        }
    }

    /// Feeds interleaved stereo and returns the probability (0..1) that the
    /// latest audio is speech.
    pub fn feed(&mut self, stereo: &[f32]) -> f32 {
        let mono = |f: &[f32]| 0.5 * (f[0] + f[1]) * 32_768.0;
        match &mut self.resampler {
            None => self.pending.extend(stereo.chunks_exact(2).map(mono)),
            Some(r) => {
                r.push_input(stereo);
                let mut out = [0f32; 1024];
                loop {
                    let n = r.pull_output(&mut out);
                    if n == 0 {
                        break;
                    }
                    self.pending.extend(out[..n * 2].chunks_exact(2).map(mono));
                }
            }
        }
        let mut out = [0f32; FRAME];
        let whole = self.pending.len() / FRAME * FRAME;
        for f in self.pending[..whole].chunks_exact(FRAME) {
            self.probability = self.state.process_frame(&mut out, f);
        }
        self.pending.drain(..whole);
        self.probability
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduces_white_noise_and_delays_by_one_frame() {
        let mut d = Denoiser::new(48_000);
        // Deterministic pseudo-random noise at about -30 dBFS.
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut buf: Vec<f32> = (0..48_000 * 3 * 2)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                ((x >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.05
            })
            .collect();
        let rms_in = (buf.iter().map(|s| s * s).sum::<f32>() / buf.len() as f32).sqrt();
        d.process(&mut buf);
        // Measure the last second, after RNNoise has adapted to the noise floor.
        let tail = &buf[48_000 * 2 * 2..];
        let rms_out = (tail.iter().map(|s| s * s).sum::<f32>() / tail.len() as f32).sqrt();
        assert!(
            rms_out < rms_in * 0.5,
            "noise not reduced: {rms_in} -> {rms_out}"
        );
        assert!(
            buf[..FRAME * 2].iter().all(|s| *s == 0.0),
            "first frame is latency"
        );
    }

    #[test]
    fn bypassed_at_other_rates() {
        let mut d = Denoiser::new(44_100);
        let mut buf = vec![0.3f32; 2000];
        d.process(&mut buf);
        assert!(buf.iter().all(|s| *s == 0.3));
    }
}
