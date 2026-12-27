//! Real-time voice changer: pitch shift plus optional "robot" ring modulation.
//!
//! The pitch shifter is the classic delay-line design: two read heads move
//! through a short circular buffer at a speed that differs from the write head
//! by the pitch ratio, each faded with a `sin²` window half a period apart so
//! their sum is constant. It adds about one window (~40 ms) of latency, needs no
//! FFT and is allocation-free after construction. It shifts formants together
//! with pitch (chipmunk / monster character), which is what a fun voice changer
//! wants.

use audioflow_i18n::tr;
use serde::{Deserialize, Serialize};

/// Parameters (Copy, no heap: travels in `ParamChange`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct VoiceParams {
    /// Pitch shift in semitones, -12..12 (0 = unchanged).
    pub pitch_semitones: f32,
    /// Ring-modulation frequency in Hz for a robotic voice (0 = off).
    pub robot_hz: f32,
    /// Dry/wet mix 0..1.
    pub mix: f32,
}

impl Default for VoiceParams {
    fn default() -> Self {
        Self {
            pitch_semitones: -4.0,
            robot_hz: 0.0,
            mix: 1.0,
        }
    }
}

/// Ready-made voices for the UI.
pub fn voice_presets() -> [(&'static str, VoiceParams); 6] {
    let v = |pitch_semitones, robot_hz| VoiceParams {
        pitch_semitones,
        robot_hz,
        mix: 1.0,
    };
    [
        (tr!("Grave"), v(-4.0, 0.0)),
        (tr!("Monstruo"), v(-9.0, 0.0)),
        (tr!("Agudo"), v(4.0, 0.0)),
        (tr!("Ardilla"), v(9.0, 0.0)),
        ("Robot", v(0.0, 55.0)),
        ("Alien", v(5.0, 30.0)),
    ]
}

const WINDOW_SECONDS: f32 = 0.04;

#[derive(Debug, Clone)]
struct Shifter {
    buf: Box<[f32]>,
    mask: usize,
    write: usize,
    phase: f32,
}

impl Shifter {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len].into_boxed_slice(),
            mask: len - 1,
            write: 0,
            phase: 0.0,
        }
    }

    #[inline]
    fn read(&self, delay: f32) -> f32 {
        // delay >= 1 sample behind the write head.
        let pos = self.write as f32 - 1.0 - delay;
        let pos = pos.rem_euclid(self.buf.len() as f32);
        let i = pos as usize;
        let frac = pos - i as f32;
        let a = self.buf[i & self.mask];
        let b = self.buf[(i + 1) & self.mask];
        a + (b - a) * frac
    }

    #[inline]
    fn tick(&mut self, x: f32, step: f32, window: f32) -> f32 {
        self.buf[self.write] = x;
        let p1 = self.phase;
        let p2 = (p1 + 0.5).fract();
        let g1 = (std::f32::consts::PI * p1).sin();
        let g2 = (std::f32::consts::PI * p2).sin();
        let y = self.read(p1 * window) * g1 * g1 + self.read(p2 * window) * g2 * g2;
        self.phase = (self.phase + step).rem_euclid(1.0);
        self.write = (self.write + 1) & self.mask;
        y
    }
}

/// Stereo voice changer. Build off the audio thread; `process` never allocates.
#[derive(Debug, Clone)]
pub struct VoiceChanger {
    params: VoiceParams,
    sr: f32,
    window: f32,
    left: Shifter,
    right: Shifter,
    ring_phase: f32,
}

impl VoiceChanger {
    pub fn new(params: VoiceParams, sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        let window = (WINDOW_SECONDS * sr).round();
        let len = ((window as usize) * 2 + 8).next_power_of_two();
        Self {
            params,
            sr,
            window,
            left: Shifter::new(len),
            right: Shifter::new(len),
            ring_phase: 0.0,
        }
    }

    pub fn set_params(&mut self, params: VoiceParams) {
        self.params = params;
    }

    /// Interleaved stereo in place.
    pub fn process(&mut self, buf: &mut [f32]) {
        let p = self.params;
        let ratio = 2f32.powf(p.pitch_semitones.clamp(-12.0, 12.0) / 12.0);
        let shifting = (ratio - 1.0).abs() > 1e-4;
        let step = (1.0 - ratio) / self.window;
        let mix = p.mix.clamp(0.0, 1.0);
        let ring_inc = p.robot_hz.max(0.0) / self.sr;
        for frame in buf.chunks_exact_mut(2) {
            let (dl, dr) = (frame[0], frame[1]);
            let (mut l, mut r) = if shifting {
                (
                    self.left.tick(dl, step, self.window),
                    self.right.tick(dr, step, self.window),
                )
            } else {
                (dl, dr)
            };
            if ring_inc > 0.0 {
                let m = (std::f32::consts::TAU * self.ring_phase).sin();
                self.ring_phase = (self.ring_phase + ring_inc).fract();
                l *= m;
                r *= m;
            }
            frame[0] = dl + (l - dl) * mix;
            frame[1] = dr + (r - dr) * mix;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts positive-going zero crossings (≈ frequency for a sine).
    fn crossings(x: &[f32]) -> usize {
        x.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count()
    }

    fn run(params: VoiceParams, freq: f32) -> Vec<f32> {
        let sr = 48_000;
        let mut v = VoiceChanger::new(params, sr);
        let n = sr as usize; // 1 s
        let mut buf: Vec<f32> = (0..n)
            .flat_map(|i| {
                let s = (std::f32::consts::TAU * freq * i as f32 / sr as f32).sin() * 0.5;
                [s, s]
            })
            .collect();
        v.process(&mut buf);
        // Left channel, skip the first 100 ms (buffer filling).
        buf.chunks_exact(2).skip(4_800).map(|f| f[0]).collect()
    }

    #[test]
    fn octave_up_doubles_frequency() {
        let out = run(
            VoiceParams {
                pitch_semitones: 12.0,
                robot_hz: 0.0,
                mix: 1.0,
            },
            200.0,
        );
        let f = crossings(&out) as f32 / 0.9;
        assert!((f - 400.0).abs() < 25.0, "got {f} Hz");
    }

    #[test]
    fn octave_down_halves_frequency() {
        let out = run(
            VoiceParams {
                pitch_semitones: -12.0,
                robot_hz: 0.0,
                mix: 1.0,
            },
            400.0,
        );
        let f = crossings(&out) as f32 / 0.9;
        assert!((f - 200.0).abs() < 25.0, "got {f} Hz");
    }

    #[test]
    fn neutral_settings_pass_through_and_stay_finite() {
        let out = run(
            VoiceParams {
                pitch_semitones: 0.0,
                robot_hz: 0.0,
                mix: 1.0,
            },
            300.0,
        );
        let peak = out.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!((peak - 0.5).abs() < 1e-3);
        for p in voice_presets() {
            assert!(run(p.1, 220.0)
                .iter()
                .all(|s| s.is_finite() && s.abs() <= 1.0));
        }
    }
}
